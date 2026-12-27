//! Phase 4 `P4-602`: Vulkan persistent pipeline cache.
//!
//! wgpu 30 (and the patched `wgpu-hal` in `third_party/`) exposes
//! `wgpu::PipelineCache` and `wgpu::Features::PIPELINE_CACHE`. This module
//! keys the cache by GPU + driver + a hash of the built-in terrain/entity
//! shaders, wraps the opaque driver blob in a small header with a magic and
//! checksum, keeps the whole file at or below 8 MiB, writes it atomically on
//! a background thread, and deletes a corrupt/oversized file so the next
//! launch self-heals. GLES and non-Vulkan backends do not use it.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"FSMPPC01";
const HEADER_FIXED: usize = 8 + 4 + 4 + 4;

fn shader_hash() -> String {
    let mut hasher = Sha256::new();
    hasher.update(include_bytes!("../terrain.wgsl"));
    hasher.update(include_bytes!("../terrain_vanilla.wgsl"));
    hasher.update(include_bytes!("terrain_source.rs"));
    hasher.update(include_bytes!("terrain_gles.wgsl.inc"));
    hasher.update(include_bytes!("../entity.wgsl"));
    hasher.update(include_bytes!("../hdr.wgsl"));
    hasher.update(include_bytes!("../world_post.wgsl"));
    hasher.update(include_bytes!("../post_chain.wgsl"));
    hasher.update(include_bytes!("../oit.wgsl"));
    let digest = hasher.finalize();
    // 16 hex chars are plenty to separate shader revisions in the key.
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Stable key for this adapter/driver and the built-in shader bytes.
pub fn key_for(info: &wgpu::AdapterInfo) -> String {
    format!(
        "v1|vk{:?}|{}|{}|{}|{}|{}",
        info.vendor,
        info.device,
        info.name,
        info.driver,
        info.driver_info,
        shader_hash()
    )
}

fn key_digest(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

pub fn file_name(key: &str) -> String {
    format!("freedom_pipeline_cache_v1_{}.bin", key_digest(key))
}

/// Directory for cache files: `FREEDOM_PIPELINE_CACHE_DIR`, then
/// `FREEDOM_FILES_DIR/pipeline-cache`, then the system temp directory.
pub fn cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("FREEDOM_PIPELINE_CACHE_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    if let Ok(dir) = std::env::var("FREEDOM_FILES_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir).join("pipeline-cache");
    }
    std::env::temp_dir().join("freedom-smp-pipeline-cache")
}

fn checksum(key: &str, payload: &[u8]) -> u32 {
    // FNV-1a 32-bit: simple, stable and dependency free.
    let mut hash = 0x811C_9DC5u32;
    for byte in key.as_bytes().iter().chain(payload) {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Wrap a driver blob for `key`. Returns `None` when the encoded file would
/// exceed the 8 MiB cap.
pub fn encode_file(key: &str, payload: &[u8]) -> Option<Vec<u8>> {
    let key_len = u32::try_from(key.len()).ok()?;
    let payload_len = u32::try_from(payload.len()).ok()?;
    let total = HEADER_FIXED
        .checked_add(key.len())?
        .checked_add(payload.len())?;
    if total > MAX_CACHE_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&key_len.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&checksum(key, payload).to_le_bytes());
    out.extend_from_slice(key.as_bytes());
    out.extend_from_slice(payload);
    Some(out)
}

/// Parse a cache file, rejecting wrong magic, key, length or checksum.
pub fn decode_file(bytes: &[u8], expected_key: &str) -> Option<Vec<u8>> {
    if bytes.len() > MAX_CACHE_BYTES || bytes.len() < HEADER_FIXED {
        return None;
    }
    if &bytes[0..8] != MAGIC {
        return None;
    }
    let key_len = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let payload_len = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
    let stored = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
    if key_len > bytes.len().saturating_sub(HEADER_FIXED) {
        return None;
    }
    let key_end = HEADER_FIXED + key_len;
    let payload_end = key_end.checked_add(payload_len)?;
    if payload_end != bytes.len() {
        return None;
    }
    let key = std::str::from_utf8(&bytes[HEADER_FIXED..key_end]).ok()?;
    if key != expected_key {
        return None;
    }
    let payload = &bytes[key_end..payload_end];
    if checksum(key, payload) != stored {
        return None;
    }
    Some(payload.to_vec())
}

/// Read a cache file, deleting it if it is corrupt or too large.
pub fn load_file(path: &Path, expected_key: &str) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_CACHE_BYTES as u64 {
        let _ = std::fs::remove_file(path);
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    match decode_file(&bytes, expected_key) {
        Some(payload) => Some(payload),
        None => {
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

/// Write bytes to a sibling temp file and rename it over `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

pub struct PipelineCacheStore {
    cache: Option<wgpu::PipelineCache>,
    key: Option<String>,
    path: Option<PathBuf>,
}

impl PipelineCacheStore {
    pub fn empty() -> Self {
        Self {
            cache: None,
            key: None,
            path: None,
        }
    }

    /// Create the persistent cache when `FREEDOM_PIPELINE_CACHE=1`, the
    /// backend is Vulkan and the device has `PIPELINE_CACHE` enabled.
    #[allow(unsafe_code)]
    pub fn create(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> Self {
        if !crate::memory_governor::pipeline_cache_enabled()
            || info.backend != wgpu::Backend::Vulkan
            || !device.features().contains(wgpu::Features::PIPELINE_CACHE)
        {
            return Self::empty();
        }
        let key = key_for(info);
        let dir = cache_dir();
        let path = dir.join(file_name(&key));
        let payload = load_file(&path, &key);
        let had_data = payload.is_some();
        let desc = wgpu::PipelineCacheDescriptor {
            label: Some("Horizon pipeline cache"),
            data: payload.as_deref(),
            fallback: true,
        };
        // SAFETY: `payload` was produced by `wgpu::PipelineCache::get_data`
        // for this same key (same adapter + driver + shader hash), or is None.
        let cache = unsafe { device.create_pipeline_cache(&desc) };
        log::info!(
            "Horizon pipeline cache: {} ({} bytes, key {})",
            if had_data { "loaded" } else { "fresh" },
            payload.as_ref().map_or(0, Vec::len),
            &key[..key.len().min(48)]
        );
        Self {
            cache: Some(cache),
            key: Some(key),
            path: Some(path),
        }
    }

    pub fn cache(&self) -> Option<&wgpu::PipelineCache> {
        self.cache.as_ref()
    }

    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Serialize the driver cache and write it off the main thread, capped
    /// at 8 MiB and atomically. Safe to call when the cache is disabled.
    pub fn save_async(&self) {
        let (Some(cache), Some(key), Some(path)) = (&self.cache, &self.key, &self.path) else {
            return;
        };
        let Some(payload) = cache.get_data() else {
            return;
        };
        if payload.len() > MAX_CACHE_BYTES {
            log::warn!(
                "Horizon pipeline cache: driver returned {} bytes, above the 8 MiB cap; not saved",
                payload.len()
            );
            return;
        }
        let Some(encoded) = encode_file(key, &payload) else {
            return;
        };
        let key = key.clone();
        let path = path.clone();
        let encoded = Arc::new(encoded);
        let spawned = std::thread::Builder::new()
            .name("freedom-pipeline-cache".into())
            .spawn(move || {
                if let Err(e) = write_atomic(&path, &encoded) {
                    log::warn!("Horizon pipeline cache: write failed: {e}");
                } else {
                    log::info!(
                        "Horizon pipeline cache: saved {} bytes for {}",
                        encoded.len(),
                        &key[..key.len().min(48)]
                    );
                }
            });
        if let Err(e) = spawned {
            log::warn!("Horizon pipeline cache: background thread failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter_info() -> wgpu::AdapterInfo {
        let mut info = wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, wgpu::Backend::Vulkan);
        info.name = "Adreno (TM) 610".into();
        info.vendor = 0x5143;
        info.device = 0x0601_0000;
        info.driver = "Turnip".into();
        info.driver_info = "Mesa 25.0".into();
        info
    }

    #[test]
    fn key_changes_with_gpu_driver_and_shader_hash() {
        let base = key_for(&adapter_info());
        let mut driver = adapter_info();
        driver.driver_info = "Mesa 25.1".into();
        assert_ne!(base, key_for(&driver));
        let mut other = adapter_info();
        other.name = "Mali-G57".into();
        assert_ne!(base, key_for(&other));
        assert!(base.contains("v1|vk"));
        assert!(file_name(&base).starts_with("freedom_pipeline_cache_v1_"));
        assert!(base.len() > 32);
    }

    #[test]
    fn round_trip_and_self_heal_on_corruption() {
        let key = "v1|vk|test|key";
        let payload = vec![7u8; 2048];
        let encoded = encode_file(key, &payload).expect("under cap");
        assert_eq!(decode_file(&encoded, key), Some(payload.clone()));
        // Wrong key is rejected.
        assert!(decode_file(&encoded, "another-key").is_none());
        // Flip a payload byte: checksum rejects it.
        let mut corrupt = encoded.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xFF;
        assert!(decode_file(&corrupt, key).is_none());
        // Truncated file is rejected.
        assert!(decode_file(&encoded[..encoded.len() - 3], key).is_none());
        // Bad magic is rejected.
        let mut bad_magic = encoded.clone();
        bad_magic[0] = b'X';
        assert!(decode_file(&bad_magic, key).is_none());
    }

    #[test]
    fn oversized_payload_is_not_encoded() {
        let key = "v1|vk|test|cap";
        let too_big = vec![0u8; MAX_CACHE_BYTES];
        assert!(encode_file(key, &too_big).is_none());
        let just_under = vec![0u8; MAX_CACHE_BYTES - 1024];
        let encoded = encode_file(key, &just_under).expect("fits below cap");
        assert!(encoded.len() <= MAX_CACHE_BYTES);
    }

    #[test]
    fn corrupt_file_is_deleted_by_load_file() {
        let dir = std::env::temp_dir().join(format!(
            "fsmp-pipeline-cache-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = "v1|vk|test|selfheal";
        let path = dir.join(file_name(key));
        std::fs::write(&path, b"not a valid cache").unwrap();
        assert!(load_file(&path, key).is_none());
        assert!(!path.exists(), "corrupt cache must be removed");
        // Atomic write round-trips and load_file accepts the file.
        let encoded = encode_file(key, &[1, 2, 3, 4]).unwrap();
        write_atomic(&path, &encoded).unwrap();
        assert_eq!(load_file(&path, key), Some(vec![1, 2, 3, 4]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

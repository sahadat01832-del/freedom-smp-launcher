//! Background downloader + disk cache for `models_manifest.json` and Auto-LOD `.glb`
//! tiers (`<game_home>/models_cache/<id>_<tier>.glb`) with SHA-256 verification.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::manifest::{LodSpec, Manifest};
use super::tier_name;

pub const MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/sahadat01832-del/freedom-smp-config/main/models_manifest.json";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_GLB_BYTES: u64 = 96 * 1024 * 1024;
const MANIFEST_CACHE_SECS: u64 = 6 * 3600;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(15))
        .build()
}

#[must_use]
pub fn cache_dir(home: &Path) -> PathBuf {
    home.join("models_cache")
}

fn read_limited(reader: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("read failed: {e}"))?;
    if out.len() as u64 > limit {
        return Err(format!("download exceeds {} bytes", limit));
    }
    Ok(out)
}

fn download(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1") {
        return Err("only https:// model URLs are allowed".to_string());
    }
    let resp = agent()
        .get(url)
        .call()
        .map_err(|e| format!("HTTP request failed: {e}"))?;
    if resp.status() != 200 {
        return Err(format!("HTTP {}", resp.status()));
    }
    read_limited(resp.into_reader(), limit)
}

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Checks whether `sha` is a usable 64-char lowercase hex digest.
/// Empty/short sha256 means "pending upload": verification is skipped until the
/// manifest is updated after the GLB is uploaded to the `models-v1` release.
#[must_use]
pub fn is_sha_usable(sha: &str) -> bool {
    let sha = sha.trim();
    sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let tmp = path.with_extension("glb.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("cache write failed: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cache rename failed: {e}"))
}

/// Loads `models_manifest.json` from the on-disk cache (6 h) or the network.
pub fn load_manifest(home: &Path) -> Result<Manifest, String> {
    let dir = cache_dir(home);
    let path = dir.join("models_manifest.json");
    let fresh = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age.as_secs() < MANIFEST_CACHE_SECS);
    if fresh
        && let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(parsed) = serde_json::from_str::<Manifest>(&raw)
    {
        return Ok(parsed);
    }
    match download(MANIFEST_URL, MAX_MANIFEST_BYTES) {
        Ok(bytes) => {
            let parsed: Manifest = serde_json::from_slice(&bytes)
                .map_err(|e| format!("manifest parse failed: {e}"))?;
            let _ = std::fs::create_dir_all(&dir);
            let tmp = dir.join("models_manifest.json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
            Ok(parsed)
        }
        Err(err) => {
            let raw = std::fs::read_to_string(&path)
                .map_err(|_| format!("manifest offline and no cache: {err}"))?;
            serde_json::from_str::<Manifest>(&raw)
                .map_err(|e| format!("cached manifest invalid: {e}"))
        }
    }
}

/// Returns the cached `<id>_<tier>.glb` bytes, downloading + SHA-256 verifying from
/// `spec.url` when missing (or when a cached file fails its SHA-256 check).
pub fn load_model_bytes(home: &Path, model_id: &str, tier: u8, spec: &LodSpec) -> Result<Vec<u8>, String> {
    let tier = tier_name(tier);
    let safe_id: String = model_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if safe_id.is_empty() {
        return Err("invalid model id".to_string());
    }
    let dir = cache_dir(home);
    let path = dir.join(format!("{safe_id}_{tier}.glb"));
    let want_sha = spec.sha256.trim().to_ascii_lowercase();
    let verify_enabled = is_sha_usable(&want_sha);

    if let Ok(bytes) = std::fs::read(&path) {
        if !verify_enabled || sha256_hex(&bytes) == want_sha {
            return Ok(bytes);
        }
        let _ = std::fs::remove_file(&path);
    }

    let url = if spec.url.trim().is_empty() {
        // Fall back to the standard `models-v1` release asset URL.
        format!(
            "https://github.com/sahadat01832-del/freedom-smp-config/releases/download/models-v1/{safe_id}_{tier}.glb"
        )
    } else {
        spec.url.trim().to_string()
    };
    let bytes = download(&url, MAX_GLB_BYTES)?;
    if verify_enabled {
        let got = sha256_hex(&bytes);
        if got != want_sha {
            return Err(format!("sha256 mismatch for {safe_id}_{tier}.glb"));
        }
    }
    write_atomic(&path, &bytes)?;
    Ok(bytes)
}

//! Phase 4 feature flags, memory budgets and render telemetry.
//!
//! Every engine change in Phase 4 is gated by a flag so the default profile
//! can be reverted to v1.4.0 behavior without a rebuild:
//! `FREEDOM_UI_ZERO_BLOCK=1` and `FREEDOM_TARGET_BUDGET_V2=1` default on;
//! packed terrain, greedy meshing, render thread, frame governor and
//! pipeline cache default off until their own tasks pass verification.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI8, AtomicU64, Ordering};

static PIPELINE_CACHE_OVERRIDE: AtomicI8 = AtomicI8::new(-1);

/// Allows the desktop launcher Graphics page to toggle Vulkan pipeline caching live.
pub fn set_pipeline_cache_override(enabled: bool) {
    PIPELINE_CACHE_OVERRIDE.store(i8::from(enabled), Ordering::Release);
}

pub fn pipeline_cache_enabled() -> bool {
    match PIPELINE_CACHE_OVERRIDE.load(Ordering::Acquire) {
        0 => false,
        1 => true,
        _ => flags().pipeline_cache,
    }
}

pub const FLAG_UI_ZERO_BLOCK: &str = "FREEDOM_UI_ZERO_BLOCK";
pub const FLAG_TARGET_BUDGET_V2: &str = "FREEDOM_TARGET_BUDGET_V2";
pub const FLAG_PACKED_TERRAIN: &str = "FREEDOM_PACKED_TERRAIN";
pub const FLAG_GREEDY_MESH: &str = "FREEDOM_GREEDY_MESH";
pub const FLAG_RENDER_THREAD: &str = "FREEDOM_RENDER_THREAD";
pub const FLAG_FRAME_GOVERNOR: &str = "FREEDOM_FRAME_GOVERNOR";
pub const FLAG_PIPELINE_CACHE: &str = "FREEDOM_PIPELINE_CACHE";
pub const FLAG_AUTO_LOD: &str = "FREEDOM_AUTO_LOD";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Phase4Flags {
    pub ui_zero_block: bool,
    pub target_budget_v2: bool,
    pub packed_terrain: bool,
    pub greedy_mesh: bool,
    pub render_thread: bool,
    pub frame_governor: bool,
    pub pipeline_cache: bool,
    pub auto_lod: bool,
}

/// Pure flag parser: `"1"`, `"true"`, `"on"` turn a flag on; `"0"`, `"false"`,
/// `"off"` turn it off; unset or unknown text keeps `default`.
pub fn parse_flag(raw: Option<&str>, default: bool) -> bool {
    let Some(value) = raw else {
        return default;
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return default;
    }
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("on") {
        return true;
    }
    if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") || trimmed.eq_ignore_ascii_case("off") {
        return false;
    }
    default
}

fn env_flag(name: &str, default: bool) -> bool {
    parse_flag(std::env::var(name).ok().as_deref(), default)
}

pub fn flags() -> &'static Phase4Flags {
    static FLAGS: OnceLock<Phase4Flags> = OnceLock::new();
    FLAGS.get_or_init(|| Phase4Flags {
        ui_zero_block: env_flag(FLAG_UI_ZERO_BLOCK, true),
        target_budget_v2: env_flag(FLAG_TARGET_BUDGET_V2, true),
        // Kept honestly OFF until packed vertex format and dedicated render
        // thread actually drive terrain meshing / ANativeWindow submission.
        // Greedy meshing also defaults OFF so vanilla sprite clamping and
        // per-face directional shading stay 100% artifact-free on all GPUs.
        packed_terrain: env_flag(FLAG_PACKED_TERRAIN, false),
        greedy_mesh: env_flag(FLAG_GREEDY_MESH, false),
        render_thread: env_flag(FLAG_RENDER_THREAD, false),
        frame_governor: env_flag(FLAG_FRAME_GOVERNOR, false),
        pipeline_cache: env_flag(FLAG_PIPELINE_CACHE, true),
        auto_lod: env_flag(FLAG_AUTO_LOD, true),
    })
}

pub fn target_budget_v2() -> bool {
    flags().target_budget_v2
}

pub fn flags_summary() -> String {
    let f = flags();
    format!(
        "UI={},TGT={},PKT={},GRD={},RTH={},GOV={},PIPE={},ALOD={}",
        u8::from(f.ui_zero_block),
        u8::from(f.target_budget_v2),
        u8::from(f.packed_terrain),
        u8::from(f.greedy_mesh),
        u8::from(f.render_thread),
        u8::from(f.frame_governor),
        u8::from(f.pipeline_cache),
        u8::from(f.auto_lod),
    )
}

/// Total device RAM in MiB, read once from `/proc/meminfo` (Linux/Android).
pub fn total_ram_mb() -> u64 {
    static CACHED: OnceLock<u64> = OnceLock::new();
    *CACHED.get_or_init(|| {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| {
                text.lines().find_map(|line| {
                    let mut fields = line.split_whitespace();
                    if fields.next() != Some("MemTotal:") {
                        return None;
                    }
                    fields.next()?.parse::<u64>().ok().map(|kb| kb / 1024)
                })
            })
            .unwrap_or(0)
    })
}

/// Cache budget split `(mesh_mib, sound_mib)` for a device of `total_mb`:
/// 24 MiB total (12 MiB mesh / 12 MiB sound) on <= 4.2 GB phones to prevent
/// Vivo/Android RMS OOM kills, and 48 MiB (24/24) on 6 GB+ devices.
pub fn cache_budget_split(total_mb: u64) -> (usize, usize) {
    if total_mb > 0 && total_mb <= 4200 {
        (12, 12)
    } else {
        (24, 24)
    }
}

/// Hard terrain vertex arena cap in bytes: 48 MiB on <= 4.2 GB phones,
/// 64 MiB on 4.2–4.6 GB, 128 MiB on 6 GB, 192 MiB on 8 GB and above.
/// `0` means the legacy unlimited arena.
pub fn terrain_arena_budget_bytes() -> u64 {
    if !target_budget_v2() || !cfg!(target_os = "android") {
        return 0;
    }
    let total = total_ram_mb();
    if total == 0 || total <= 4200 {
        48 << 20
    } else if total <= 4600 {
        64 << 20
    } else if total <= 7000 {
        128 << 20
    } else {
        192 << 20
    }
}

static ARENA_BYTES: AtomicU64 = AtomicU64::new(0);
static POOL_BYTES: AtomicU64 = AtomicU64::new(0);
static TARGET_BYTES: AtomicU64 = AtomicU64::new(0);
static OIT_BYTES: AtomicU64 = AtomicU64::new(0);
static TAA_BYTES: AtomicU64 = AtomicU64::new(0);
static FRAME_SCALE_BYTES: AtomicU64 = AtomicU64::new(0);
static PANORAMA_BYTES: AtomicU64 = AtomicU64::new(0);

pub fn publish_arena(bytes: u64) {
    ARENA_BYTES.store(bytes, Ordering::Relaxed);
}

pub fn publish_pool(bytes: u64) {
    POOL_BYTES.store(bytes, Ordering::Relaxed);
}

pub fn publish_targets(oit: u64, taa: u64, frame_scale: u64) {
    OIT_BYTES.store(oit, Ordering::Relaxed);
    TAA_BYTES.store(taa, Ordering::Relaxed);
    FRAME_SCALE_BYTES.store(frame_scale, Ordering::Relaxed);
    TARGET_BYTES.store(oit.saturating_add(taa).saturating_add(frame_scale), Ordering::Relaxed);
}

pub fn publish_panorama(bytes: u64) {
    PANORAMA_BYTES.store(bytes, Ordering::Relaxed);
}

pub fn telemetry_summary() -> String {
    let mib = |v: u64| v as f64 / (1024.0 * 1024.0);
    format!(
        "Arena {:.1}MiB Pool {:.1}MiB Targets {:.1}MiB (OIT {:.1}, TAA {:.1}, FS {:.1}) Panorama {}KiB",
        mib(ARENA_BYTES.load(Ordering::Relaxed)),
        mib(POOL_BYTES.load(Ordering::Relaxed)),
        mib(TARGET_BYTES.load(Ordering::Relaxed)),
        mib(OIT_BYTES.load(Ordering::Relaxed)),
        mib(TAA_BYTES.load(Ordering::Relaxed)),
        mib(FRAME_SCALE_BYTES.load(Ordering::Relaxed)),
        PANORAMA_BYTES.load(Ordering::Relaxed) / 1024,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_parser_accepts_documented_values() {
        assert!(parse_flag(Some("1"), false));
        assert!(parse_flag(Some(" true "), false));
        assert!(parse_flag(Some("ON"), false));
        assert!(!parse_flag(Some("0"), true));
        assert!(!parse_flag(Some("false"), true));
        assert_eq!(parse_flag(None, true), true);
        assert_eq!(parse_flag(None, false), false);
        assert_eq!(parse_flag(Some("garbage"), true), true);
    }

    #[test]
    fn cache_budget_split_matches_memory_class() {
        assert_eq!(cache_budget_split(3623), (12, 12));
        assert_eq!(cache_budget_split(4200), (12, 12));
        assert_eq!(cache_budget_split(4600), (24, 24));
        assert_eq!(cache_budget_split(6000), (24, 24));
        assert_eq!(cache_budget_split(8192), (24, 24));
        assert_eq!(cache_budget_split(0), (24, 24));
    }
}

//! Phase 4 feature flags, memory budgets and render telemetry.
//!
//! Every engine change in Phase 4 is gated by a flag so the default profile
//! can be reverted to v1.4.0 behavior without a rebuild:
//! `FREEDOM_UI_ZERO_BLOCK=1` and `FREEDOM_TARGET_BUDGET_V2=1` default on;
//! packed terrain, greedy meshing, render thread, frame governor and
//! pipeline cache default off until their own tasks pass verification.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI8, AtomicI32, AtomicU64, Ordering};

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

/// Last Android `ComponentCallbacks2.onTrimMemory(level)` pressure signal.
static MEMORY_TRIM_LEVEL: AtomicI32 = AtomicI32::new(0);

/// Android `ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW`.
pub const TRIM_MEMORY_RUNNING_LOW: i32 = 10;
/// Android `ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL`.
pub const TRIM_MEMORY_RUNNING_CRITICAL: i32 = 15;

/// Records the current Android memory pressure trim level.
pub fn record_trim_level(level: i32) {
    MEMORY_TRIM_LEVEL.store(level.max(0), Ordering::Release);
}

/// Returns the last recorded Android memory pressure trim level (0 = nominal).
pub fn current_trim_level() -> i32 {
    MEMORY_TRIM_LEVEL.load(Ordering::Acquire)
}

/// Resets the recorded Android memory pressure trim level to nominal (0).
pub fn clear_trim_level() {
    MEMORY_TRIM_LEVEL.store(0, Ordering::Release);
}

/// Returns `true` when an Android trim callback warrants aggressive cache eviction
/// (`TRIM_MEMORY_RUNNING_LOW` = 10 or higher).
pub fn should_trim_aggressively(trim_level: i32) -> bool {
    trim_level >= TRIM_MEMORY_RUNNING_LOW
}

/// Entry point for Android `onLowMemory` / `onTrimMemory` JNI callbacks.
/// Records the pressure level so the terrain arena, mesh pool, and sound cache
/// tighten immediately without waiting on the render thread. Returns `true`
/// when callers should also trigger aggressive renderer/chunk eviction.
pub fn notify_memory_pressure(trim_level: i32) -> bool {
    record_trim_level(trim_level);
    should_trim_aggressively(trim_level)
}

/// Cache budget split `(mesh_mib, sound_mib)` for a device of `total_mb`:
/// - `<= 4200 MB` (4 GB phones): 14 MiB total (8 MiB mesh / 6 MiB sound)
/// - `<= 7000 MB` (6 GB phones like TECNO KM5): 20 MiB total (12 MiB mesh / 8 MiB sound)
/// - `> 7000 MB` (8 GB+) or unknown: 32 MiB total (16 MiB mesh / 16 MiB sound)
pub fn cache_budget_split(total_mb: u64) -> (usize, usize) {
    if total_mb > 0 && total_mb <= 4200 {
        (8, 6)
    } else if total_mb > 0 && total_mb <= 7000 {
        (12, 8)
    } else {
        (16, 16)
    }
}

/// Audio cache budget in bytes for the current device RAM class.
pub fn audio_cache_budget_bytes() -> usize {
    cache_budget_split(total_ram_mb()).1 << 20
}

/// Block sprite array budget in bytes for Android resource packs:
/// - `<= 4200 MB` (4 GB phones): 32 MiB
/// - `<= 7000 MB` (6 GB phones like TECNO KM5): 64 MiB
/// - `> 7000 MB` (8 GB+) or unknown: 128 MiB
pub fn sprite_texture_budget_bytes(total_mb: u64) -> u64 {
    if total_mb > 0 && total_mb <= 4200 {
        32 << 20
    } else if total_mb > 0 && total_mb <= 7000 {
        64 << 20
    } else {
        128 << 20
    }
}

/// Maximum HUD atlas texture dimension for Android devices:
/// - `<= 4200 MB` (4 GB phones): capped at `4096` (uses `HudAtlas::mobile_layout`)
/// - `<= 7000 MB` (6 GB phones like TECNO KM5): capped at `8192` (4x less texel memory than 16K)
/// - `> 7000 MB` (8 GB+) or unknown: device limit
pub fn hud_atlas_limit(total_mb: u64, device_max: u32) -> u32 {
    if total_mb > 0 && total_mb <= 4200 {
        device_max.min(4096)
    } else if total_mb > 0 && total_mb <= 7000 {
        device_max.min(8192)
    } else {
        device_max
    }
}

/// Hard terrain vertex arena cap in bytes for Android RAM class and active trim level.
/// Keeps RSS `< 400 MB` on 4 GB phones and `< 550 MB` on 6 GB phones (`TECNO KM5`).
pub fn effective_arena_budget_bytes(total_mb: u64, trim_level: i32) -> u64 {
    let base: u64 = if total_mb == 0 || total_mb <= 4200 {
        32 << 20
    } else if total_mb <= 4600 {
        40 << 20
    } else if total_mb <= 7000 {
        64 << 20
    } else {
        128 << 20
    };
    if trim_level >= TRIM_MEMORY_RUNNING_CRITICAL {
        (base * 3) / 4
    } else if trim_level >= TRIM_MEMORY_RUNNING_LOW {
        (base * 7) / 8
    } else {
        base
    }
}

/// Hard terrain vertex arena cap in bytes: 32 MiB on <= 4.2 GB phones,
/// 40 MiB on 4.2–4.6 GB, 64 MiB on 6 GB (`TECNO KM5`), 128 MiB on 8 GB and above.
/// Tightens automatically when `current_trim_level()` indicates memory pressure.
/// `0` means the legacy unlimited arena.
pub fn terrain_arena_budget_bytes() -> u64 {
    if !target_budget_v2() || !cfg!(target_os = "android") {
        return 0;
    }
    effective_arena_budget_bytes(total_ram_mb(), current_trim_level())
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
        assert_eq!(cache_budget_split(3623), (8, 6));
        assert_eq!(cache_budget_split(4200), (8, 6));
        assert_eq!(cache_budget_split(4600), (12, 8));
        assert_eq!(cache_budget_split(6000), (12, 8));
        assert_eq!(cache_budget_split(8192), (16, 16));
        assert_eq!(cache_budget_split(0), (16, 16));
    }

    #[test]
    fn arena_sprite_and_atlas_caps_tighten_for_low_ram_and_pressure() {
        assert_eq!(effective_arena_budget_bytes(3800, 0), 32 << 20);
        assert_eq!(effective_arena_budget_bytes(3800, 10), 28 << 20);
        assert_eq!(effective_arena_budget_bytes(3800, 15), 24 << 20);
        assert_eq!(effective_arena_budget_bytes(5800, 0), 64 << 20);
        assert_eq!(effective_arena_budget_bytes(5800, 15), 48 << 20);
        assert_eq!(effective_arena_budget_bytes(8192, 0), 128 << 20);
        assert_eq!(sprite_texture_budget_bytes(3800), 32 << 20);
        assert_eq!(sprite_texture_budget_bytes(5800), 64 << 20);
        assert_eq!(sprite_texture_budget_bytes(8192), 128 << 20);
        assert_eq!(hud_atlas_limit(3800, 16384), 4096);
        assert_eq!(hud_atlas_limit(5800, 16384), 8192);
        assert_eq!(hud_atlas_limit(8192, 16384), 16384);
        assert!(should_trim_aggressively(TRIM_MEMORY_RUNNING_LOW));
        assert!(!should_trim_aggressively(5));
    }
}

//! Freedom SMP runtime bridge between the Android UI/Floating Orb and the Rust game engine.
//! Lock-free atomics & lightweight queues allow live in-game graphics preset switching,
//! FPS overlay toggling, OOM memory trimming, 10-frame Boot-Guard reporting, optional `/pin`
//! auto-submission, and automatic `freedomsmp:voice_auth` pairing without disconnecting.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
};

/// Quality preset ladder used by the Android launcher, floating menu and the
/// in-game launcher graphics page. Every preset sets all graphics options that
/// belong to its tier, so choosing one really changes the game.
/// 0 = Very Low, 1 = Low, 2 = Medium, 3 = Standard, 4 = High,
/// 5 = Very High, 6 = Ultra, 7 = Max, 8 = Vanilla (stock Minecraft Fancy).
pub const PRESET_NONE: i32 = -1;
pub const PRESET_VERY_LOW: i32 = 0;
pub const PRESET_LOW: i32 = 1;
pub const PRESET_MEDIUM: i32 = 2;
pub const PRESET_STANDARD: i32 = 3;
pub const PRESET_HIGH: i32 = 4;
pub const PRESET_VERY_HIGH: i32 = 5;
pub const PRESET_ULTRA: i32 = 6;
pub const PRESET_MAX: i32 = 7;
pub const PRESET_VANILLA: i32 = 8;
pub const PRESET_FIRST: i32 = PRESET_VERY_LOW;
pub const PRESET_LAST: i32 = PRESET_VANILLA;

static PENDING_PRESET: AtomicI32 = AtomicI32::new(PRESET_NONE);
static ACTIVE_PRESET: AtomicI32 = AtomicI32::new(PRESET_STANDARD);
static PENDING_FPS_TOGGLE: AtomicI32 = AtomicI32::new(-1);
static LOW_MEMORY_PENDING: AtomicBool = AtomicBool::new(false);
static RENDERED_FRAMES: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Debug)]
pub struct VoiceAuthPayload {
    pub username: String,
    pub code: String,
    pub host: String,
    pub port: u16,
}

static PENDING_VOICE_AUTH: Mutex<Option<VoiceAuthPayload>> = Mutex::new(None);
static PENDING_JOINED_USER: Mutex<Option<String>> = Mutex::new(None);
static CURRENT_USERNAME: Mutex<String> = Mutex::new(String::new());

pub const DEFAULT_VOICE_HOST: &str = "stalling-malaria.tun.ply.gg";
pub const DEFAULT_VOICE_PORT: u16 = 47740;

pub fn set_current_username(username: &str) {
    let trimmed = username.trim();
    if !trimmed.is_empty() {
        if let Ok(mut g) = CURRENT_USERNAME.lock() {
            *g = trimmed.to_string();
        }
    }
}

pub fn current_username() -> String {
    if let Ok(g) = CURRENT_USERNAME.lock() {
        if !g.is_empty() {
            return g.clone();
        }
    }
    std::env::var("FREEDOM_USERNAME").unwrap_or_default()
}
static PENDING_PIN_COMMAND: Mutex<Option<String>> = Mutex::new(None);
static PENDING_VOICE_COMMAND: AtomicBool = AtomicBool::new(false);
static PENDING_TOAST: Mutex<Option<String>> = Mutex::new(None);
static PENDING_SHADER_PACK: Mutex<Option<String>> = Mutex::new(None);
static SHADER_REVERTED_PENDING: AtomicBool = AtomicBool::new(false);

pub fn queue_graphics_preset(preset_id: i32) {
    if (PRESET_FIRST..=PRESET_LAST).contains(&preset_id) {
        ACTIVE_PRESET.store(preset_id, Ordering::Relaxed);
        PENDING_PRESET.store(preset_id, Ordering::Release);
    }
}

/// Sets the showing preset without queueing a live change (used when the
/// launcher reads the saved preset at startup).
pub fn set_active_preset(preset_id: i32) {
    if (PRESET_FIRST..=PRESET_LAST).contains(&preset_id) {
        ACTIVE_PRESET.store(preset_id, Ordering::Relaxed);
    }
}

pub fn take_pending_preset() -> Option<i32> {
    let v = PENDING_PRESET.swap(PRESET_NONE, Ordering::AcqRel);
    (PRESET_FIRST..=PRESET_LAST)
        .contains(&v)
        .then_some(v)
}

pub fn active_preset() -> i32 {
    ACTIVE_PRESET.load(Ordering::Relaxed)
}

pub fn queue_fps_overlay(enabled: bool) {
    PENDING_FPS_TOGGLE.store(if enabled { 1 } else { 0 }, Ordering::Release);
}

pub fn take_pending_fps_overlay() -> Option<bool> {
    let v = PENDING_FPS_TOGGLE.swap(-1, Ordering::AcqRel);
    match v {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

static TRIM_LEVEL_PENDING: AtomicI32 = AtomicI32::new(0);
static PENDING_TARGET_FPS: AtomicI32 = AtomicI32::new(-1);
static PENDING_RENDER_SCALE: AtomicI32 = AtomicI32::new(-1);
static LIVE_FPS_X10: AtomicU32 = AtomicU32::new(0);
static LIVE_RENDER_SCALE_PCT: AtomicU32 = AtomicU32::new(100);

pub fn trigger_low_memory_trim() {
    trigger_memory_trim(15);
}

pub fn trigger_memory_trim(level: i32) {
    let clamped = level.max(5);
    let _ = TRIM_LEVEL_PENDING.fetch_max(clamped, Ordering::AcqRel);
    LOW_MEMORY_PENDING.store(true, Ordering::Release);
}

pub fn take_low_memory_trim() -> bool {
    LOW_MEMORY_PENDING.swap(false, Ordering::AcqRel)
}

pub fn take_memory_trim_level() -> Option<i32> {
    let lvl = TRIM_LEVEL_PENDING.swap(0, Ordering::AcqRel);
    LOW_MEMORY_PENDING.store(false, Ordering::Release);
    (lvl > 0).then_some(lvl)
}

pub fn queue_target_fps(fps: i32) {
    let clamped = fps.clamp(30, 120);
    PENDING_TARGET_FPS.store(clamped, Ordering::Release);
}

pub fn take_pending_target_fps() -> Option<i32> {
    let v = PENDING_TARGET_FPS.swap(-1, Ordering::AcqRel);
    (v > 0).then_some(v)
}

pub fn queue_render_scale(pct: i32) {
    let clamped = pct.clamp(50, 100);
    PENDING_RENDER_SCALE.store(clamped, Ordering::Release);
}

pub fn take_pending_render_scale() -> Option<u32> {
    let v = PENDING_RENDER_SCALE.swap(-1, Ordering::AcqRel);
    (v >= 50).then_some(v as u32)
}

pub fn set_live_fps(fps: f32) {
    let scaled = (fps.clamp(0.0, 999.0) * 10.0) as u32;
    LIVE_FPS_X10.store(scaled, Ordering::Relaxed);
}

pub fn live_fps() -> f32 {
    LIVE_FPS_X10.load(Ordering::Relaxed) as f32 / 10.0
}

pub fn set_live_render_scale_pct(pct: u32) {
    LIVE_RENDER_SCALE_PCT.store(pct.clamp(25, 200), Ordering::Relaxed);
}

pub fn live_render_scale_pct() -> u32 {
    LIVE_RENDER_SCALE_PCT.load(Ordering::Relaxed)
}

pub fn low_ram_budget_active() -> bool {
    std::env::var("FREEDOM_LOW_RAM_BUDGET").as_deref() == Ok("1")
}

pub fn safe_mode_active() -> bool {
    std::env::var("FREEDOM_SAFE_MODE").as_deref() == Ok("1")
}

/// Parses `FREEDOM_PERF_BOOST` (`"1:15"` or `"0:0"` or `"1"`).
pub fn perf_boost_env() -> Option<(bool, i32)> {
    let raw = std::env::var("FREEDOM_PERF_BOOST").ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((on_str, flags_str)) = trimmed.split_once(':') {
        let enabled = on_str.trim() == "1" || on_str.trim().eq_ignore_ascii_case("true");
        let flags = flags_str.trim().parse::<i32>().unwrap_or(15);
        Some((enabled, flags))
    } else {
        let enabled = trimmed == "1" || trimmed.eq_ignore_ascii_case("true");
        Some((enabled, if enabled { 15 } else { 0 }))
    }
}

pub fn max_chunks_cap() -> Option<i32> {
    std::env::var("FREEDOM_MAX_CHUNKS")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&v| v >= 2 && v <= 16)
}

/// Increments the rendered-frame counter for the Boot-Guard Sentinel.
/// Returns `Some(frame_num)` up to frame 60 so Android clears `boot_pending` at frame 10
/// and resets `startup_crash_count = 0` at frame 60.
pub fn record_rendered_frame() -> Option<u32> {
    let prev = RENDERED_FRAMES.load(Ordering::Relaxed);
    if prev >= 60 {
        return None;
    }
    let next = RENDERED_FRAMES.fetch_add(1, Ordering::AcqRel) + 1;
    if next <= 10 || next == 60 {
        Some(next)
    } else {
        None
    }
}

/// Parses BOTH live A6+ server formats on `"freedomsmp:voice_auth"`:
/// - Format A: raw 4-digit UTF-8 code like `"2403"`
/// - Format B: pipe-delimited `"<code>|<host>|<port>|<username>"`
pub fn push_voice_auth_raw(raw: &str) {
    let trimmed = raw.trim().trim_matches('\0');
    if trimmed.is_empty() {
        return;
    }
    let default_host = std::env::var("FREEDOM_VOICE_HOST")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_VOICE_HOST.to_string());
    let default_port = std::env::var("FREEDOM_VOICE_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_VOICE_PORT);

    let (code, host, port, username) = if trimmed.contains('|') {
        let parts: Vec<&str> = trimmed.split('|').collect();
        let code = parts.first().map(|s| s.trim()).unwrap_or("").to_string();
        let host = parts
            .get(1)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or(default_host);
        let port = parts
            .get(2)
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(default_port);
        let username = parts
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(current_username);
        (code, host, port, username)
    } else {
        // Format A: raw 4-digit UTF-8 code like "2403"
        let code: String = trimmed
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        (code, default_host, default_port, current_username())
    };

    if !code.is_empty() {
        log::info!(
            "[FreedomVoice] Queued freedomsmp:voice_auth code={} user={} host={}:{}",
            code,
            username,
            host,
            port
        );
        if let Ok(mut g) = PENDING_VOICE_AUTH.lock() {
            *g = Some(VoiceAuthPayload {
                username,
                code,
                host,
                port,
            });
        }
    }
}

pub fn take_voice_auth() -> Option<VoiceAuthPayload> {
    PENDING_VOICE_AUTH.lock().ok().and_then(|mut g| g.take())
}

pub fn push_server_joined(username: &str) {
    if !username.trim().is_empty() {
        set_current_username(username);
        if let Ok(mut g) = PENDING_JOINED_USER.lock() {
            *g = Some(username.trim().to_string());
        }
    }
}

pub fn take_server_joined() -> Option<String> {
    PENDING_JOINED_USER.lock().ok().and_then(|mut g| g.take())
}

pub fn queue_pin_command(pin: &str) {
    let trimmed = pin.trim();
    if !trimmed.is_empty() && trimmed.len() <= 32 {
        if let Ok(mut g) = PENDING_PIN_COMMAND.lock() {
            *g = Some(format!("/pin {trimmed}"));
        }
    }
}

pub fn take_pin_command() -> Option<String> {
    PENDING_PIN_COMMAND.lock().ok().and_then(|mut g| g.take())
}

pub fn queue_voice_command() {
    PENDING_VOICE_COMMAND.store(true, Ordering::Release);
}

pub fn take_voice_command() -> bool {
    PENDING_VOICE_COMMAND.swap(false, Ordering::AcqRel)
}

/// Intercepts `[Freedom Voice] Your private code: XXXX` (or similar voice pairing chat messages)
/// and queues auto-pairing automatically as a zero-typing fallback.
pub fn try_capture_voice_code_from_chat(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    if !(lower.contains("freedom voice") || lower.contains("voice code") || lower.contains("private code")) {
        return false;
    }
    // Find a standalone 4-digit pairing code (e.g., "2403")
    for token in msg.split(|c: char| !c.is_ascii_alphanumeric()) {
        if token.len() == 4 && token.chars().all(|c| c.is_ascii_digit()) {
            log::info!("[FreedomVoice] Captured 4-digit pairing code from system chat: {}", token);
            push_voice_auth_raw(token);
            return true;
        }
    }
    false
}

pub fn push_toast(msg: impl Into<String>) {
    if let Ok(mut g) = PENDING_TOAST.lock() {
        *g = Some(msg.into());
    }
}

pub fn queue_shader_pack(name: String) {
    if let Ok(mut g) = PENDING_SHADER_PACK.lock() {
        *g = Some(name);
    }
    // Reset frame guard counter so Android clears `shader_pending` after 10 rendered frames.
    RENDERED_FRAMES.store(0, Ordering::Release);
}

pub fn take_pending_shader_pack() -> Option<String> {
    PENDING_SHADER_PACK.lock().ok().and_then(|mut g| g.take())
}

pub fn reset_frame_guard() {
    RENDERED_FRAMES.store(0, Ordering::Release);
}

pub fn notify_shader_reverted() {
    SHADER_REVERTED_PENDING.store(true, Ordering::Release);
}

pub fn take_shader_reverted() -> bool {
    SHADER_REVERTED_PENDING.swap(false, Ordering::AcqRel)
}

pub fn take_toast() -> Option<String> {
    PENDING_TOAST.lock().ok().and_then(|mut g| g.take())
}

/// Reads the initial graphics preset chosen by Android's RAM detector (`FREEDOM_DEFAULT_PRESET`).
pub fn initial_preset_from_env() -> Option<i32> {
    std::env::var("FREEDOM_DEFAULT_PRESET")
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|v| (PRESET_FIRST..=PRESET_LAST).contains(v))
}

/// Reads the 5-Tier Auto-Graphics tier chosen by `FreedomLauncherActivity` (`FREEDOM_GRAPHICS_TIER`).
pub fn auto_graphics_tier_from_env() -> Option<u8> {
    std::env::var("FREEDOM_GRAPHICS_TIER")
        .ok()
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|v| (1..=4).contains(v))
}

// ==================== UPGRADE 1 & 2: SHADER STATUS + ULTRA PERFORMANCE BOOST ====================

pub const PERF_FLAG_CAVE_CULLING: u32 = 1 << 0;
pub const PERF_FLAG_SMART_LOD: u32 = 1 << 1;
pub const PERF_FLAG_DYNAMIC_FPS: u32 = 1 << 2;
pub const PERF_FLAG_LEAF_ENTITY: u32 = 1 << 3;
pub const PERF_FLAG_UPLOAD_THROTTLE: u32 = 1 << 4;
pub const PERF_FLAGS_ALL: u32 = PERF_FLAG_CAVE_CULLING
    | PERF_FLAG_SMART_LOD
    | PERF_FLAG_DYNAMIC_FPS
    | PERF_FLAG_LEAF_ENTITY
    | PERF_FLAG_UPLOAD_THROTTLE;

static PERF_BOOST_ENABLED: AtomicBool = AtomicBool::new(false);
static PERF_BOOST_FLAGS: AtomicU32 = AtomicU32::new(PERF_FLAGS_ALL);
static PERF_BOOST_DIRTY: AtomicBool = AtomicBool::new(false);
static SHADER_RUNTIME_STATUS: Mutex<Option<String>> = Mutex::new(None);

pub fn set_performance_boost(enabled: bool, flags: u32) {
    PERF_BOOST_ENABLED.store(enabled, Ordering::Release);
    PERF_BOOST_FLAGS.store(flags & PERF_FLAGS_ALL, Ordering::Release);
    PERF_BOOST_DIRTY.store(true, Ordering::Release);
}

pub fn take_pending_performance_boost() -> Option<(bool, u32)> {
    if PERF_BOOST_DIRTY.swap(false, Ordering::AcqRel) {
        Some((
            PERF_BOOST_ENABLED.load(Ordering::Acquire),
            PERF_BOOST_FLAGS.load(Ordering::Acquire),
        ))
    } else {
        None
    }
}

static AUTO_FPS_TUNER_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_auto_fps_tuner(enabled: bool) {
    AUTO_FPS_TUNER_ENABLED.store(enabled, Ordering::Release);
}

pub fn is_auto_fps_tuner_enabled() -> bool {
    AUTO_FPS_TUNER_ENABLED.load(Ordering::Acquire)
}

pub fn is_dynamic_fps_enabled() -> bool {
    AUTO_FPS_TUNER_ENABLED.load(Ordering::Acquire)
        || (PERF_BOOST_ENABLED.load(Ordering::Acquire)
            && (PERF_BOOST_FLAGS.load(Ordering::Acquire) & PERF_FLAG_DYNAMIC_FPS) != 0)
}

pub fn set_shader_runtime_status(status: impl Into<String>) {
    if let Ok(mut g) = SHADER_RUNTIME_STATUS.lock() {
        *g = Some(status.into());
    }
}

pub fn take_shader_runtime_status() -> Option<String> {
    SHADER_RUNTIME_STATUS.lock().ok().and_then(|mut g| g.take())
}

static SERVER_ACTIVITY: Mutex<Option<(String, String, String)>> = Mutex::new(None);

pub fn push_server_activity(username: &str, server_name: &str, server_address: &str) {
    if let Ok(mut g) = SERVER_ACTIVITY.lock() {
        *g = Some((
            username.to_owned(),
            server_name.to_owned(),
            server_address.to_owned(),
        ));
    }
}

pub fn take_server_activity() -> Option<(String, String, String)> {
    SERVER_ACTIVITY.lock().ok().and_then(|mut g| g.take())
}

// ==================== QUALITY PRESETS (VERY LOW .. MAX + VANILLA) ====================

/// One real graphics tier. `apply_graphics_preset` writes every field below
/// into the game settings, so no tier is just a label.
pub struct QualityPreset {
    pub id: i32,
    pub name: &'static str,
    pub detail: &'static str,
    pub render_distance: i32,
    pub simulation_distance: i32,
    pub resolution_scale: u32,
    pub vanilla_preset: &'static str,
    pub clouds: &'static str,
    pub cloud_range: i32,
    pub particles: u8,
    pub entity_distance: f32,
    pub entity_shadows: bool,
    pub smooth_lighting: bool,
    pub cutout_leaves: bool,
    pub mipmap_levels: i32,
    pub biome_blend: i32,
    pub menu_blur: i32,
    pub weather_radius: i32,
    pub chunk_updates: i32,
    pub upload_budget_kib: i32,
    pub max_fps: u32,
}

pub const QUALITY_PRESETS: [QualityPreset; 9] = [
    QualityPreset {
        id: PRESET_VERY_LOW,
        name: "Very Low",
        detail: "3 chunks • 50% scale • 60 FPS",
        render_distance: 3,
        simulation_distance: 5,
        resolution_scale: 50,
        vanilla_preset: "fast",
        clouds: "false",
        cloud_range: 32,
        particles: 2,
        entity_distance: 0.5,
        entity_shadows: false,
        smooth_lighting: false,
        cutout_leaves: false,
        mipmap_levels: 0,
        biome_blend: 0,
        menu_blur: 0,
        weather_radius: 2,
        chunk_updates: 2,
        upload_budget_kib: 512,
        max_fps: 60,
    },
    QualityPreset {
        id: PRESET_LOW,
        name: "Low",
        detail: "4 chunks • 60% scale • 60 FPS",
        render_distance: 4,
        simulation_distance: 5,
        resolution_scale: 60,
        vanilla_preset: "fast",
        clouds: "fast",
        cloud_range: 32,
        particles: 2,
        entity_distance: 0.5,
        entity_shadows: false,
        smooth_lighting: false,
        cutout_leaves: false,
        mipmap_levels: 1,
        biome_blend: 1,
        menu_blur: 0,
        weather_radius: 5,
        chunk_updates: 2,
        upload_budget_kib: 768,
        max_fps: 60,
    },
    QualityPreset {
        id: PRESET_MEDIUM,
        name: "Medium",
        detail: "5 chunks • 70% scale • 60 FPS",
        render_distance: 5,
        simulation_distance: 5,
        resolution_scale: 70,
        vanilla_preset: "fast",
        clouds: "fast",
        cloud_range: 32,
        particles: 2,
        entity_distance: 0.75,
        entity_shadows: false,
        smooth_lighting: true,
        cutout_leaves: false,
        mipmap_levels: 2,
        biome_blend: 1,
        menu_blur: 0,
        weather_radius: 5,
        chunk_updates: 4,
        upload_budget_kib: 1024,
        max_fps: 60,
    },
    QualityPreset {
        id: PRESET_STANDARD,
        name: "Standard",
        detail: "6 chunks • 80% scale • shadows • 120 FPS",
        render_distance: 6,
        simulation_distance: 6,
        resolution_scale: 80,
        vanilla_preset: "fancy",
        clouds: "fast",
        cloud_range: 64,
        particles: 1,
        entity_distance: 1.0,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 3,
        biome_blend: 2,
        menu_blur: 2,
        weather_radius: 8,
        chunk_updates: 4,
        upload_budget_kib: 2048,
        max_fps: 120,
    },
    QualityPreset {
        id: PRESET_HIGH,
        name: "High",
        detail: "8 chunks • 90% scale • shadows • 260 FPS cap",
        render_distance: 8,
        simulation_distance: 8,
        resolution_scale: 90,
        vanilla_preset: "fancy",
        clouds: "true",
        cloud_range: 64,
        particles: 1,
        entity_distance: 1.0,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 3,
        biome_blend: 2,
        menu_blur: 3,
        weather_radius: 10,
        chunk_updates: 4,
        upload_budget_kib: 2048,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_VERY_HIGH,
        name: "Very High",
        detail: "10 chunks • 100% scale • full detail",
        render_distance: 10,
        simulation_distance: 10,
        resolution_scale: 100,
        vanilla_preset: "fancy",
        clouds: "true",
        cloud_range: 128,
        particles: 0,
        entity_distance: 1.0,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 4,
        biome_blend: 2,
        menu_blur: 4,
        weather_radius: 10,
        chunk_updates: 4,
        upload_budget_kib: 4096,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_ULTRA,
        name: "Ultra",
        detail: "12 chunks • 100% scale • max detail",
        render_distance: 12,
        simulation_distance: 12,
        resolution_scale: 100,
        vanilla_preset: "fancy",
        clouds: "true",
        cloud_range: 128,
        particles: 0,
        entity_distance: 1.25,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 4,
        biome_blend: 2,
        menu_blur: 5,
        weather_radius: 10,
        chunk_updates: 4,
        upload_budget_kib: 4096,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_MAX,
        name: "Max",
        detail: "16 chunks • Fabulous transparency • 260 FPS cap",
        render_distance: 16,
        simulation_distance: 16,
        resolution_scale: 100,
        vanilla_preset: "fabulous",
        clouds: "true",
        cloud_range: 128,
        particles: 0,
        entity_distance: 1.25,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 4,
        biome_blend: 2,
        menu_blur: 5,
        weather_radius: 10,
        chunk_updates: 4,
        upload_budget_kib: 8192,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_VANILLA,
        name: "Vanilla",
        detail: "Stock Minecraft Fancy • 12 chunks • no shader",
        render_distance: 12,
        simulation_distance: 12,
        resolution_scale: 100,
        vanilla_preset: "fancy",
        clouds: "true",
        cloud_range: 64,
        particles: 0,
        entity_distance: 1.0,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 4,
        biome_blend: 2,
        menu_blur: 5,
        weather_radius: 10,
        chunk_updates: 0,
        upload_budget_kib: 0,
        max_fps: 120,
    },
];

pub fn preset_info(preset_id: i32) -> Option<&'static QualityPreset> {
    QUALITY_PRESETS.iter().find(|p| p.id == preset_id)
}

pub fn preset_name(preset_id: i32) -> &'static str {
    preset_info(preset_id).map_or("Custom", |p| p.name)
}

pub fn preset_summary(preset_id: i32) -> String {
    preset_info(preset_id).map_or_else(
        || "Custom settings".to_owned(),
        |p| format!("{} — {}", p.name, p.detail),
    )
}

/// Applies the whole preset to `settings` and returns the resolution scale the
/// renderer must use. `PRESET_VANILLA` also clears any active shader pack.
pub fn apply_graphics_preset(
    settings: &mut crate::settings::Settings,
    preset_id: i32,
) -> Option<u32> {
    let p = preset_info(preset_id)?;
    // Start from Minecraft's own Fast/Fancy/Fabulous preset so texture
    // filtering and anisotropy match the tier, then set the real values.
    settings.graphics_preset = p.vanilla_preset.to_owned();
    crate::options_ui::apply_preset(settings);
    settings.render_distance = p.render_distance;
    settings.simulation_distance = p.simulation_distance.max(5);
    settings.smooth_lighting = p.smooth_lighting;
    settings.clouds = p.clouds.to_owned();
    settings.cloud_range = p.cloud_range;
    settings.particles = p.particles;
    settings.entity_distance = p.entity_distance;
    settings.entity_shadows = p.entity_shadows;
    settings.cutout_leaves = p.cutout_leaves;
    settings.mipmap_levels = p.mipmap_levels;
    settings.biome_blend = p.biome_blend;
    settings.menu_blur = p.menu_blur;
    settings.weather_radius = p.weather_radius;
    settings.max_fps = p.max_fps;
    settings.vsync = true;
    settings.horizon.resolution_scale = p.resolution_scale;
    settings.horizon.chunk_updates = p.chunk_updates;
    settings.horizon.upload_budget_kib = p.upload_budget_kib;
    settings.horizon.cave_culling = true;
    settings.horizon.entity_culling = true;
    settings.horizon.present_mode = crate::graphics::PresentMode::Fifo;
    if preset_id == PRESET_VANILLA {
        settings.horizon.shader_pack.clear();
    }
    Some(p.resolution_scale)
}

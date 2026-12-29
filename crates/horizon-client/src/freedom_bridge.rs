//! Freedom SMP runtime bridge between the Android UI/Floating Orb and the Rust game engine.
//! Lock-free atomics & lightweight queues allow live in-game graphics preset switching,
//! FPS overlay toggling, OOM memory trimming, 10-frame Boot-Guard reporting, optional `/pin`
//! auto-submission, and automatic `freedomsmp:voice_auth` pairing without disconnecting.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, Ordering},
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
static SHOW_COORDINATES: AtomicBool = AtomicBool::new(true);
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

/// File name used for shader pack compile error reports on every platform.
pub const SHADER_ERROR_FILE: &str = "freedom_shader_error.txt";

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
        if !g.trim().is_empty() {
            return g.trim().to_owned();
        }
    }
    std::env::var("FREEDOM_USERNAME")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}
static PENDING_PIN_COMMAND: Mutex<Option<String>> = Mutex::new(None);
static PENDING_QUICK_COMMAND: Mutex<Option<String>> = Mutex::new(None);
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

pub fn set_show_coordinates(enabled: bool) {
    SHOW_COORDINATES.store(enabled, Ordering::Relaxed);
}

pub fn show_coordinates_enabled() -> bool {
    SHOW_COORDINATES.load(Ordering::Relaxed)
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

static PENDING_RENDER_DISTANCE: AtomicI32 = AtomicI32::new(-1);
static PENDING_DISPLAY_HZ: AtomicI32 = AtomicI32::new(-1);
static ACTIVE_DISPLAY_HZ: AtomicI32 = AtomicI32::new(0);
static DISPLAY_HZ_SET: AtomicBool = AtomicBool::new(false);

/// Live render-distance slider (2..=16 chunks).
pub fn queue_render_distance(chunks: i32) {
    PENDING_RENDER_DISTANCE.store(chunks.clamp(2, 16), Ordering::Release);
}

pub fn take_pending_render_distance() -> Option<i32> {
    let v = PENDING_RENDER_DISTANCE.swap(-1, Ordering::AcqRel);
    (2..=16).contains(&v).then_some(v)
}

/// Saved slider value exported by Java (`FREEDOM_RENDER_DISTANCE`) at startup.
pub fn render_distance_from_env() -> Option<i32> {
    std::env::var("FREEDOM_RENDER_DISTANCE")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(|v| v.clamp(2, 16))
}

/// Normalizes a display-refresh request: 0 = Auto/Uncapped (system choice, no
/// forced rate); explicit tiers are 40/60/70/90/120 (144/165 pass through for
/// panels that expose them); anything else snaps to the nearest tier.
pub fn normalize_display_hz(hz: i32) -> i32 {
    match hz {
        0 | 40 | 60 | 70 | 90 | 120 | 144 | 165 => hz,
        i32::MIN..=-1 => 0,
        1..=49 => 40,
        50..=64 => 60,
        65..=79 => 70,
        80..=104 => 90,
        105..=143 => 120,
        145..=164 => 144,
        _ => 165,
    }
}

/// Live display-refresh selector: 0 = Auto/Uncapped, or 40/60/70/90/120 Hz.
pub fn queue_display_hz(hz: i32) {
    let normalized = normalize_display_hz(hz);
    ACTIVE_DISPLAY_HZ.store(normalized, Ordering::Release);
    DISPLAY_HZ_SET.store(true, Ordering::Release);
    PENDING_DISPLAY_HZ.store(normalized, Ordering::Release);
}

pub fn take_pending_display_hz() -> Option<i32> {
    let v = PENDING_DISPLAY_HZ.swap(-1, Ordering::AcqRel);
    (v >= 0).then_some(v)
}

pub fn active_display_hz() -> i32 {
    ACTIVE_DISPLAY_HZ.load(Ordering::Relaxed)
}

/// The refresh rate the player picked, from the live selector, else the
/// `FREEDOM_DISPLAY_HZ` env exported by Java, else the legacy
/// `FREEDOM_MAX_REFRESH_HZ`. `Some(0)` means Auto/Uncapped.
pub fn preferred_display_hz() -> Option<i32> {
    if DISPLAY_HZ_SET.load(Ordering::Relaxed) {
        return Some(active_display_hz());
    }
    if let Some(hz) = display_hz_from_env() {
        return Some(hz);
    }
    std::env::var("FREEDOM_MAX_REFRESH_HZ")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .map(normalize_display_hz)
}

/// Parses `FREEDOM_DISPLAY_HZ` ("0" = Auto/Uncapped, or 40/60/70/90/120).
pub fn display_hz_from_env() -> Option<i32> {
    let raw = std::env::var("FREEDOM_DISPLAY_HZ").ok()?;
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("uncapped") {
        return Some(0);
    }
    trimmed.parse::<i32>().ok().map(normalize_display_hz)
}

/// Real app version code for security payloads: the Java-exported
/// `FREEDOM_APP_VERSION_CODE`, never 0.
pub fn app_version_code() -> u32 {
    std::env::var("FREEDOM_APP_VERSION_CODE")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(32)
}

/// Saved shader choice exported by Java (`FREEDOM_ACTIVE_SHADER`) before
/// native init, so a built-in shader survives relaunch instead of resetting
/// to OFF.
pub fn saved_active_shader_from_env() -> Option<String> {
    let raw = std::env::var("FREEDOM_ACTIVE_SHADER").ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Maps a shader name to a built-in single-pass style, if it is one:
/// complementary -> 1, bsl -> 2, sildur -> 3, empty/off/vanilla -> 0.
pub fn builtin_shader_style_for(name: &str) -> Option<(u32, &'static str)> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "off" || lower == "vanilla" || lower == "none" {
        return Some((0, "OFF (Vanilla)"));
    }
    // Real native WGSL `.hshader` packs must never be hijacked by the
    // single-pass lite lighting look names below.
    if lower.ends_with(".hshader") {
        return None;
    }
    if lower.contains("complementary") {
        Some((1, "Lite Look: Complementary (No Shadows)"))
    } else if lower.contains("bsl") {
        Some((2, "Lite Look: BSL Soft (No Shadows)"))
    } else if lower.contains("sildur") {
        Some((3, "Lite Look: Sildur Vibrant (No Shadows)"))
    } else {
        None
    }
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

/// Phase 4 flag parser (same rules as `memory_governor::parse_flag`).
fn phase4_env_flag(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(value) => {
            let trimmed = value.trim();
            if trimmed == "1"
                || trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("on")
            {
                true
            } else if trimmed == "0"
                || trimmed.eq_ignore_ascii_case("false")
                || trimmed.eq_ignore_ascii_case("off")
            {
                false
            } else {
                default
            }
        }
        Err(_) => default,
    }
}

/// `FREEDOM_TARGET_BUDGET_V2` (default on): memory diet, target budget and
/// reduced cache sizes on Android.
pub fn target_budget_v2() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| phase4_env_flag("FREEDOM_TARGET_BUDGET_V2", true))
}

/// `FREEDOM_FRAME_GOVERNOR` (default OFF — 100% manual graphics control).
pub fn frame_governor_enabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| phase4_env_flag("FREEDOM_FRAME_GOVERNOR", false))
}

/// `FREEDOM_RENDER_THREAD` (honestly default off until dedicated ANativeWindow
/// ownership replaces the stub worker).
pub fn render_thread_enabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| phase4_env_flag("FREEDOM_RENDER_THREAD", false))
}

/// `FREEDOM_AUTO_LOD` (default OFF so stock upstream Horizon rendering matches 1:1).
pub fn auto_lod_enabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| phase4_env_flag("FREEDOM_AUTO_LOD", false))
}

/// Effective Phase 4 flags for diagnostics: `NAME=0|1` pairs.
pub fn phase4_flags_summary() -> String {
    let flag = |name: &str, default: bool| u8::from(phase4_env_flag(name, default));
    format!(
        "UI={},TGT={},PKT={},GRD={},RTH={},GOV={},PIPE={},ALOD={}",
        flag("FREEDOM_UI_ZERO_BLOCK", true),
        flag("FREEDOM_TARGET_BUDGET_V2", true),
        flag("FREEDOM_PACKED_TERRAIN", false),
        flag("FREEDOM_GREEDY_MESH", false),
        flag("FREEDOM_RENDER_THREAD", false),
        flag("FREEDOM_FRAME_GOVERNOR", false),
        flag("FREEDOM_PIPELINE_CACHE", true),
        flag("FREEDOM_AUTO_LOD", false),
    )
}

// Android thermal status (PowerManager.THERMAL_STATUS_*, 0 = none) and the
// largest main-thread stall seen since the last read. Both feed the future
// frame governor and the live diagnostics.
static THERMAL_STATUS: AtomicI32 = AtomicI32::new(0);
static UI_STALL_MS: AtomicI64 = AtomicI64::new(0);

pub fn set_thermal_status(status: i32) {
    THERMAL_STATUS.store(status.clamp(0, 6), Ordering::Relaxed);
}

pub fn thermal_status() -> i32 {
    THERMAL_STATUS.load(Ordering::Relaxed)
}

pub fn note_ui_stall_ms(elapsed_ms: i64) {
    if elapsed_ms > 0 {
        UI_STALL_MS.fetch_max(elapsed_ms, Ordering::Relaxed);
    }
}

pub fn take_ui_stall_ms() -> i64 {
    UI_STALL_MS.swap(0, Ordering::AcqRel)
}

pub fn peek_ui_stall_ms() -> i64 {
    UI_STALL_MS.load(Ordering::Relaxed)
}

pub fn low_ram_budget_active() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| std::env::var("FREEDOM_LOW_RAM_BUDGET").as_deref() == Ok("1"))
}

pub fn safe_mode_active() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| std::env::var("FREEDOM_SAFE_MODE").as_deref() == Ok("1"))
}

/// Parses `FREEDOM_PERF_BOOST` (`"1:15"` or `"0:0"` or `"1"`). Cached once per process.
pub fn perf_boost_env() -> Option<(bool, i32)> {
    static CACHED: std::sync::OnceLock<Option<(bool, i32)>> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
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
    })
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

/// Allowlisted 1-tap shortcuts (`home`, `spawn`, `sethome`, `voice`, `hub`, `lobby`)
/// plus strictly validated waypoint teleports (`tp @s <int> <int|~> <int>`).
pub fn queue_quick_command(cmd: &str) {
    let clean = cmd.trim().trim_start_matches('/').to_owned();
    let lower = clean.to_ascii_lowercase();
    let allowed = matches!(
        lower.as_str(),
        "home" | "spawn" | "sethome" | "back" | "voice" | "hub" | "lobby"
    ) || is_safe_waypoint_tp(&lower);
    if allowed {
        if let Ok(mut g) = PENDING_QUICK_COMMAND.lock() {
            *g = Some(lower);
        }
    }
}

fn is_safe_waypoint_tp(lower: &str) -> bool {
    let parts: Vec<&str> = lower.split_whitespace().collect();
    if parts.len() != 5 || parts[0] != "tp" || parts[1] != "@s" {
        return false;
    }
    let ok_coord = |s: &str| s == "~" || s.parse::<i32>().is_ok_and(|v| v.abs() <= 30_000_000);
    let ok_y = |s: &str| s == "~" || s.parse::<i32>().is_ok_and(|v| (-64..=512).contains(&v));
    ok_coord(parts[2]) && ok_y(parts[3]) && ok_coord(parts[4])
}

pub fn take_quick_command() -> Option<String> {
    PENDING_QUICK_COMMAND.lock().ok().and_then(|mut g| g.take())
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
    // Never push an empty/placeholder name: fall back to the active
    // launcher-entered username (set_current_username / FREEDOM_USERNAME).
    let user = if username.trim().is_empty() {
        current_username()
    } else {
        username.trim().to_owned()
    };
    if user.is_empty() {
        return;
    }
    set_current_username(&user);
    if let Ok(mut g) = SERVER_ACTIVITY.lock() {
        *g = Some((user, server_name.to_owned(), server_address.to_owned()));
    }
}

pub fn take_server_activity() -> Option<(String, String, String)> {
    SERVER_ACTIVITY.lock().ok().and_then(|mut g| g.take())
}

// ===== Per-Server Playtime Telemetry (join / 60s heartbeat / leave) =====

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaytimeEvent {
    pub kind: &'static str, // "join" | "heartbeat" | "leave"
    pub username: String,
    pub mode: &'static str, // "mp" | "sp"
    pub server_address: String,
    pub session_id: String,
    pub elapsed_secs: u32,
}

struct ActivePlaytimeSession {
    username: String,
    mode: &'static str,
    server_address: String,
    session_id: String,
    started_at: std::time::Instant,
    last_heartbeat_at: std::time::Instant,
}

static PLAYTIME_SESSION: Mutex<Option<ActivePlaytimeSession>> = Mutex::new(None);
static PLAYTIME_EVENTS: Mutex<std::collections::VecDeque<PlaytimeEvent>> =
    Mutex::new(std::collections::VecDeque::new());
static PLAYTIME_SEQ: AtomicU32 = AtomicU32::new(1);

fn enqueue_playtime_event(ev: PlaytimeEvent) {
    if let Ok(mut q) = PLAYTIME_EVENTS.lock() {
        while q.len() >= 16 {
            q.pop_front();
        }
        q.push_back(ev);
    }
}

pub fn push_playtime_join(username: &str, is_singleplayer: bool, server_address: &str) {
    let user = if username.trim().is_empty() {
        current_username()
    } else {
        username.trim().to_owned()
    };
    if user.is_empty() {
        return;
    }
    let mode = if is_singleplayer { "sp" } else { "mp" };
    let addr = if is_singleplayer {
        "Singleplayer".to_owned()
    } else if server_address.trim().is_empty() {
        "Unknown".to_owned()
    } else {
        server_address.trim().to_owned()
    };
    let now = std::time::Instant::now();
    let seq = PLAYTIME_SEQ.fetch_add(1, Ordering::Relaxed);
    let unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let session_id = format!("{unix_secs}-{seq}");
    let mut prev_leave = None;
    if let Ok(mut g) = PLAYTIME_SESSION.lock() {
        if let Some(old) = g.as_ref() {
            // Ignore duplicate join for the exact same active session/server.
            if old.mode == mode && old.server_address == addr && old.username == user {
                return;
            }
            let elapsed = now.duration_since(old.last_heartbeat_at).as_secs().min(3600) as u32;
            prev_leave = Some(PlaytimeEvent {
                kind: "leave",
                username: old.username.clone(),
                mode: old.mode,
                server_address: old.server_address.clone(),
                session_id: old.session_id.clone(),
                elapsed_secs: elapsed,
            });
        }
        *g = Some(ActivePlaytimeSession {
            username: user.clone(),
            mode,
            server_address: addr.clone(),
            session_id: session_id.clone(),
            started_at: now,
            last_heartbeat_at: now,
        });
    }
    if let Some(ev) = prev_leave {
        enqueue_playtime_event(ev);
    }
    enqueue_playtime_event(PlaytimeEvent {
        kind: "join",
        username: user,
        mode,
        server_address: addr,
        session_id,
        elapsed_secs: 0,
    });
}

pub fn tick_playtime_heartbeat() {
    let mut emit = None;
    if let Ok(mut g) = PLAYTIME_SESSION.lock() {
        if let Some(s) = g.as_mut() {
            let now = std::time::Instant::now();
            let delta = now.duration_since(s.last_heartbeat_at);
            if delta >= std::time::Duration::from_secs(60) {
                s.last_heartbeat_at = now;
                let elapsed = delta.as_secs().min(3600) as u32;
                let _ = s.started_at;
                emit = Some(PlaytimeEvent {
                    kind: "heartbeat",
                    username: s.username.clone(),
                    mode: s.mode,
                    server_address: s.server_address.clone(),
                    session_id: s.session_id.clone(),
                    elapsed_secs: elapsed,
                });
            }
        }
    }
    if let Some(ev) = emit {
        enqueue_playtime_event(ev);
    }
}

pub fn push_playtime_leave() {
    let old = PLAYTIME_SESSION.lock().ok().and_then(|mut g| g.take());
    if let Some(s) = old {
        let elapsed = std::time::Instant::now()
            .duration_since(s.last_heartbeat_at)
            .as_secs()
            .min(3600) as u32;
        enqueue_playtime_event(PlaytimeEvent {
            kind: "leave",
            username: s.username,
            mode: s.mode,
            server_address: s.server_address,
            session_id: s.session_id,
            elapsed_secs: elapsed,
        });
    }
}

pub fn take_playtime_event() -> Option<PlaytimeEvent> {
    PLAYTIME_EVENTS.lock().ok().and_then(|mut q| q.pop_front())
}

// ===== Live 36-Slot Inventory Snapshot (for Floating Bar P2P Trade) =====

static INVENTORY_JSON: Mutex<String> = Mutex::new(String::new());

pub fn set_inventory_json(json: String) {
    if let Ok(mut g) = INVENTORY_JSON.try_lock() {
        *g = json;
    }
}

pub fn inventory_json() -> String {
    INVENTORY_JSON
        .try_lock()
        .ok()
        .map(|g| {
            if g.is_empty() {
                "[]".to_owned()
            } else {
                g.clone()
            }
        })
        .unwrap_or_else(|| "[]".to_owned())
}

// ===== Phase 3: Player Head Badges (Lv./Ping/Balance/Team), Map Pos & Waypoint =====

#[derive(Clone, Debug, Default)]
pub struct PlayerBadge {
    pub level: u32,
    pub ping_ms: i32,
    pub balance: i64,
    pub team: String,
}

static PLAYER_BADGES: Mutex<Option<std::collections::HashMap<String, PlayerBadge>>> =
    Mutex::new(None);

pub fn set_player_badges_json(json: &str) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json) else {
        return;
    };
    let arr = val
        .as_array()
        .or_else(|| val.get("profiles").and_then(|v| v.as_array()))
        .or_else(|| val.get("players").and_then(|v| v.as_array()));
    let Some(list) = arr else {
        return;
    };
    let mut map = std::collections::HashMap::with_capacity(list.len());
    for entry in list {
        let Some(name) = entry.get("username").and_then(|v| v.as_str()) else {
            continue;
        };
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        map.insert(
            key,
            PlayerBadge {
                level: entry.get("level").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 100) as u32,
                ping_ms: entry.get("ping_ms").and_then(|v| v.as_i64()).unwrap_or(-1) as i32,
                balance: entry.get("balance").and_then(|v| v.as_i64()).unwrap_or(0),
                team: entry
                    .get("team")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned(),
            },
        );
    }
    if let Ok(mut g) = PLAYER_BADGES.lock() {
        *g = Some(map);
    }
}

pub fn player_badge(username: &str) -> Option<PlayerBadge> {
    let key = username.trim().to_ascii_lowercase();
    PLAYER_BADGES
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(&key).cloned()))
}

static PLAYER_POS_JSON: Mutex<String> = Mutex::new(String::new());

// Lock-free position snapshot read by the Android map overlay (`nativeReadMapSnapshot`).
// [x*1000, y*1000, z*1000, (dimension << 32) | (yaw_tenths as u32)].
static MAP_X_MILLI: AtomicI64 = AtomicI64::new(0);
static MAP_Y_MILLI: AtomicI64 = AtomicI64::new(0);
static MAP_Z_MILLI: AtomicI64 = AtomicI64::new(0);
static MAP_YAW_DIM: AtomicI64 = AtomicI64::new(0);
static MAP_VALID: AtomicBool = AtomicBool::new(false);

fn dimension_code(dimension: &str) -> i64 {
    let lower = dimension.to_ascii_lowercase();
    if lower.contains("nether") {
        1
    } else if lower.contains("end") {
        2
    } else {
        0
    }
}

pub fn set_map_snapshot_fast(x: f64, y: f64, z: f64, yaw: f32, dimension: &str) {
    MAP_X_MILLI.store((x * 1000.0).round() as i64, Ordering::Relaxed);
    MAP_Y_MILLI.store((y * 1000.0).round() as i64, Ordering::Relaxed);
    MAP_Z_MILLI.store((z * 1000.0).round() as i64, Ordering::Relaxed);
    let yaw_tenths = (yaw * 10.0).round() as i32;
    let packed = (dimension_code(dimension) << 32) | i64::from(yaw_tenths as u32);
    MAP_YAW_DIM.store(packed, Ordering::Relaxed);
    MAP_VALID.store(true, Ordering::Release);
}

pub fn set_player_pos(x: f64, y: f64, z: f64, yaw: f32, dimension: &str) {
    let json = format!(
        "{{\"x\":{x:.2},\"y\":{y:.2},\"z\":{z:.2},\"yaw\":{yaw:.1},\"dimension\":\"{}\"}}",
        dimension.replace('"', "")
    );
    if let Ok(mut g) = PLAYER_POS_JSON.lock() {
        *g = json;
    }
    set_map_snapshot_fast(x, y, z, yaw, dimension);
}

/// Clears the published player map position when returning to the title screen
/// so the corner minimap hides and stops syncing server tiles outside a world.
pub fn clear_map_snapshot() {
    if MAP_VALID.swap(false, Ordering::AcqRel)
        && let Ok(mut g) = PLAYER_POS_JSON.lock()
    {
        g.clear();
    }
}

/// Lock-free snapshot for `nativeReadMapSnapshot(long[])`: returns `None` until
/// the game publishes a position, else the 4 packed longs described above.
pub fn map_snapshot() -> Option<[i64; 4]> {
    if !MAP_VALID.load(Ordering::Acquire) {
        return None;
    }
    Some([
        MAP_X_MILLI.load(Ordering::Relaxed),
        MAP_Y_MILLI.load(Ordering::Relaxed),
        MAP_Z_MILLI.load(Ordering::Relaxed),
        MAP_YAW_DIM.load(Ordering::Relaxed),
    ])
}

pub fn player_pos_json() -> String {
    PLAYER_POS_JSON
        .lock()
        .ok()
        .map(|g| if g.is_empty() { "{}".to_owned() } else { g.clone() })
        .unwrap_or_else(|| "{}".to_owned())
}

#[derive(Clone, Debug)]
pub struct MapWaypoint {
    pub name: String,
    pub x: f64,
    pub z: f64,
}

static MAP_WAYPOINT: Mutex<Option<MapWaypoint>> = Mutex::new(None);

pub fn set_map_waypoint(name: &str, x: f64, z: f64, clear: bool) {
    if let Ok(mut g) = MAP_WAYPOINT.lock() {
        *g = if clear || name.trim().is_empty() {
            None
        } else {
            Some(MapWaypoint {
                name: name.trim().to_owned(),
                x,
                z,
            })
        };
    }
}

pub fn map_waypoint() -> Option<MapWaypoint> {
    MAP_WAYPOINT.lock().ok().and_then(|g| g.clone())
}

// ===== Phase 4 / v1.5.0: Real Live Minimap Pixels + Visual Polish + Nameplate Toggle =====

pub const MINIMAP_TEX_SIZE: usize = 128;
pub const MINIMAP_TEX_LEN: usize = MINIMAP_TEX_SIZE * MINIMAP_TEX_SIZE;

/// Cheap AAA visual polish bitflags (`P4-503`).
pub const POLISH_HORIZON_FOG: u32 = 1;
pub const POLISH_WATER_SHIMMER: u32 = 2;
pub const POLISH_COLOR_GRADE: u32 = 4;
pub const POLISH_ALL: u32 = 7;

static MINIMAP_ACTIVE: AtomicBool = AtomicBool::new(false);
static NAMEPLATE_HUD_ENABLED: AtomicBool = AtomicBool::new(true);
static VISUAL_POLISH_FLAGS: AtomicU32 = AtomicU32::new(0);

struct MinimapSnapshot {
    argb: Vec<u32>,
    height: Vec<i16>,
    origin_x: i32,
    origin_z: i32,
    dim_code: u8,
    seq: u32,
    cave: bool,
}

static MINIMAP_SNAPSHOT: Mutex<Option<MinimapSnapshot>> = Mutex::new(None);
static MINIMAP_SEQ: AtomicU32 = AtomicU32::new(0);

pub fn set_freedom_minimap_active(active: bool) {
    MINIMAP_ACTIVE.store(active, Ordering::Release);
    if !active {
        if let Ok(mut g) = MINIMAP_SNAPSHOT.lock() {
            *g = None;
        }
    }
}

pub fn is_freedom_minimap_active() -> bool {
    MINIMAP_ACTIVE.load(Ordering::Acquire)
}

/// Monotonic revision of the player's minimap surface snapshot. It changes
/// only when newly explored terrain (or a block edit) produced a new surface
/// snapshot, so the Android world map can refresh dirty-only.
pub fn minimap_revision() -> u32 {
    MINIMAP_SEQ.load(Ordering::Acquire)
}

pub fn publish_minimap_snapshot(argb: &[u32], height: &[i16], cave: bool) {
    publish_minimap_snapshot_with_meta(argb, height, cave, 0, 0, 0);
}

pub fn publish_minimap_snapshot_with_meta(
    argb: &[u32],
    height: &[i16],
    cave: bool,
    origin_x: i32,
    origin_z: i32,
    dim_code: u8,
) {
    if argb.len() != MINIMAP_TEX_LEN || height.len() != MINIMAP_TEX_LEN {
        return;
    }
    let next_seq = (MINIMAP_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1)) & 0x3fff_ffff;
    let seq = if next_seq == 0 { 1 } else { next_seq };
    if let Ok(mut g) = MINIMAP_SNAPSHOT.lock() {
        if let Some(existing) = g.as_mut() {
            existing.argb.copy_from_slice(argb);
            existing.height.copy_from_slice(height);
            existing.origin_x = origin_x;
            existing.origin_z = origin_z;
            existing.dim_code = dim_code;
            existing.seq = seq;
            existing.cave = cave;
        } else {
            *g = Some(MinimapSnapshot {
                argb: argb.to_vec(),
                height: height.to_vec(),
                origin_x,
                origin_z,
                dim_code,
                seq,
                cave,
            });
        }
    }
}

/// Copies the latest 128x128 ARGB + heightmap buffers into caller-owned slices.
/// Returns `seq | (cave ? 0x4000_0000 : 0)`, or `0` if no terrain snapshot is ready yet.
pub fn copy_minimap_snapshot(out_argb: &mut [i32], out_height: &mut [i16]) -> i32 {
    copy_minimap_snapshot_with_meta(out_argb, out_height, None)
}

/// Same as `copy_minimap_snapshot`, plus exact `[origin_x, origin_z, dim_code, tag]` metadata
/// matching `minimap.rs::compose(view)` so persistent world-map stitching has zero smear.
pub fn copy_minimap_snapshot_with_meta(
    out_argb: &mut [i32],
    out_height: &mut [i16],
    out_meta: Option<&mut [i64; 4]>,
) -> i32 {
    if out_argb.len() < MINIMAP_TEX_LEN || out_height.len() < MINIMAP_TEX_LEN {
        return 0;
    }
    let Ok(g) = MINIMAP_SNAPSHOT.lock() else {
        return 0;
    };
    let Some(snap) = g.as_ref() else {
        return 0;
    };
    for (dst, &src) in out_argb[..MINIMAP_TEX_LEN].iter_mut().zip(snap.argb.iter()) {
        *dst = src as i32;
    }
    out_height[..MINIMAP_TEX_LEN].copy_from_slice(&snap.height);
    let mut tag = snap.seq & 0x3fff_ffff;
    if tag == 0 {
        tag = 1;
    }
    if snap.cave {
        tag |= 0x4000_0000;
    }
    if let Some(meta) = out_meta {
        meta[0] = i64::from(snap.origin_x);
        meta[1] = i64::from(snap.origin_z);
        meta[2] = i64::from(snap.dim_code);
        meta[3] = i64::from(tag);
    }
    tag as i32
}

pub fn set_nameplate_hud_enabled(enabled: bool) {
    NAMEPLATE_HUD_ENABLED.store(enabled, Ordering::Release);
}

pub fn nameplate_hud_enabled() -> bool {
    NAMEPLATE_HUD_ENABLED.load(Ordering::Acquire)
}

pub fn set_visual_polish_flags(flags: u32) {
    VISUAL_POLISH_FLAGS.store(flags & POLISH_ALL, Ordering::Release);
}

pub fn visual_polish_flags() -> u32 {
    VISUAL_POLISH_FLAGS.load(Ordering::Relaxed)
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
    pub chunk_updates: u32,
    pub upload_budget_kib: u32,
    pub max_fps: u32,
}

pub const QUALITY_PRESETS: [QualityPreset; 9] = [
    QualityPreset {
        id: PRESET_VERY_LOW,
        name: "Very Low",
        detail: "4 chunks • 65% scale • Fast leaves",
        render_distance: 4,
        simulation_distance: 5,
        resolution_scale: 65,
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
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_LOW,
        name: "Low",
        detail: "6 chunks • 75% scale • Fast leaves",
        render_distance: 6,
        simulation_distance: 5,
        resolution_scale: 75,
        vanilla_preset: "fast",
        clouds: "fast",
        cloud_range: 32,
        particles: 2,
        entity_distance: 0.75,
        entity_shadows: false,
        smooth_lighting: false,
        cutout_leaves: false,
        mipmap_levels: 1,
        biome_blend: 1,
        menu_blur: 0,
        weather_radius: 5,
        chunk_updates: 2,
        upload_budget_kib: 768,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_MEDIUM,
        name: "Medium",
        detail: "8 chunks • 85% scale • Fancy leaves",
        render_distance: 8,
        simulation_distance: 6,
        resolution_scale: 85,
        vanilla_preset: "fancy",
        clouds: "fast",
        cloud_range: 64,
        particles: 1,
        entity_distance: 0.85,
        entity_shadows: false,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 2,
        biome_blend: 1,
        menu_blur: 0,
        weather_radius: 8,
        chunk_updates: 4,
        upload_budget_kib: 1024,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_STANDARD,
        name: "Normal",
        detail: "8 chunks • 100% scale • Freedom Default",
        render_distance: 8,
        simulation_distance: 6,
        resolution_scale: 100,
        vanilla_preset: "fancy",
        clouds: "true",
        cloud_range: 64,
        particles: 1,
        entity_distance: 1.0,
        entity_shadows: true,
        smooth_lighting: true,
        cutout_leaves: true,
        mipmap_levels: 4,
        biome_blend: 2,
        menu_blur: 2,
        weather_radius: 10,
        chunk_updates: 0,
        upload_budget_kib: 0,
        max_fps: 260,
    },
    QualityPreset {
        id: PRESET_HIGH,
        name: "High",
        detail: "12 chunks • 100% scale • Stock Fancy",
        render_distance: 12,
        simulation_distance: 8,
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
        menu_blur: 4,
        weather_radius: 10,
        chunk_updates: 0,
        upload_budget_kib: 0,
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
    settings.mipmap_levels = if cfg!(target_os = "android") && preset_id == PRESET_STANDARD {
        2
    } else {
        p.mipmap_levels
    };
    settings.biome_blend = p.biome_blend;
    settings.menu_blur = if cfg!(target_os = "android")
        && (preset_id == PRESET_STANDARD || preset_id == PRESET_HIGH)
    {
        0
    } else {
        p.menu_blur
    };
    settings.weather_radius = p.weather_radius;
    settings.max_fps = p.max_fps;
    settings.horizon.resolution_scale = p.resolution_scale;
    settings.horizon.chunk_updates = p.chunk_updates;
    settings.horizon.upload_budget_kib = p.upload_budget_kib;
    if preset_id == PRESET_VANILLA {
        settings.horizon.shader_pack.clear();
        set_visual_polish_flags(0);
    }
    Some(p.resolution_scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_presets_have_no_60_fps_lock() {
        for id in [PRESET_VERY_LOW, PRESET_LOW, PRESET_MEDIUM] {
            assert!(preset_info(id).unwrap().max_fps > 60, "preset {id}");
        }
    }

    #[test]
    fn display_hz_and_render_distance_queues_clamp() {
        assert_eq!(normalize_display_hz(0), 0);
        assert_eq!(normalize_display_hz(90), 90);
        assert_eq!(normalize_display_hz(120), 120);
        queue_display_hz(0);
        assert_eq!(take_pending_display_hz(), Some(0));
        queue_display_hz(90);
        assert_eq!(take_pending_display_hz(), Some(90));
        assert_eq!(preferred_display_hz(), Some(90));

        queue_render_distance(99);
        assert_eq!(take_pending_render_distance(), Some(16));
        queue_render_distance(1);
        assert_eq!(take_pending_render_distance(), Some(2));
        queue_render_distance(8);
        assert_eq!(take_pending_render_distance(), Some(8));
    }

    #[test]
    fn version_code_never_zero_and_builtin_shader_mapping() {
        assert!(app_version_code() > 0);
        assert_eq!(builtin_shader_style_for("complementary.zip").map(|(s, _)| s), Some(1));
        assert_eq!(builtin_shader_style_for("bsl_horizon").map(|(s, _)| s), Some(2));
        assert_eq!(builtin_shader_style_for("sildurs_vibrant").map(|(s, _)| s), Some(3));
        assert_eq!(builtin_shader_style_for("off").map(|(s, _)| s), Some(0));
        assert_eq!(builtin_shader_style_for("some-pack.zip"), None);
    }

    #[test]
    fn server_activity_falls_back_to_active_username() {
        push_server_activity("Steve", "FreedomSMP", "play.example");
        assert_eq!(take_server_activity().map(|(u, _, _)| u), Some("Steve".to_owned()));
        // Empty caller name resolves to the active launcher username, never "".
        push_server_activity("", "FreedomSMP", "play.example");
        assert_eq!(take_server_activity().map(|(u, _, _)| u), Some("Steve".to_owned()));
    }

    #[test]
    fn playtime_join_dedup_and_leave_emit_in_order() {
        while take_playtime_event().is_some() {}
        push_playtime_leave();
        while take_playtime_event().is_some() {}

        push_playtime_join("Alex", false, "play.freedom.gg:25565");
        // Duplicate join for the same active session should not emit twice.
        push_playtime_join("Alex", false, "play.freedom.gg:25565");
        let join = take_playtime_event().expect("join event");
        assert_eq!(join.kind, "join");
        assert_eq!(join.mode, "mp");
        assert_eq!(join.username, "Alex");
        assert!(take_playtime_event().is_none());

        push_playtime_leave();
        let leave = take_playtime_event().expect("leave event");
        assert_eq!(leave.kind, "leave");
        assert_eq!(leave.session_id, join.session_id);
        assert!(take_playtime_event().is_none());
    }

    #[test]
    fn map_snapshot_packs_position_yaw_and_dimension() {
        set_player_pos(123.456, 64.0, -78.9, 90.0, "minecraft:the_nether");
        let snap = map_snapshot().expect("snapshot after set_player_pos");
        assert_eq!(snap[0], 123_456);
        assert_eq!(snap[1], 64_000);
        assert_eq!(snap[2], -78_900);
        let yaw_tenths = (snap[3] & 0xffff_ffff) as i32;
        assert_eq!(yaw_tenths, 900);
        assert_eq!(snap[3] >> 32, 1, "nether dimension code");
        set_player_pos(0.0, 0.0, 0.0, -45.0, "Overworld");
        let snap = map_snapshot().expect("overworld snapshot");
        assert_eq!((snap[3] & 0xffff_ffff) as i32, -450);
        assert_eq!(snap[3] >> 32, 0);
    }

    #[test]
    fn thermal_status_and_ui_stall_atomics_clamp_and_drain() {
        set_thermal_status(3);
        assert_eq!(thermal_status(), 3);
        set_thermal_status(99);
        assert_eq!(thermal_status(), 6);
        let _ = take_ui_stall_ms();
        note_ui_stall_ms(250);
        note_ui_stall_ms(120);
        assert_eq!(take_ui_stall_ms(), 250);
        assert_eq!(take_ui_stall_ms(), 0, "stall value drains on read");
    }

    #[test]
    fn phase4_flags_summary_has_all_seven_flags() {
        let summary = phase4_flags_summary();
        for key in ["UI=", "TGT=", "PKT=", "GRD=", "RTH=", "GOV=", "PIPE="] {
            assert!(summary.contains(key), "missing {key} in {summary}");
        }
        assert!(summary.contains("GOV=0"), "frame governor must default OFF: {summary}");
    }

    #[test]
    fn quick_command_allows_safe_tp_and_rejects_injection() {
        let _ = take_quick_command();
        queue_quick_command("/tp @s 120 64 -45");
        assert_eq!(take_quick_command().as_deref(), Some("tp @s 120 64 -45"));
        queue_quick_command("tp @a 0 100 0");
        assert!(take_quick_command().is_none());
        queue_quick_command("op Steve");
        assert!(take_quick_command().is_none());
    }
}

// =========================================================================
// v2.1.0 Dual-Wing Title Live Status, Quick Triggers & 10-Preset Controller
// =========================================================================

#[derive(Clone, Debug)]
pub struct TitleStatus {
    pub online: bool,
    pub ping_ms: i32,
    pub players_online: i32,
    pub max_players: i32,
    pub uptime_secs: u64,
    pub level: i32,
    pub skin_name: String,
    pub has_live_data: bool,
}

impl Default for TitleStatus {
    fn default() -> Self {
        Self {
            online: false,
            ping_ms: -1,
            players_online: 0,
            max_players: 50,
            uptime_secs: 0,
            level: 1,
            skin_name: "Freedom".to_owned(),
            has_live_data: false,
        }
    }
}

static TITLE_STATUS: Mutex<Option<TitleStatus>> = Mutex::new(None);
static ON_TITLE_SCREEN: AtomicBool = AtomicBool::new(false);
static LAST_TITLE_SCREEN_SENT: AtomicI32 = AtomicI32::new(-1);
static PENDING_OPEN_CONTROLS: AtomicBool = AtomicBool::new(false);
static PENDING_OPEN_SKINS: AtomicBool = AtomicBool::new(false);
static PENDING_CTRL_PRESET: AtomicI32 = AtomicI32::new(-1);
static PENDING_CTRL_CONFIG: Mutex<Option<String>> = Mutex::new(None);
static LIVE_CTRL_LAYOUT_JSON: Mutex<String> = Mutex::new(String::new());

pub fn update_title_status(status: TitleStatus) {
    if let Ok(mut g) = TITLE_STATUS.lock() {
        *g = Some(status);
    }
}

pub fn title_status() -> TitleStatus {
    TITLE_STATUS
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

pub fn format_uptime(secs: u64) -> String {
    let total_mins = secs / 60;
    let days = total_mins / (60 * 24);
    let hours = (total_mins / 60) % 24;
    let mins = total_mins % 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

pub fn set_on_title_screen(on_title: bool) {
    ON_TITLE_SCREEN.store(on_title, Ordering::Relaxed);
}

pub fn take_title_screen_changed() -> Option<bool> {
    let cur = i32::from(ON_TITLE_SCREEN.load(Ordering::Relaxed));
    let prev = LAST_TITLE_SCREEN_SENT.swap(cur, Ordering::AcqRel);
    (prev != cur).then_some(cur != 0)
}

pub fn queue_open_controls_manager() {
    PENDING_OPEN_CONTROLS.store(true, Ordering::Release);
}

pub fn take_open_controls_manager() -> bool {
    PENDING_OPEN_CONTROLS.swap(false, Ordering::AcqRel)
}

pub fn queue_open_skin_wardrobe() {
    PENDING_OPEN_SKINS.store(true, Ordering::Release);
}

pub fn take_open_skin_wardrobe() -> bool {
    PENDING_OPEN_SKINS.swap(false, Ordering::AcqRel)
}

pub fn queue_controller_preset(preset_id: i32) {
    if (0..=12).contains(&preset_id) {
        PENDING_CTRL_PRESET.store(preset_id, Ordering::Release);
    }
}

pub fn take_controller_preset() -> Option<i32> {
    let v = PENDING_CTRL_PRESET.swap(-1, Ordering::AcqRel);
    (0..=12).contains(&v).then_some(v)
}

pub fn queue_controller_config(json: &str) {
    if !json.is_empty() && json.len() <= 32_768 {
        if let Ok(mut g) = PENDING_CTRL_CONFIG.lock() {
            *g = Some(json.to_owned());
        }
    }
}

pub fn take_controller_config() -> Option<String> {
    PENDING_CTRL_CONFIG.lock().ok().and_then(|mut g| g.take())
}

pub fn set_live_controller_layout_json(json: String) {
    if let Ok(mut g) = LIVE_CTRL_LAYOUT_JSON.lock() {
        *g = json;
    }
}

pub fn live_controller_layout_json() -> String {
    LIVE_CTRL_LAYOUT_JSON
        .lock()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default()
}

// ===== v2.5.0: Per-Server Identity + Chunked `freedom:bridge` Plugin Channel =====

pub const BRIDGE_CHANNEL: &str = "freedom:bridge";
const BRIDGE_VER: u8 = 1;
const BRIDGE_HEADER_LEN: usize = 11;
const BRIDGE_MAX_CHUNK: usize = 24_000;
const BRIDGE_MAX_TOTAL: usize = 256 * 1024;

static SELECTED_HOTBAR_SLOT: AtomicU32 = AtomicU32::new(0);
static ACTIVE_SERVER_INFO: Mutex<Option<(String, String)>> = Mutex::new(None);
static BRIDGE_NEXT_REQ_ID: AtomicU32 = AtomicU32::new(1);
static BRIDGE_INBOX: Mutex<std::collections::VecDeque<String>> =
    Mutex::new(std::collections::VecDeque::new());
static BRIDGE_OUTBOX: Mutex<std::collections::VecDeque<Vec<u8>>> =
    Mutex::new(std::collections::VecDeque::new());
static BRIDGE_INFLIGHT: Mutex<
    Option<std::collections::HashMap<u32, (usize, usize, Vec<Option<Vec<u8>>>, std::time::Instant)>>,
> = Mutex::new(None);

pub fn set_selected_hotbar_slot(slot: u32) {
    SELECTED_HOTBAR_SLOT.store(slot.min(8), Ordering::Relaxed);
}

pub fn selected_hotbar_slot() -> u32 {
    SELECTED_HOTBAR_SLOT.load(Ordering::Relaxed).min(8)
}

pub fn set_active_server(address: &str, name: &str) {
    let addr = address.trim().to_owned();
    let nm = if name.trim().is_empty() {
        addr.clone()
    } else {
        name.trim().to_owned()
    };
    if let Ok(mut g) = ACTIVE_SERVER_INFO.lock() {
        *g = if addr.is_empty() {
            None
        } else {
            Some((addr, nm))
        };
    }
}

pub fn clear_active_server() {
    if let Ok(mut g) = ACTIVE_SERVER_INFO.lock() {
        *g = None;
    }
    if let Ok(mut g) = BRIDGE_INBOX.lock() {
        g.clear();
    }
    if let Ok(mut g) = BRIDGE_OUTBOX.lock() {
        g.clear();
    }
    if let Ok(mut g) = BRIDGE_INFLIGHT.lock() {
        *g = None;
    }
}

pub fn active_server_json() -> String {
    let Ok(g) = ACTIVE_SERVER_INFO.lock() else {
        return String::new();
    };
    let Some((addr, name)) = g.as_ref() else {
        return String::new();
    };
    serde_json::json!({ "address": addr, "name": name }).to_string()
}

pub fn encode_bridge_frames(json: &str) -> Vec<Vec<u8>> {
    let raw = json.as_bytes();
    let total = raw.len().div_ceil(BRIDGE_MAX_CHUNK).max(1).min(32);
    let req_id = BRIDGE_NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    let mut frames = Vec::with_capacity(total);
    for idx in 0..total {
        let start = idx * BRIDGE_MAX_CHUNK;
        if start > raw.len() {
            break;
        }
        let end = (start + BRIDGE_MAX_CHUNK).min(raw.len());
        let len = end - start;
        let mut frame = Vec::with_capacity(BRIDGE_HEADER_LEN + len);
        frame.push(BRIDGE_VER);
        frame.extend_from_slice(&req_id.to_be_bytes());
        frame.extend_from_slice(&(idx as u16).to_be_bytes());
        frame.extend_from_slice(&(total as u16).to_be_bytes());
        frame.extend_from_slice(&(len as u16).to_be_bytes());
        frame.extend_from_slice(&raw[start..end]);
        frames.push(frame);
    }
    frames
}

pub fn queue_bridge_send_json(json: &str) {
    if json.is_empty() || json.len() > BRIDGE_MAX_TOTAL {
        return;
    }
    let frames = encode_bridge_frames(json);
    if let Ok(mut out) = BRIDGE_OUTBOX.lock() {
        for f in frames {
            if out.len() < 128 {
                out.push_back(f);
            }
        }
    }
}

pub fn drain_bridge_outbox() -> Vec<Vec<u8>> {
    let Ok(mut out) = BRIDGE_OUTBOX.lock() else {
        return Vec::new();
    };
    out.drain(..).collect()
}

pub fn decode_bridge_frame(data: &[u8]) -> Option<String> {
    if data.len() < BRIDGE_HEADER_LEN || data[0] != BRIDGE_VER {
        return None;
    }
    let req_id = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
    let idx = u16::from_be_bytes([data[5], data[6]]) as usize;
    let total = u16::from_be_bytes([data[7], data[8]]) as usize;
    let len = u16::from_be_bytes([data[9], data[10]]) as usize;
    if total == 0
        || total > 32
        || idx >= total
        || len > BRIDGE_MAX_CHUNK
        || data.len() < BRIDGE_HEADER_LEN + len
    {
        return None;
    }
    let slice = &data[BRIDGE_HEADER_LEN..BRIDGE_HEADER_LEN + len];
    if total == 1 {
        return std::str::from_utf8(slice).ok().map(ToOwned::to_owned);
    }
    let mut g = BRIDGE_INFLIGHT.lock().ok()?;
    let map = g.get_or_insert_with(std::collections::HashMap::new);
    let now = std::time::Instant::now();
    map.retain(|_, (_, _, _, ts)| now.duration_since(*ts) < std::time::Duration::from_secs(10));
    if !map.contains_key(&req_id) && map.len() >= 32 {
        return None;
    }
    let entry = map
        .entry(req_id)
        .or_insert_with(|| (total, 0usize, vec![None; total], now));
    if entry.0 != total || entry.2[idx].is_some() || entry.1 + len > BRIDGE_MAX_TOTAL {
        map.remove(&req_id);
        return None;
    }
    entry.2[idx] = Some(slice.to_vec());
    entry.1 += len;
    if entry.2.iter().any(Option::is_none) {
        return None;
    }
    let (_, cap, parts, _) = map.remove(&req_id)?;
    let mut full = Vec::with_capacity(cap);
    for p in parts.into_iter().flatten() {
        full.extend_from_slice(&p);
    }
    String::from_utf8(full).ok()
}

pub fn push_bridge_frame(data: &[u8]) {
    if let Some(json) = decode_bridge_frame(data)
        && let Ok(mut inbox) = BRIDGE_INBOX.lock()
    {
        while inbox.len() >= 64 {
            inbox.pop_front();
        }
        inbox.push_back(json);
    }
}

pub fn take_bridge_messages_json() -> String {
    let Ok(mut inbox) = BRIDGE_INBOX.lock() else {
        return "[]".to_owned();
    };
    if inbox.is_empty() {
        return "[]".to_owned();
    }
    let items: Vec<String> = inbox.drain(..).collect();
    format!("[{}]", items.join(","))
}

#[cfg(test)]
mod bridge_codec_tests {
    use super::*;

    #[test]
    fn chunked_bridge_roundtrip_out_of_order() {
        let big = format!("{{\"t\":\"handshake\",\"pad\":\"{}\"}}", "x".repeat(55_000));
        let frames = encode_bridge_frames(&big);
        assert_eq!(frames.len(), 3);
        assert!(decode_bridge_frame(&frames[2]).is_none());
        assert!(decode_bridge_frame(&frames[0]).is_none());
        assert_eq!(decode_bridge_frame(&frames[1]).as_deref(), Some(big.as_str()));
    }
}

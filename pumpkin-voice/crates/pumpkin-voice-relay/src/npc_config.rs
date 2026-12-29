//! Hot-reloadable JSON configuration for inbuilt AI NPCs (`npc_ai.json`).
//!
//! Security rules:
//! - Prefer `api_key_env` (environment variable name) over inline `api_key`.
//! - Never log, format, or print raw API keys anywhere; use `redact_ws_url` and
//!   `api_key_status` for diagnostics.

use std::env;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pumpkin_voice_core::spatial::{PlayerPos, VoiceRange};
use serde::{Deserialize, Serialize};

pub const DEFAULT_NPC_CONFIG_PATH: &str =
    "/data/user/0/org.pumpkinpocket/files/pumpkin-server/data/npc_ai.json";
pub const DEFAULT_WS_URL: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-live-1";
pub const DEFAULT_API_KEY_ENV: &str = "GEMINI_API_KEY";
pub const DEFAULT_PUMPKIN_HOOK_ADDR: &str = "127.0.0.1:19150";
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 18;
pub const DEFAULT_ROOM: &str = "freedom_smp";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct NpcPosition {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    #[serde(default)]
    pub dim: u8,
}

impl Default for NpcPosition {
    fn default() -> Self {
        Self {
            x: 3.5,
            y: 65.0,
            z: 43.5,
            dim: 0,
        }
    }
}

impl NpcPosition {
    pub fn to_player_pos(&self) -> PlayerPos {
        PlayerPos {
            x: self.x,
            y: self.y,
            z: self.z,
            yaw_deg: 0.0,
            dim: self.dim,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct NpcEntry {
    pub id: String,
    #[serde(default)]
    pub tag: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_room")]
    pub room: String,
    #[serde(default = "default_voice")]
    pub voice: String,
    #[serde(default)]
    pub language: String,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
    #[serde(default)]
    pub position: NpcPosition,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default = "default_broadcast_range")]
    pub broadcast_range: String,
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    #[serde(default)]
    pub barge_in_threshold: Option<f32>,
    #[serde(default = "default_true")]
    pub pumpkin_hook_enabled: bool,
}

impl NpcEntry {
    pub fn effective_tag(&self) -> &str {
        if self.tag.trim().is_empty() {
            self.id.trim()
        } else {
            self.tag.trim()
        }
    }

    pub fn effective_radius(&self) -> f32 {
        if self.radius.is_finite() && self.radius > 0.5 {
            self.radius.min(64.0)
        } else {
            default_radius()
        }
    }

    pub fn effective_vad_threshold(&self) -> f32 {
        if self.vad_threshold.is_finite() {
            self.vad_threshold.clamp(0.003, 0.5)
        } else {
            default_vad_threshold()
        }
    }

    pub fn effective_barge_in_threshold(&self) -> f32 {
        let base = self.effective_vad_threshold();
        match self.barge_in_threshold {
            Some(v) if v.is_finite() => v.clamp(base, 0.6),
            _ => (base * 1.45).max(0.045).min(0.6),
        }
    }

    pub fn voice_range(&self) -> VoiceRange {
        match self.broadcast_range.trim().to_ascii_lowercase().as_str() {
            "whisper" => VoiceRange::Whisper,
            "shout" => VoiceRange::Shout,
            _ => VoiceRange::Normal,
        }
    }

    /// Composes the final system instruction, appending a concise language hint
    /// instead of passing `speechConfig.languageCode` (which can trigger WS 1007
    /// on native audio models).
    pub fn effective_system_prompt(&self) -> String {
        let base = self.system_prompt.trim();
        let lang = self.language.trim();
        if lang.is_empty() {
            base.to_string()
        } else if base.is_empty() {
            format!("Always reply concisely and naturally in {lang}.")
        } else {
            format!("{base}\nLanguage preference: respond naturally in {lang} unless the player clearly switches language.")
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NpcAiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_api_key_env")]
    pub api_key_env: String,
    /// Optional fallback when env var is unavailable. Never logged or printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default = "default_model")]
    pub gemini_model: String,
    #[serde(default = "default_ws_url")]
    pub ws_url: String,
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    #[serde(default = "default_hook_addr")]
    pub pumpkin_hook_addr: String,
    #[serde(default)]
    pub npcs: Vec<NpcEntry>,
}

impl Default for NpcAiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key_env: default_api_key_env(),
            api_key: None,
            gemini_model: default_model(),
            ws_url: default_ws_url(),
            idle_timeout_secs: default_idle_timeout(),
            pumpkin_hook_addr: default_hook_addr(),
            npcs: Vec::new(),
        }
    }
}

impl NpcAiConfig {
    /// Resolves the Gemini API key safely: environment variable first, then
    /// optional inline `api_key` fallback from `npc_ai.json`.
    pub fn resolve_api_key(&self) -> Option<String> {
        let env_name = self.api_key_env.trim();
        if !env_name.is_empty() {
            if let Ok(val) = env::var(env_name) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        self.api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    }

    pub fn api_key_source_label(&self) -> &'static str {
        let env_name = self.api_key_env.trim();
        if !env_name.is_empty() {
            if let Ok(val) = env::var(env_name) {
                if !val.trim().is_empty() {
                    return "env";
                }
            }
        }
        if self
            .api_key
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            return "config";
        }
        "missing"
    }

    pub fn normalized_model(&self) -> String {
        let m = self.gemini_model.trim();
        let raw = if m.is_empty() {
            DEFAULT_GEMINI_MODEL
        } else {
            m
        };
        if raw.starts_with("models/") {
            raw.to_string()
        } else {
            format!("models/{raw}")
        }
    }

    pub fn effective_idle_timeout_secs(&self) -> u64 {
        self.idle_timeout_secs.clamp(5, 300)
    }

    pub fn build_ws_connect_url(&self, api_key: &str) -> String {
        let base = if self.ws_url.trim().is_empty() {
            DEFAULT_WS_URL
        } else {
            self.ws_url.trim()
        };
        let sep = if base.contains('?') { '&' } else { '?' };
        format!("{base}{sep}key={api_key}")
    }

    pub fn active_npcs(&self) -> Vec<NpcEntry> {
        if !self.enabled {
            return Vec::new();
        }
        self.npcs
            .iter()
            .filter(|n| n.enabled && !n.id.trim().is_empty() && !n.name.trim().is_empty())
            .cloned()
            .collect()
    }
}

/// Strips query parameters from a WebSocket URL before logging so secrets never leak.
pub fn redact_ws_url(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _)) => format!("{base}?<redacted>"),
        None => url.to_string(),
    }
}

/// Scrubs any occurrence of `api_key` from an error message before logging.
pub fn sanitize_secret(text: &str, api_key: &str) -> String {
    if api_key.is_empty() {
        return text.to_string();
    }
    text.replace(api_key, "<redacted>")
}

/// Resolves config path from CLI args (`--npc-config PATH`), `PV_NPC_CONFIG`, or default.
pub fn resolve_config_path() -> PathBuf {
    let args: Vec<String> = env::args().collect();
    let mut i = 1usize;
    while i < args.len() {
        if args[i] == "--npc-config" {
            if let Some(p) = args.get(i + 1) {
                if !p.trim().is_empty() {
                    return PathBuf::from(p.trim());
                }
            }
        } else if let Some(rest) = args[i].strip_prefix("--npc-config=") {
            if !rest.trim().is_empty() {
                return PathBuf::from(rest.trim());
            }
        }
        i += 1;
    }
    if let Ok(p) = env::var("PV_NPC_CONFIG") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    PathBuf::from(DEFAULT_NPC_CONFIG_PATH)
}

pub fn parse_config(text: &str) -> Result<NpcAiConfig, String> {
    let cfg: NpcAiConfig =
        serde_json::from_str(text).map_err(|e| format!("invalid npc_ai.json: {e}"))?;
    Ok(cfg)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    mtime: Option<SystemTime>,
    len: u64,
    hash: u64,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Lightweight mtime + size + content-hash hot-reloader (zero work when unchanged).
pub struct ConfigWatcher {
    path: PathBuf,
    last_stamp: Option<FileStamp>,
    last_exists: Option<bool>,
    current: NpcAiConfig,
}

impl ConfigWatcher {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            last_stamp: None,
            last_exists: None,
            current: NpcAiConfig::default(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn current(&self) -> &NpcAiConfig {
        &self.current
    }

    /// Returns `Ok(Some(new_cfg))` when config changed and parsed cleanly,
    /// `Ok(None)` when unchanged or missing, and `Err(msg)` on parse error (retaining old config).
    pub fn poll_reload(&mut self) -> Result<Option<NpcAiConfig>, String> {
        let meta = match std::fs::metadata(&self.path) {
            Ok(m) => m,
            Err(_) => {
                if self.last_exists != Some(false) {
                    self.last_exists = Some(false);
                    self.last_stamp = None;
                    let had_enabled = self.current.enabled;
                    self.current = NpcAiConfig::default();
                    if had_enabled {
                        return Ok(Some(self.current.clone()));
                    }
                }
                return Ok(None);
            }
        };
        let mtime = meta.modified().ok();
        let len = meta.len();
        if let Some(prev) = &self.last_stamp {
            if self.last_exists == Some(true) && prev.mtime == mtime && prev.len == len {
                return Ok(None);
            }
        }
        let text = std::fs::read_to_string(&self.path)
            .map_err(|e| format!("failed reading {}: {e}", self.path.display()))?;
        let hash = fnv1a_64(text.as_bytes());
        let stamp = FileStamp { mtime, len, hash };
        if self.last_exists == Some(true) && self.last_stamp.as_ref().map(|s| s.hash) == Some(hash) {
            self.last_stamp = Some(stamp);
            return Ok(None);
        }
        let parsed = parse_config(&text)?;
        self.last_exists = Some(true);
        self.last_stamp = Some(stamp);
        self.current = parsed.clone();
        Ok(Some(parsed))
    }
}

fn default_true() -> bool {
    true
}
fn default_room() -> String {
    DEFAULT_ROOM.to_string()
}
fn default_voice() -> String {
    "Zephyr".to_string()
}
fn default_system_prompt() -> String {
    "You are Chisa, a friendly AI guide standing at spawn on Freedom SMP. Keep replies brief, warm, and natural.".to_string()
}
fn default_radius() -> f32 {
    7.5
}
fn default_broadcast_range() -> String {
    "normal".to_string()
}
fn default_vad_threshold() -> f32 {
    0.025
}
fn default_api_key_env() -> String {
    DEFAULT_API_KEY_ENV.to_string()
}
fn default_model() -> String {
    DEFAULT_GEMINI_MODEL.to_string()
}
fn default_ws_url() -> String {
    DEFAULT_WS_URL.to_string()
}
fn default_idle_timeout() -> u64 {
    DEFAULT_IDLE_TIMEOUT_SECS
}
fn default_hook_addr() -> String {
    DEFAULT_PUMPKIN_HOOK_ADDR.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn parses_minimal_and_full_config() {
        let json = r#"{
            "enabled": true,
            "api_key_env": "MY_TEST_GEMINI_KEY_NONE",
            "gemini_model": "gemini-live-1",
            "idle_timeout_secs": 20,
            "pumpkin_hook_addr": "127.0.0.1:19150",
            "npcs": [
                {
                    "id": "chisa",
                    "tag": "freedom_guide_npc",
                    "name": "Chisa",
                    "enabled": true,
                    "voice": "Zephyr",
                    "language": "Bangla and English",
                    "system_prompt": "Be friendly.",
                    "position": { "x": 3.5, "y": 65.0, "z": 43.5 },
                    "radius": 7.0,
                    "vad_threshold": 0.03,
                    "pumpkin_hook_enabled": true
                }
            ]
        }"#;
        let cfg = parse_config(json).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.normalized_model(), "models/gemini-live-1");
        assert_eq!(cfg.effective_idle_timeout_secs(), 20);
        assert_eq!(cfg.active_npcs().len(), 1);
        let npc = &cfg.active_npcs()[0];
        assert_eq!(npc.effective_tag(), "freedom_guide_npc");
        assert_eq!(npc.position.dim, 0);
        assert_eq!(npc.effective_radius(), 7.0);
        assert!(npc.effective_system_prompt().contains("Bangla and English"));
        assert_eq!(npc.voice_range(), VoiceRange::Normal);
        assert_eq!(cfg.api_key_source_label(), "missing");
    }

    #[test]
    fn redacts_secrets_in_urls_and_errors() {
        let url = "wss://example.test/ws?key=SUPER_SECRET_123";
        assert_eq!(redact_ws_url(url), "wss://example.test/ws?<redacted>");
        let err = sanitize_secret("connect failed for SUPER_SECRET_123", "SUPER_SECRET_123");
        assert!(!err.contains("SUPER_SECRET_123"));
        assert!(err.contains("<redacted>"));
    }

    #[test]
    fn watcher_hot_reloads_on_content_change_and_keeps_old_on_bad_json() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos();
        let path = std::env::temp_dir().join(format!("pv_npc_cfg_{}_{}.json", std::process::id(), nonce));
        let mut watcher = ConfigWatcher::new(path.clone());

        // Missing file -> None, disabled default.
        assert!(watcher.poll_reload().unwrap().is_none());
        assert!(!watcher.current().enabled);

        // First valid config triggers reload.
        std::fs::write(&path, r#"{"enabled":true,"npcs":[{"id":"chisa","name":"Chisa"}]}"#).unwrap();
        let first = watcher.poll_reload().unwrap().expect("expected reload");
        assert!(first.enabled);
        assert_eq!(first.active_npcs().len(), 1);

        // Same file -> no reload.
        assert!(watcher.poll_reload().unwrap().is_none());

        // Invalid JSON -> error returned, previous config retained.
        std::fs::write(&path, r#"{"enabled": broken"#).unwrap();
        assert!(watcher.poll_reload().is_err());
        assert!(watcher.current().enabled);

        // Updated valid config -> reload picks up new radius & disabled state.
        std::fs::write(
            &path,
            r#"{"enabled":true,"npcs":[{"id":"chisa","name":"Chisa","radius":10.5}]}"#,
        )
        .unwrap();
        let second = watcher.poll_reload().unwrap().expect("expected second reload");
        assert_eq!(second.active_npcs()[0].radius, 10.5);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn model_normalization_keeps_models_prefix() {
        let mut cfg = NpcAiConfig::default();
        cfg.gemini_model = "models/gemini-live-1".to_string();
        assert_eq!(cfg.normalized_model(), "models/gemini-live-1");
        cfg.gemini_model = "gemini-live-1".to_string();
        assert_eq!(cfg.normalized_model(), "models/gemini-live-1");
    }
}

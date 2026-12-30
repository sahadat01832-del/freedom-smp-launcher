//! Hot-reloadable unified AI config (`data/ai_agents.json`), backward compatible
//! with legacy `npc_ai.json`.
//!
//! Security rules:
//! - Prefer `api_key_env` (environment variable name) over inline keys.
//! - Never log, format, or print raw API keys anywhere.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use pumpkin_voice_core::spatial::{PlayerPos, VoiceRange};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_NPC_CONFIG_PATH: &str =
    "/data/user/0/org.pumpkinpocket/files/pumpkin-server/data/ai_agents.json";
pub const LEGACY_NPC_CONFIG_PATH: &str =
    "/data/user/0/org.pumpkinpocket/files/pumpkin-server/data/npc_ai.json";
pub const DEFAULT_WS_URL: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const DEFAULT_GEMINI_LIVE_MODEL: &str = "gemini-2.5-flash-native-audio-latest";
pub const DEFAULT_GEMINI_TEXT_MODEL: &str = "gemini-3.5-flash-lite";
pub const DEFAULT_OPENAI_TEXT_MODEL: &str = "gpt-4o-mini";
pub const DEFAULT_API_KEY_ENV: &str = "GEMINI_API_KEY";
pub const DEFAULT_PUMPKIN_HOOK_ADDR: &str = "127.0.0.1:19150";
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 150;
pub const DEFAULT_ROOM: &str = "freedom_smp";
const APP_UID: u32 = 10233;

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
pub struct ProviderConfig {
    #[serde(default = "default_priority")]
    pub priority: u32,
    /// `live_audio` or `text_only`.
    #[serde(default = "default_mode")]
    pub mode: String,
    /// `gemini`, `openai` or `openai_compatible`.
    #[serde(default = "default_vendor")]
    pub vendor: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub ws_url: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub api_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl ProviderConfig {
    pub fn effective_mode(&self) -> &str {
        match self.mode.trim().to_ascii_lowercase().as_str() {
            "live_audio" => "live_audio",
            _ => "text_only",
        }
    }

    pub fn effective_vendor(&self) -> &str {
        match self.vendor.trim().to_ascii_lowercase().as_str() {
            "openai" => "openai",
            "openai_compatible" => "openai_compatible",
            _ => "gemini",
        }
    }

    pub fn effective_model(&self) -> String {
        let m = self.model.trim();
        if !m.is_empty() {
            return m.trim_start_matches("models/").to_string();
        }
        if self.effective_vendor() == "gemini" {
            if self.effective_mode() == "live_audio" {
                DEFAULT_GEMINI_LIVE_MODEL.to_string()
            } else {
                DEFAULT_GEMINI_TEXT_MODEL.to_string()
            }
        } else {
            DEFAULT_OPENAI_TEXT_MODEL.to_string()
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{} {} [{}]",
            self.effective_vendor(),
            self.effective_model(),
            self.effective_mode()
        )
    }

    /// env var first, then `api_keys` array, then legacy single `api_key`.
    pub fn resolve_keys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let env_name = if self.api_key_env.trim().is_empty() {
            if self.effective_vendor() == "gemini" {
                DEFAULT_API_KEY_ENV
            } else {
                ""
            }
        } else {
            self.api_key_env.trim()
        };
        if !env_name.is_empty() {
            if let Ok(val) = env::var(env_name) {
                let t = val.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
            }
        }
        for k in &self.api_keys {
            let t = k.trim();
            if !t.is_empty() && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
        if let Some(k) = &self.api_key {
            let t = k.trim();
            if !t.is_empty() && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
        out
    }

    pub fn key_source_label(&self) -> &'static str {
        let env_name = self.api_key_env.trim();
        if !env_name.is_empty()
            && env::var(env_name)
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
        {
            return "env";
        }
        if !self.resolve_keys().is_empty() {
            "config"
        } else {
            "missing"
        }
    }

    pub fn normalized_ws_url(&self) -> String {
        let ws = self.ws_url.trim();
        if ws.is_empty() {
            DEFAULT_WS_URL.to_string()
        } else {
            ws.to_string()
        }
    }

    pub fn build_ws_connect_url(&self, api_key: &str) -> String {
        let base = self.normalized_ws_url();
        let sep = if base.contains('?') { '&' } else { '?' };
        format!("{base}{sep}key={api_key}")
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
    #[serde(default = "default_system_prompt", alias = "system_prompt")]
    pub persona: String,
    #[serde(default)]
    pub model_3d: String,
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
    #[serde(default = "default_true")]
    pub free_will_actions: bool,
    #[serde(default)]
    pub invulnerable: bool,
}

impl NpcEntry {
    pub fn effective_tag(&self) -> &str {
        if self.tag.trim().is_empty() {
            self.id.trim()
        } else {
            self.tag.trim()
        }
    }

    pub fn effective_model_3d(&self) -> String {
        let m = self.model_3d.trim();
        if m.is_empty() {
            self.id.trim().to_string()
        } else {
            m.trim_start_matches("glb_").to_string()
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
        let floor = (base * 2.5).max(0.08).min(0.6);
        match self.barge_in_threshold {
            Some(v) if v.is_finite() => v.max(floor).clamp(floor, 0.6),
            _ => (base * 2.5).max(0.095).min(0.6),
        }
    }

    pub fn voice_range(&self) -> VoiceRange {
        match self.broadcast_range.trim().to_ascii_lowercase().as_str() {
            "whisper" => VoiceRange::Whisper,
            "shout" => VoiceRange::Shout,
            _ => VoiceRange::Normal,
        }
    }

    pub fn effective_system_prompt(&self) -> String {
        let base = self.persona.trim();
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
    pub schema_version: u32,
    #[serde(default)]
    pub enabled: bool,
    /// Unix epoch seconds when a timed ON expires. 0 = no limit.
    #[serde(default)]
    pub auto_off_at_epoch: i64,
    #[serde(default)]
    pub web_search_enabled: bool,
    // Legacy fields kept so existing npc_ai.json keeps working.
    #[serde(default = "default_api_key_env")]
    pub api_key_env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default = "default_live_model")]
    pub gemini_model: String,
    #[serde(default = "default_ws_url")]
    pub ws_url: String,
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    #[serde(default = "default_hook_addr")]
    pub pumpkin_hook_addr: String,
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    #[serde(default, alias = "npcs")]
    pub agents: Vec<NpcEntry>,
}

impl Default for NpcAiConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            enabled: false,
            auto_off_at_epoch: 0,
            web_search_enabled: false,
            api_key_env: default_api_key_env(),
            api_key: None,
            gemini_model: default_live_model(),
            ws_url: default_ws_url(),
            idle_timeout_secs: default_idle_timeout(),
            pumpkin_hook_addr: default_hook_addr(),
            providers: Vec::new(),
            agents: Vec::new(),
        }
    }
}

impl NpcAiConfig {
    /// Ordered provider fallback chain. If `providers` is empty, builds it from
    /// legacy `gemini_model`/`api_key`/`api_key_env` fields.
    pub fn effective_providers(&self) -> Vec<ProviderConfig> {
        let mut list: Vec<ProviderConfig> = if self.providers.is_empty() {
            let mut legacy_live = ProviderConfig {
                priority: 1,
                mode: "live_audio".into(),
                vendor: "gemini".into(),
                model: if self.gemini_model.trim().is_empty() {
                    DEFAULT_GEMINI_LIVE_MODEL.to_string()
                } else {
                    self.gemini_model.clone()
                },
                base_url: String::new(),
                ws_url: self.ws_url.clone(),
                api_key_env: self.api_key_env.clone(),
                api_keys: Vec::new(),
                api_key: self.api_key.clone(),
                enabled: true,
            };
            if legacy_live.api_key_env.trim().is_empty() {
                legacy_live.api_key_env = DEFAULT_API_KEY_ENV.to_string();
            }
            vec![
                legacy_live,
                ProviderConfig {
                    priority: 2,
                    mode: "text_only".into(),
                    vendor: "gemini".into(),
                    model: DEFAULT_GEMINI_TEXT_MODEL.into(),
                    base_url: String::new(),
                    ws_url: String::new(),
                    api_key_env: self.api_key_env.clone(),
                    api_keys: Vec::new(),
                    api_key: None,
                    enabled: true,
                },
                ProviderConfig {
                    priority: 3,
                    mode: "text_only".into(),
                    vendor: "openai".into(),
                    model: DEFAULT_OPENAI_TEXT_MODEL.into(),
                    base_url: String::new(),
                    ws_url: String::new(),
                    api_key_env: String::new(),
                    api_keys: Vec::new(),
                    api_key: None,
                    enabled: true,
                },
            ]
        } else {
            let mut p = self.providers.clone();
            if p.iter().all(|x| x.api_key.is_none() && x.api_keys.is_empty())
                && self.api_key.is_some()
            {
                if let Some(first) = p.first_mut() {
                    first.api_key = self.api_key.clone();
                }
            }
            p
        };
        list.retain(|p| p.enabled);
        list.sort_by_key(|p| p.priority);
        list
    }

    pub fn live_providers(&self) -> Vec<ProviderConfig> {
        self.effective_providers()
            .into_iter()
            .filter(|p| p.effective_mode() == "live_audio")
            .collect()
    }

    pub fn text_providers(&self) -> Vec<ProviderConfig> {
        self.effective_providers()
            .into_iter()
            .filter(|p| p.effective_mode() == "text_only")
            .collect()
    }

    pub fn is_effectively_enabled(&self) -> bool {
        if !self.enabled {
            return false;
        }
        if self.auto_off_at_epoch > 0 && now_epoch() >= self.auto_off_at_epoch {
            return false;
        }
        true
    }

    /// Resolves API keys for `provider`. If a Gemini provider has no keys of its
    /// own, inherits keys from another enabled Gemini provider so Priority 2
    /// `text_only` fallback never silently dies when `api_keys: []`.
    pub fn resolve_provider_keys(&self, provider: &ProviderConfig) -> Vec<String> {
        let own = provider.resolve_keys();
        if !own.is_empty() {
            return own;
        }
        if provider.effective_vendor() == "gemini" {
            let mut shared = Vec::new();
            for other in self.effective_providers() {
                if other.effective_vendor() != "gemini" {
                    continue;
                }
                for k in other.resolve_keys() {
                    if !shared.iter().any(|x| x == &k) {
                        shared.push(k);
                    }
                }
            }
            if !shared.is_empty() {
                return shared;
            }
        }
        own
    }

    pub fn provider_key_source_label(&self, provider: &ProviderConfig) -> &'static str {
        let own = provider.key_source_label();
        if own != "missing" {
            return own;
        }
        if !self.resolve_provider_keys(provider).is_empty() {
            "shared"
        } else {
            "missing"
        }
    }

    pub fn resolve_api_key(&self) -> Option<String> {
        self.effective_providers()
            .into_iter()
            .flat_map(|p| p.resolve_keys())
            .next()
    }

    pub fn api_key_source_label(&self) -> &'static str {
        if self.resolve_api_key().is_some() {
            if !self.api_key_env.trim().is_empty()
                && env::var(self.api_key_env.trim())
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false)
            {
                return "env";
            }
            return "config";
        }
        "missing"
    }

    pub fn normalized_model(&self) -> String {
        let live = self.live_providers();
        let model = live
            .first()
            .map(ProviderConfig::effective_model)
            .unwrap_or_else(|| self.gemini_model.trim().to_string());
        if model.starts_with("models/") {
            model
        } else {
            format!("models/{model}")
        }
    }

    pub fn effective_idle_timeout_secs(&self) -> u64 {
        self.idle_timeout_secs.clamp(30, 300)
    }

    pub fn active_npcs(&self) -> Vec<NpcEntry> {
        if !self.is_effectively_enabled() {
            return Vec::new();
        }
        self.agents
            .iter()
            .filter(|n| n.enabled && !n.id.trim().is_empty() && !n.name.trim().is_empty())
            .cloned()
            .collect()
    }

    pub fn provider_summary(&self) -> String {
        let p = self.live_providers();
        let t = self.text_providers();
        let live = p.first().map(ProviderConfig::label).unwrap_or_else(|| "none".into());
        format!("live={} text_fallbacks={}", live, t.len())
    }
}

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Strips query parameters from a WebSocket URL before logging so secrets never leak.
pub fn redact_ws_url(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _)) => format!("{base}?<redacted>"),
        None => url.to_string(),
    }
}

pub fn sanitize_secret(text: &str, api_key: &str) -> String {
    if api_key.is_empty() {
        return text.to_string();
    }
    text.replace(api_key, "<redacted>")
}

/// Safe non-secret identifier for a key slot in logs and `ai_status.json`.
pub fn mask_key_slot(slot: usize, key: &str) -> String {
    let t = key.trim();
    if t.len() <= 8 {
        return format!("slot#{slot}(len={})", t.len());
    }
    format!("slot#{slot}({}...{})", &t[..4], &t[t.len() - 4..])
}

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
        serde_json::from_str(text).map_err(|e| format!("invalid ai_agents.json: {e}"))?;
    Ok(cfg)
}

/// Sidecar file in the same data directory as the config file.
pub fn sibling_path(config_path: &Path, name: &str) -> PathBuf {
    config_path
        .parent()
        .map(|p| p.join(name))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Atomic file write with `0600` permissions and app uid (`u0_a233`) when possible.
pub fn write_secret_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
        }
    }
    let tmp = path.with_extension("json.tmp");
    let mut f = fs::File::create(&tmp).map_err(|e| format!("create temp: {e}"))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("write temp: {e}"))?;
    f.sync_all().ok();
    drop(f);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        let uid = fs::metadata(path)
            .ok()
            .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
            .filter(|u| *u != 0)
            .unwrap_or(APP_UID);
        let gid = fs::metadata(path)
            .ok()
            .map(|m| std::os::unix::fs::MetadataExt::gid(&m))
            .filter(|g| *g != 0)
            .unwrap_or(APP_UID);
        let _ = std::os::unix::fs::chown(&tmp, Some(uid), Some(gid));
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename: {e}"))
}

pub fn write_status_atomic(path: &Path, value: &Value) {
    let Ok(text) = serde_json::to_string_pretty(value) else {
        return;
    };
    let _ = write_secret_atomic(path, &text);
}

/// Applies a timed auto-off directly to `ai_agents.json` (preserving all other fields).
pub fn disable_config_file(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read: {e}"))?;
    let mut val: Value = serde_json::from_str(&text).map_err(|e| format!("parse: {e}"))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("enabled".into(), Value::Bool(false));
        obj.insert("auto_off_at_epoch".into(), Value::Number(0.into()));
    }
    let out = serde_json::to_string_pretty(&val).map_err(|e| format!("encode: {e}"))?;
    write_secret_atomic(path, &out)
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

/// mtime + size + content-hash hot-reloader. Falls back to sibling `npc_ai.json`
/// when `ai_agents.json` does not exist yet.
pub struct ConfigWatcher {
    path: PathBuf,
    legacy_path: PathBuf,
    last_stamp: Option<FileStamp>,
    last_exists: Option<bool>,
    current: NpcAiConfig,
}

impl ConfigWatcher {
    pub fn new(path: PathBuf) -> Self {
        let legacy_path = if path.file_name().and_then(|n| n.to_str()) == Some("ai_agents.json") {
            sibling_path(&path, "npc_ai.json")
        } else {
            sibling_path(&path, "npc_ai.json")
        };
        Self {
            path,
            legacy_path,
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

    fn active_file(&self) -> Option<PathBuf> {
        if self.path.exists() {
            Some(self.path.clone())
        } else if self.legacy_path.exists() {
            Some(self.legacy_path.clone())
        } else {
            None
        }
    }

    pub fn poll_reload(&mut self) -> Result<Option<NpcAiConfig>, String> {
        let Some(active) = self.active_file() else {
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
        };
        let meta = match fs::metadata(&active) {
            Ok(m) => m,
            Err(_) => return Ok(None),
        };
        let mtime = meta.modified().ok();
        let len = meta.len();
        if self.last_exists == Some(true) {
            if let Some(prev) = &self.last_stamp {
                if prev.mtime == mtime && prev.len == len {
                    return Ok(None);
                }
            }
        }
        let text = fs::read_to_string(&active)
            .map_err(|e| format!("failed reading {}: {e}", active.display()))?;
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
    "You are Chisa, a warm, free-willed AI guide at spawn on Freedom SMP. Keep replies short and natural.".to_string()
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
fn default_live_model() -> String {
    DEFAULT_GEMINI_LIVE_MODEL.to_string()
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
fn default_priority() -> u32 {
    1
}
fn default_mode() -> String {
    "live_audio".to_string()
}
fn default_vendor() -> String {
    "gemini".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_npc_ai_json_still_parses() {
        let cfg = parse_config(
            r#"{
                "enabled": true,
                "gemini_model": "gemini-live-1",
                "npcs": [{
                    "id": "chisa",
                    "name": "Chisa",
                    "voice": "Zephyr",
                    "language": "Bangla and English",
                    "system_prompt": "Be helpful."
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(cfg.active_npcs().len(), 1);
        assert_eq!(cfg.active_npcs()[0].persona, "Be helpful.");
        assert!(cfg.live_providers().len() == 1);
        assert!(cfg.text_providers().len() >= 1);
    }

    #[test]
    fn gemini_text_fallback_inherits_gemini_live_keys() {
        let cfg = parse_config(
            r#"{
                "enabled": true,
                "providers": [
                    {"priority": 1, "mode": "live_audio", "vendor": "gemini", "model": "gemini-2.5-flash-native-audio-latest", "api_keys": ["k1", "k2"]},
                    {"priority": 2, "mode": "text_only", "vendor": "gemini", "model": "gemini-3.5-flash-lite", "api_keys": []},
                    {"priority": 3, "mode": "text_only", "vendor": "openai", "model": "gpt-4o-mini", "api_keys": []}
                ],
                "agents": [{"id": "chisa", "name": "Chisa"}]
            }"#,
        )
        .unwrap();
        let p2 = &cfg.text_providers()[0];
        assert_eq!(cfg.resolve_provider_keys(p2), vec!["k1", "k2"]);
        assert_eq!(cfg.provider_key_source_label(p2), "shared");
        let p3 = &cfg.text_providers()[1];
        assert!(cfg.resolve_provider_keys(p3).is_empty());
        assert_eq!(cfg.provider_key_source_label(p3), "missing");
    }

    #[test]
    fn unified_agents_json_parses_providers_and_keys() {
        let cfg = parse_config(
            r#"{
                "enabled": true,
                "auto_off_at_epoch": 0,
                "web_search_enabled": true,
                "providers": [
                    {"priority": 2, "mode": "text_only", "vendor": "openai_compatible", "model": "llama", "base_url": "https://x/v1", "api_keys": ["k2"]},
                    {"priority": 1, "mode": "live_audio", "vendor": "gemini", "model": "gemini-live-1", "api_keys": ["k1", "k1"]}
                ],
                "agents": [{"id": "chisa", "name": "Chisa", "tag": "freedom_guide_npc", "model_3d": "glb_chisa", "persona": "Free will.", "free_will_actions": true}]
            }"#,
        )
        .unwrap();
        assert!(cfg.is_effectively_enabled());
        assert_eq!(cfg.active_npcs()[0].effective_model_3d(), "chisa");
        assert_eq!(cfg.live_providers()[0].priority, 1);
        assert_eq!(cfg.text_providers()[0].vendor, "openai_compatible");
    }
}

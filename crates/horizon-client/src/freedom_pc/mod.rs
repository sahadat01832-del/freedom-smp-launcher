//! Freedom SMP Launcher — PC Edition (Windows, Linux and macOS; x64 + ARM64).
//!
//! All desktop-specific config, server-isolation session state, FSMP UDP API proxy,
//! cross-server isolated 3D/Team Voice (`PV01` + `cpal`), 30+ Skin Wardrobe sync,
//! and per-server persistent 2D/2.5D world map live under this module, cleanly gated
//! out on Android via `#[cfg(not(target_os = "android"))]`.

pub mod net_api;
pub mod updater;
pub mod session;
pub mod skins;
pub mod voice;
pub mod world_map;
pub mod store;

use crate::graphics::{GraphicsApi, PresentMode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const LAUNCHER_VERSION: &str = "3.0.24";
pub const LAUNCHER_VERSION_CODE: u32 = 77;
/// Written by the game when a shader pack fails to load/compile; shown in the launcher.
pub use crate::freedom_bridge::SHADER_ERROR_FILE;
pub const DEFAULT_SERVER_NAME: &str = "Freedom SMP";
pub const DEFAULT_SERVER_HOST: &str = "stalling-indication.tun.ply.gg";
pub const DEFAULT_SERVER_PORT: u16 = 39519;
pub const DEFAULT_VOICE_HOST: &str = "stalling-malaria.tun.ply.gg";
pub const DEFAULT_VOICE_PORT: u16 = 47740;
pub const DEFAULT_SECURITY_UDP_HOST: &str = "lotion-withstand.tun.ply.gg";
pub const DEFAULT_SECURITY_UDP_PORT: u16 = 55722;
/// Build-time handshake secret (`FREEDOM_HANDSHAKE_SECRET` GitHub Actions secret).
/// The fallback is used only for local/dev builds when no secret is injected.
const INJECTED_HANDSHAKE_SECRET: &str = match option_env!("FREEDOM_HANDSHAKE_SECRET") {
    Some(v) => v,
    None => "",
};
pub const DEFAULT_HANDSHAKE_SECRET: &str = if INJECTED_HANDSHAKE_SECRET.is_empty() {
    "fsmp-v1-handshake-key-2026-official"
} else {
    INJECTED_HANDSHAKE_SECRET
};
pub const CONFIG_JSON_URL: &str =
    "https://raw.githubusercontent.com/sahadat01832-del/freedom-smp-config/main/config.json";
pub const FREEDOM_BRIDGE_URL: &str =
    "https://github.com/sahadat01832-del/freedom-smp-config/releases/download/freedombridge-v1.0.0/FreedomBridge-v1.0.0.jar";
pub const RELEASES_PAGE_URL: &str =
    "https://sahadat01832-del.github.io/freedom-smp-config/";
pub const CONFIG_FILE_NAME: &str = "freedom-pc.json";
pub const GPU_PROFILE_FILE: &str = "gpu_profile.json";

/// Read the cached adaptive GPU profile (`gpu_profile.json` in the game folder).
pub fn read_gpu_profile(home: &Path) -> serde_json::Value {
    std::fs::read_to_string(home.join(GPU_PROFILE_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Merge fields into the cached adaptive GPU profile.
pub fn update_gpu_profile(home: &Path, patch: serde_json::Value) {
    let mut cur = read_gpu_profile(home);
    if let (Some(dst), Some(src)) = (cur.as_object_mut(), patch.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
        let _ = std::fs::write(
            home.join(GPU_PROFILE_FILE),
            serde_json::to_string_pretty(&cur).unwrap_or_default(),
        );
    }
}

/// Classify integrated GPUs so the launcher never auto-picks Ultra from RAM alone.
pub fn gpu_name_is_integrated(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n.trim().is_empty() {
        return false;
    }
    [
        "intel", "uhd graphics", "iris", "hd graphics", "radeon(tm) graphics",
        "radeon graphics", "vega", "mali", "adreno", "powervr", "llvmpipe",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// Classify Intel HD / UHD / Iris integrated GPUs that stutter or stall under
/// uncapped Immediate present mode on Windows/OpenGL.
pub fn gpu_name_is_intel_hd(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("intel")
        && (n.contains("hd graphics") || n.contains("uhd graphics") || n.contains("iris"))
}

/// True when the system should default to FIFO + capped FPS rather than uncapped Auto/Immediate.
pub fn should_default_fifo(gpu_name: &str, api: &str) -> bool {
    let api_low = api.trim().to_ascii_lowercase();
    is_low_ram_pc() || gpu_name_is_intel_hd(gpu_name) || api_low == "opengl" || api_low == "gl"
}

/// Windows AMD integrated GPUs (Radeon(TM) Graphics / Vega / APU) are stable on
/// DX12 + FIFO (capped) but can stall on Vulkan swapchains.
pub fn gpu_name_is_amd_integrated(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let amd = n.contains("amd") || n.contains("radeon") || n.contains("ati ");
    let igpu = n.contains("radeon(tm) graphics")
        || n.contains("radeon graphics")
        || n.contains("vega")
        || n.contains("apu");
    amd && igpu && !n.contains("rx ")
}

pub const OFFICIAL_MODS: [(&str, &str, &str); 6] = [
    ("fps-overlay", "FPS Overlay", "Live FPS, min, and 1% low counter"),
    ("keystrokes", "Keystrokes", "WASD, mouse buttons & CPS display"),
    ("zoom", "Zoom", "Hold key + scroll wheel zoom"),
    ("minimap", "Minimap", "Corner terrain minimap widget"),
    ("far-view", "Far View", "Distant LOD terrain past render distance"),
    ("recipes", "Recipes", "Item & crafting recipe viewer beside inventory"),
];

pub const SHADER_TIERS: [&str; 3] = ["Fast", "Balanced", "Ultra"];
pub const SHADER_STYLES: [&str; 3] = ["Reimagined", "Unbound", "Spooky"];

pub const PC_CHANGELOG: [&str; 15] = [
    "v3.0.11 — Chisa AI: fastest-key auto-pick by live latency, 2.5-min idle auto-off with instant wake, on-demand web_search tool, live chat subtitles for Bedrock/other launchers, FINALLY no 1008 key-ban bug, no double-respawn flicker, real tool give/pickup/equip with in-hand 3D items, and Unisoc/Mali-G57 + PowerVR FPS fixes (Vulkan Compat routing, 2 frames in flight, zero-FBO).",
    "v3.0.10 — Zero-fail voice auto-connect (3x UDP retry, /voice fallback, receive-only mode), Unisoc/Mali-G57 multi-draw & stall fix, Android 8.0+ / 16 KB page-size support, and fresh CI libpumpkin_voice.so.",
    "v3.0.9 — Zero-lag voice (160ms pre-buffer, 20ms pacing, 80ms jitter + PLC, echo-proof barge-in), dynamic ON_POS 3D audio, expressive rigged/static gestures, and instant API key failover.",
    "v3.0.0 — Auto-LOD 3D .glb Avatars (Low/Med/High) + automatic 2D fallback skin + /3dskin sync & 3D Models Quality selector.",
    "v2.9.2 — Android Freedom Midnight UI: new in-game Hub and launcher theme, smooth open/tab animations, bug fixes.",
    "v2.9.1 — New Freedom Midnight PC launcher UI, full Freedom rebrand of player-visible text.",
    "v2.9.0 — PC mods runtime ON, Mods/Packs Manager, real Minecraft item icons in Smart Shop.",
    "True Vanilla OFF purity, GPU-cached minimap (no per-frame quad flood), scrollable Hub tabs, Graphics & Players tabs.",
    "v2.8.1 — Unified release: fixed mannequin/NPC & remote player skins (HTTPS + WebPKI + pack & relay fallback).",
    "v2.8.0 PC Edition — Live Shaders tab inside Freedom Hub (R-Shift / F8 / F·Hub button)!",
    "Fixed 150->30 FPS stutter: capped desktop GPU queue to 2 frames & Smooth VSync (Fifo) default.",
    "Added live Walk Shake (View Bobbing) toggle & Frame Pacing switcher (Smooth/Mailbox/Max FPS).",
    "FPS pill now shows worst recent frame time (ms) so smoothness & stutter are 100% transparent.",
    "1-Click Mojang Downloader (< 90 MB, no Java/external launcher) + Java .zip shaders support.",
    "Freedom Hub, 2D/2.5D Map (N), 3D/Team Voice (V/M), 30+ synced skins & Security Hub reporting.",
];

/// Persistent desktop configuration saved to `<game_home>/freedom-pc.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PcConfig {
    pub username: String,
    pub auto_join_smp: bool,
    pub server_host: String,
    pub server_port: u16,
    pub skin_id: String,
    pub skin_model: String, // "classic" | "slim"
    pub shader_pack: String, // "" (OFF default) | real .hshader | Java .zip
    pub shader_tier: u8,     // 0=Fast, 1=Balanced (desktop default), 2=Ultra
    pub shader_style: u8,    // 0=Reimagined, 1=Unbound, 2=Spooky
    pub waving_world: bool,
    pub bloom: bool,
    pub fog_density: f32,
    pub graphics_api: String, // "auto" | "vulkan" | "dx12" | "opengl"
    pub present_mode: String, // "auto" | "fifo" | "mailbox" | "immediate"
    pub render_scale: u32,    // 75..=100
    pub max_fps: u32,         // 0 = uncapped, or 60/90/120/144/165/240
    pub render_distance: i32, // 4..=16
    pub simulation_distance: i32, // 4..=16 (always clamped <= render_distance)
    pub pipeline_cache: bool,
    pub cave_culling: bool,
    pub entity_culling: bool,
    pub shadow_cache: bool,
    pub visual_polish: bool,
    pub nameplate_hud: bool,
    pub show_floating_hub_btn: bool,
    pub perf_profile_version: u8,
    pub show_xyz_hud: bool,
    pub show_fps_pill: bool,
    pub show_corner_minimap: bool,
    pub map_3d_mode: bool,
    pub map_show_location: bool,
    pub voice_host: String,
    pub voice_port: u16,
    pub security_udp_host: String,
    pub security_udp_port: u16,
    pub mic_device: String,
    pub voice_open_mic: bool,
    pub voice_muted: bool,
    pub voice_mic_gain: f32,     // 0.0..=2.0
    pub voice_noise_gate: f32,   // 0.0..=0.2
    pub voice_noise_cancel: bool, // spectral noise suppression on/off
    /// Voice noise-reduction profile: 0=Clear/Studio (default), 1=Aggressive NR.
    pub voice_nr_mode: u8,
    pub voice_speaker_vol: f32,  // 0.0..=2.0
    pub voice_range_mode: u8,    // 0=whisper, 1=normal, 2=megaphone
    pub voice_team_mode: u8,     // 0=off, 1=team_only, 2=hybrid
    pub voice_team_name: String,
    pub enabled_mods: Vec<String>,
    pub custom_resources_path: String,
    /// 3D Models Quality: 0=Auto, 1=Low, 2=Med, 3=High, 4=Off.
    pub models_quality: u8,
    /// Selected 3D `.glb` avatar model id (`""` = 2D skin).
    pub model_3d: String,
    /// Toggleable Live Perf Profiler bottleneck overlay.
    pub show_perf_profiler: bool,
}

impl Default for PcConfig {
    fn default() -> Self {
        let low_ram = is_low_ram_pc();
        Self {
            username: String::new(),
            auto_join_smp: false,
            server_host: DEFAULT_SERVER_HOST.to_owned(),
            server_port: DEFAULT_SERVER_PORT,
            skin_id: "freedom_knight.png".to_owned(),
            skin_model: "classic".to_owned(),
            shader_pack: String::new(),
            // Safe defaults: Auto present mode (no forced Fifo 30/15 FPS cliff on OpenGL),
            // 100% native scale (no forced offscreen post FBO penalty), culling/shadow cache
            // opt-in, and opt-in mods/shaders. The launcher offers easy RAM presets.
            shader_tier: 0,
            shader_style: 0,
            waving_world: false,
            bloom: false,
            fog_density: 1.0,
            graphics_api: "auto".to_owned(),
            present_mode: if low_ram {
                "fifo".to_owned()
            } else {
                "auto".to_owned()
            },
            render_scale: 100,
            max_fps: if low_ram { 60 } else { 0 },
            render_distance: if low_ram { 6 } else { 8 },
            simulation_distance: if low_ram { 6 } else { 8 },
            pipeline_cache: true,
            cave_culling: true,
            entity_culling: true,
            shadow_cache: true,
            visual_polish: false,
            nameplate_hud: true,
            show_floating_hub_btn: true,
            perf_profile_version: 6,
            show_xyz_hud: true,
            show_fps_pill: true,
            show_corner_minimap: !low_ram,
            map_3d_mode: false,
            map_show_location: true,
            voice_host: DEFAULT_VOICE_HOST.to_owned(),
            voice_port: DEFAULT_VOICE_PORT,
            security_udp_host: DEFAULT_SECURITY_UDP_HOST.to_owned(),
            security_udp_port: DEFAULT_SECURITY_UDP_PORT,
            mic_device: String::new(),
            voice_open_mic: true,
            voice_muted: false,
            voice_mic_gain: 1.0,
            voice_noise_gate: 0.02,
            voice_noise_cancel: true,
            voice_nr_mode: 0,
            voice_speaker_vol: 1.0,
            voice_range_mode: 1,
            voice_team_mode: 0,
            voice_team_name: String::new(),
            enabled_mods: Vec::new(),
            custom_resources_path: String::new(),
            models_quality: 0,
            model_3d: String::new(),
            show_perf_profiler: false,
        }
    }
}

impl PcConfig {
    pub fn load(home: &Path) -> Self {
        let path = home.join(CONFIG_FILE_NAME);
        let mut cfg = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<PcConfig>(&t).ok())
            .unwrap_or_default();
        // Adaptive GPU profile: a backend demoted by the freeze watchdog or a
        // probed backend choice takes effect while the user keeps Auto.
        let profile = read_gpu_profile(home);
        let low_ram = is_low_ram_pc();
        let gpu_hint = profile["gpu"].as_str().unwrap_or("");
        let integrated = gpu_name_is_integrated(gpu_hint);
        if profile["startup_safe_mode"].as_bool() == Some(true) {
            cfg.graphics_api = "opengl".to_owned();
            cfg.present_mode = "fifo".to_owned();
            if cfg.max_fps == 0 || cfg.max_fps > 60 {
                cfg.max_fps = 60;
            }
        } else if cfg.graphics_api == "auto"
            && let Some(be) = profile["prefer_backend"].as_str()
            && !be.trim().is_empty()
        {
            cfg.graphics_api = be.to_owned();
        }
        let safe_fifo = should_default_fifo(gpu_hint, &cfg.graphics_api);
        if cfg.present_mode == "auto" && profile["present_mode"].as_str() == Some("fifo") {
            cfg.present_mode = "fifo".to_owned();
            if cfg.max_fps == 0 {
                cfg.max_fps = if low_ram { 60 } else { 120 };
            }
        }
        // One-time migration to v6 safe sharp PC defaults:
        // - Never let legacy perf_profile_version < 4 overwrite FIFO to Auto/Immediate
        //   or disable entity_culling / shadow_cache (fixed 4GB / Intel HD 4000 stalls).
        // - Upgrade stale preset-forced render_scale < 100 back to sharp 100% native
        //   (users can still manually choose lower render_scale afterwards).
        // - Default <=6GB RAM, Intel HD, or OpenGL PCs to FIFO + 60 FPS (120 on >6GB iGPUs).
        if cfg.perf_profile_version < 6 {
            if cfg.render_scale < 100 {
                cfg.render_scale = 100;
            }
            if cfg.perf_profile_version < 3 {
                cfg.show_floating_hub_btn = true;
                if cfg.shader_pack == "freedom_native.hshader" {
                    cfg.shader_pack = String::new(); // Legacy fake shader removed; OFF by default
                }
                if cfg.shader_pack.is_empty()
                    && cfg.shader_tier == 1
                    && cfg.waving_world
                    && cfg.bloom
                {
                    cfg.shader_tier = 0;
                    cfg.waving_world = false;
                    cfg.bloom = false;
                }
            }
            cfg.entity_culling = true;
            cfg.shadow_cache = true;
            if safe_fifo {
                if cfg.present_mode == "auto" || cfg.present_mode == "immediate" {
                    cfg.present_mode = "fifo".to_owned();
                }
                if cfg.max_fps == 0 || (low_ram && cfg.max_fps > 60) {
                    cfg.max_fps = if low_ram { 60 } else { 120 };
                }
            } else if integrated && (cfg.present_mode == "auto" || cfg.present_mode == "immediate") {
                cfg.present_mode = "fifo".to_owned();
                if cfg.max_fps == 0 {
                    cfg.max_fps = 120;
                }
            }
            cfg.perf_profile_version = 6;
        }
        // Even on v5+, never leave Auto resolving to uncapped Immediate on low-RAM / Intel HD / OpenGL PCs.
        if (safe_fifo || integrated) && cfg.present_mode == "auto" {
            cfg.present_mode = "fifo".to_owned();
            if cfg.max_fps == 0 {
                cfg.max_fps = if low_ram { 60 } else { 120 };
            }
        }
        cfg.sanitize();
        cfg
    }

    pub fn save(&self, home: &Path) {
        let _ = std::fs::create_dir_all(home);
        let path = home.join(CONFIG_FILE_NAME);
        let tmp = home.join(format!("{CONFIG_FILE_NAME}.tmp"));
        if let Ok(json) = serde_json::to_string_pretty(self) {
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.shader_tier = self.shader_tier.min(2);
        self.shader_style = self.shader_style.min(2);
        self.render_scale = self.render_scale.clamp(75, 100);
        self.render_distance = self.render_distance.clamp(4, 16);
        if self.simulation_distance <= 0 {
            self.simulation_distance = self.render_distance;
        }
        self.simulation_distance = self.simulation_distance.clamp(4, 16).min(self.render_distance);
        self.max_fps = match self.max_fps {
            0 | 30 | 60 | 90 | 120 | 144 | 165 | 240 => self.max_fps,
            other => other.clamp(30, 260),
        };
        self.fog_density = self.fog_density.clamp(0.4, 2.0);
        self.voice_mic_gain = self.voice_mic_gain.clamp(0.0, 2.0);
        self.voice_noise_gate = self.voice_noise_gate.clamp(0.0, 0.25);
        self.voice_speaker_vol = self.voice_speaker_vol.clamp(0.0, 2.0);
        self.voice_range_mode = self.voice_range_mode.min(2);
        self.voice_nr_mode = self.voice_nr_mode.min(1);
        self.models_quality = self.models_quality.min(4);
        self.voice_team_mode = self.voice_team_mode.min(2);
        if self.skin_model != "slim" {
            self.skin_model = "classic".to_owned();
        }
        if self.server_host.trim().is_empty() {
            self.server_host = DEFAULT_SERVER_HOST.to_owned();
        }
        if self.server_port == 0 {
            self.server_port = DEFAULT_SERVER_PORT;
        }
        if self.voice_host.trim().is_empty() {
            self.voice_host = DEFAULT_VOICE_HOST.to_owned();
        }
        if self.voice_port == 0 {
            self.voice_port = DEFAULT_VOICE_PORT;
        }
        if self.security_udp_host.trim().is_empty() {
            self.security_udp_host = DEFAULT_SECURITY_UDP_HOST.to_owned();
        }
        if self.security_udp_port == 0 {
            self.security_udp_port = DEFAULT_SECURITY_UDP_PORT;
        }
    }

    pub fn server_address(&self) -> String {
        if self.server_port == 25565 {
            self.server_host.clone()
        } else {
            format!("{}:{}", self.server_host, self.server_port)
        }
    }

    pub fn graphics_api_enum(&self) -> GraphicsApi {
        GraphicsApi::from_name(&self.graphics_api).unwrap_or(GraphicsApi::Auto)
    }

    pub fn present_mode_enum(&self) -> PresentMode {
        match self.present_mode.trim().to_ascii_lowercase().as_str() {
            "fifo" => PresentMode::Fifo,
            "mailbox" => PresentMode::Mailbox,
            "immediate" => PresentMode::Immediate,
            _ => PresentMode::Auto,
        }
    }

    pub fn apply_to_settings(&self, settings: &mut crate::settings::Settings) {
        settings.horizon.api = self.graphics_api_enum();
        settings.horizon.present_mode = self.present_mode_enum();
        settings.vsync = self.present_mode_enum() == PresentMode::Fifo;
        settings.horizon.cave_culling = self.cave_culling;
        settings.horizon.entity_culling = self.entity_culling;
        settings.horizon.shadow_cache = self.shadow_cache;
        settings.horizon.resolution_scale = self.render_scale;
        settings.max_fps = if self.max_fps == 0 { 260 } else { self.max_fps.clamp(30, 260) };
        settings.render_distance = self.render_distance.clamp(4, 16);
        settings.simulation_distance = self.simulation_distance.clamp(4, 16).min(settings.render_distance);
        settings.horizon.shader_pack = self.shader_pack.trim().to_owned();
        // True Vanilla OFF: no hidden visual polish when shaders are off.
        let polish = if settings.horizon.shader_pack.is_empty() || !self.visual_polish {
            0
        } else {
            7
        };
        crate::freedom_bridge::set_visual_polish_flags(polish);
        crate::freedom_bridge::set_nameplate_hud_enabled(self.nameplate_hud);
        settings.mods.enabled = self.enabled_mods.iter().cloned().collect();
        settings.mods.disabled = OFFICIAL_MODS
            .iter()
            .filter(|(id, _, _)| !self.enabled_mods.iter().any(|e| e == id))
            .map(|(id, _, _)| (*id).to_owned())
            .collect();
    }

    /// Legacy hook kept for callers: real Horizon packs save their own option values
    /// through `shader_pack_list`; there is no fake `freedom_native` values file any more.
    pub fn write_native_shader_options(&self, _shaderpacks_dir: &Path) {}

    /// Seeds runtime freedom_bridge atomics before renderer and game initialization.
    pub fn seed_freedom_bridge(&self) {
        if !self.username.trim().is_empty() {
            crate::freedom_bridge::set_current_username(&self.username);
        }
        crate::freedom_bridge::set_show_coordinates(self.show_xyz_hud);
        crate::freedom_bridge::queue_fps_overlay(self.show_fps_pill);
        crate::freedom_bridge::set_nameplate_hud_enabled(self.nameplate_hud);
        let polish = if self.shader_pack.trim().is_empty() || !self.visual_polish {
            0
        } else {
            7
        };
        crate::freedom_bridge::set_visual_polish_flags(polish);
        crate::freedom_bridge::queue_render_scale(self.render_scale as i32);
        crate::freedom_bridge::queue_render_distance(self.render_distance);
        if !self.shader_pack.trim().is_empty() {
            crate::freedom_bridge::queue_shader_pack(self.shader_pack.clone());
        } else {
            crate::freedom_bridge::queue_shader_pack("off".to_owned());
        }
    }
}

/// Directory containing the executable, used to find bundled `assets/` and `shaderpacks/`.
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Locate bundled read-only data directories shipped in the release archive or source checkout.
pub fn find_bundled_file(rel: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir() {
        candidates.push(dir.join(rel));
        candidates.push(dir.join("assets").join(rel));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(rel));
        candidates.push(cwd.join(".local/android/gradle-assets").join(rel));
    }
    candidates.into_iter().find(|p| p.exists())
}

/// Ensure the bundled Horizon `.hshader` packs, `catalog.json`, and `engine-data.zip` exist in `<game_home>`
/// and apply desktop defaults on first install without touching any existing Android config.
pub fn install_bundled_assets(home: &Path, cfg: &PcConfig) -> bool {
    let sp_dir = home.join("shaderpacks");
    let _ = std::fs::create_dir_all(&sp_dir);
    let target = sp_dir.join("golden_hour.hshader");
    let mut installed = target.is_file();
    if let Some(bundled) = find_bundled_file("shaderpacks/golden_hour.hshader")
        && let Some(dir) = bundled.parent()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("hshader")
                && let Some(name) = path.file_name()
            {
                let dst = sp_dir.join(name);
                if !dst.is_file() {
                    let _ = std::fs::copy(&path, &dst);
                }
            }
        }
    }
    installed = installed || target.is_file();
    if let Some(cat_src) = find_bundled_file("shaderpacks/catalog.json") {
        let cat_dst = sp_dir.join("catalog.json");
        if !cat_dst.is_file() {
            let _ = std::fs::copy(&cat_src, &cat_dst);
        }
    }
    // Copy bundled pure-table engine-data.zip so 1-click Mojang install works offline-from-tables.
    if let Some(ed_src) = find_bundled_file("engine-data.zip") {
        let ed_dst = home.join("engine-data.zip");
        let src_len = std::fs::metadata(&ed_src).map(|m| m.len()).unwrap_or(0);
        let dst_len = std::fs::metadata(&ed_dst).map(|m| m.len()).unwrap_or(0);
        if src_len > 0 && dst_len != src_len {
            let _ = std::fs::copy(&ed_src, &ed_dst);
        }
    }
    let _ = cfg;
    installed
}

/// Returns true if the bundled `engine-data.zip` table archive is ready for 1-click Mojang install.
pub fn has_engine_data(home: &Path) -> bool {
    home.join("engine-data.zip").is_file() || find_bundled_file("engine-data.zip").is_some()
}

/// Checks whether a directory holds valid prepared Horizon 26.3 resources and reports the first missing piece.
pub fn verify_resources_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("Folder does not exist: {}", dir.display()));
    }
    const REQUIRED_FILES: [&str; 5] = [
        "horizon-resources.json",
        "block-tags.json",
        "facts.json",
        "items.json",
        "registries.json",
    ];
    for rel in REQUIRED_FILES {
        if !dir.join(rel).is_file() {
            return Err(format!("Missing {rel} in {}", dir.display()));
        }
    }
    if !dir.join("assets/minecraft/textures").is_dir() {
        return Err(format!("Missing assets/minecraft/textures in {}", dir.display()));
    }
    Ok(())
}

/// Checks whether a directory holds valid prepared Horizon 26.3 resources.
pub fn is_valid_resources_dir(dir: &Path) -> bool {
    verify_resources_dir(dir).is_ok()
}

/// Persistent shared PC data root so newly unzipped launcher updates reuse the
/// already-downloaded and unpacked Minecraft 26.3 resources without re-downloading.
pub fn shared_pc_data_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .filter(|v| !v.is_empty())
            .map(|base| PathBuf::from(base).join("FreedomSMP"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library/Application Support/FreedomSMP"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })
            .map(|base| base.join("freedom-smp"))
    }
}

/// Discovers prepared Minecraft 26.3 resources automatically on Windows and Linux without crashing if absent.
pub fn resolve_resources_dir(preferred: &Path, custom: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    let push_root = |out: &mut Vec<PathBuf>, root: PathBuf| {
        out.push(root.join("freedom/resources/26.3"));
        out.push(root.join("freedom/resources"));
        out.push(root.join("horizon/resources/26.3"));
        out.push(root.join("horizon/resources"));
        out.push(root.join("freedom-launcher/resources/26.3"));
        out.push(root.join("freedom-launcher/resources"));
        out.push(root.join("horizon-launcher/resources/26.3"));
        out.push(root.join("horizon-launcher/resources"));
        if let Ok(entries) = std::fs::read_dir(root.join("horizon-launcher/versions")) {
            for e in entries.flatten() {
                out.push(e.path().join("resources/26.3"));
                out.push(e.path().join("resources"));
                out.push(e.path().join(".local/horizon-client/26.3"));
            }
        }
    };
    let trimmed = custom.trim().trim_matches('"');
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.file_name().and_then(|n| n.to_str()) == Some("horizon-resources.json") {
            if let Some(parent) = p.parent() {
                candidates.push(parent.to_path_buf());
            }
        } else {
            candidates.push(p.clone());
            candidates.push(p.join("26.3"));
            candidates.push(p.join("resources/26.3"));
            candidates.push(p.join("resources"));
        }
    }
    candidates.push(preferred.to_path_buf());
    if let Some(dir) = exe_dir() {
        candidates.push(dir.join("resources/26.3"));
        candidates.push(dir.join("resources"));
        candidates.push(dir.join("26.3"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("resources/26.3"));
        candidates.push(cwd.join("resources"));
        candidates.push(cwd.join(".local/horizon-client/26.3"));
    }
    // Persistent shared Freedom SMP PC data root (survives launcher updates)
    if let Some(shared) = shared_pc_data_root() {
        candidates.push(shared.join("resources/26.3"));
        candidates.push(shared.join("resources"));
        candidates.push(shared.join(".local/freedom-client/26.3"));
        candidates.push(shared.join(".local/horizon-client/26.3"));
    }
    // New Freedom-branded working/resource paths first, legacy paths kept for upgrades.
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(".local/freedom-client/26.3"));
        candidates.push(cwd.join("resources/freedom/26.3"));
    }
    if let Some(dir) = exe_dir() {
        candidates.push(dir.join("resources/freedom/26.3"));
    }
    // Linux XDG paths
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    {
        push_root(&mut candidates, data_home);
    }
    // Windows %APPDATA%, %LOCALAPPDATA%, and %USERPROFILE%
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
            push_root(&mut candidates, base);
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        candidates.push(profile.join(".local/share/horizon/resources/26.3"));
        candidates.push(profile.join(".horizon/resources/26.3"));
        candidates.push(profile.join("Downloads/resources/26.3"));
        candidates.push(profile.join("Desktop/resources/26.3"));
    }
    candidates.into_iter().find(|p| is_valid_resources_dir(p))
}

/// Copy text to system clipboard using `arboard` (no-op on iOS).
pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(not(target_os = "ios"))]
    {
        let Ok(mut cb) = arboard::Clipboard::new() else {
            return false;
        };
        cb.set_text(text.to_owned()).is_ok()
    }
    #[cfg(target_os = "ios")]
    {
        let _ = text;
        false
    }
}

/// Paste plain text from system clipboard using `arboard` (`None` on iOS).
pub fn paste_from_clipboard() -> Option<String> {
    #[cfg(not(target_os = "ios"))]
    {
        let mut cb = arboard::Clipboard::new().ok()?;
        cb.get_text().ok()
    }
    #[cfg(target_os = "ios")]
    {
        None
    }
}

/// Open a local directory in the OS file manager (no-op on iOS; use Files app via UIFileSharingEnabled).
pub fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(not(target_os = "ios"))]
    {
        let program = if cfg!(target_os = "windows") {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let _ = std::process::Command::new(program).arg(dir).spawn();
    }
}

/// Open a URL in the default browser.
pub fn open_uri(uri: &str) {
    #[cfg(windows)]
    {
        let _ = open::that_detached(uri);
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let _ = std::process::Command::new(program).arg(uri).spawn();
    }
}

/// Lightweight zero-dependency OS file picker (`zenity`/`kdialog` on Linux, `powershell` on Windows).
/// Returns `None` if cancelled or unavailable; drag-and-drop works universally too.
pub fn pick_file(title: &str, ext_filter: &str) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let pattern = format!("*.{ext_filter}");
        if let Ok(out) = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--title",
                title,
                "--file-filter",
                &format!("{ext_filter} files | {pattern}"),
            ])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        if let Ok(out) = std::process::Command::new("kdialog")
            .args(["--getopenfilename", ".", &format!("{pattern}|*.{ext_filter}")])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{}'; \
             $d.Filter = '{} files (*.{})|*.{}|All files (*.*)|*.*'; \
             if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}",
            title.replace('\'', ""),
            ext_filter,
            ext_filter,
            ext_filter
        );
        if let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (title, ext_filter);
        None
    }
}

/// OS file picker accepting both Java shader packs (`.zip`) and native `.hshader` packs.
pub fn pick_shader_file(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--title",
                title,
                "--file-filter",
                "Shader packs | *.zip *.hshader",
                "--file-filter",
                "Java shader packs (*.zip) | *.zip",
                "--file-filter",
                "Native shaders (*.hshader) | *.hshader",
            ])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        if let Ok(out) = std::process::Command::new("kdialog")
            .args([
                "--getopenfilename",
                ".",
                "*.zip *.hshader|Shader packs (*.zip, *.hshader)",
            ])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{}'; \
             $d.Filter = 'Shader packs (*.zip;*.hshader)|*.zip;*.hshader|Java shader packs (*.zip)|*.zip|Native shaders (*.hshader)|*.hshader|All files (*.*)|*.*'; \
             if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}",
            title.replace('\'', "")
        );
        if let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = title;
        None
    }
}

/// Validates and copies a native `.hshader` or Java (Iris/OptiFine) `.zip` shader pack into
/// `<home>/shaderpacks/`. Returns `Ok((filename, is_java_zip))`.
pub fn import_shader_pack(home: &Path, src: &Path) -> Result<(String, bool), String> {
    if !src.is_file() {
        return Err("Selected shader pack file does not exist".to_owned());
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_java_zip = match ext.as_str() {
        "hshader" => false,
        "zip" => true,
        _ => return Err("Supported shader formats: .hshader or Java .zip".to_owned()),
    };
    let Some(fname_os) = src.file_name() else {
        return Err("Invalid shader pack filename".to_owned());
    };
    let fname = fname_os.to_string_lossy().to_string();
    if fname.is_empty() || fname.contains('/') || fname.contains('\\') || fname == ".." {
        return Err("Unsafe shader pack filename".to_owned());
    }
    let len = std::fs::metadata(src)
        .map_err(|e| format!("Could not read shader file: {e}"))?
        .len();
    if is_java_zip {
        if len > 256 * 1024 * 1024 {
            return Err("Shader ZIP is too large (max 256 MB)".to_owned());
        }
        let file = std::fs::File::open(src)
            .map_err(|e| format!("Could not open shader ZIP: {e}"))?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|e| format!("Invalid ZIP archive: {e}"))?;
        if archive.len() > 32768 {
            return Err("Shader ZIP contains too many entries".to_owned());
        }
        let mut has_shaders_dir = false;
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| format!("Corrupt ZIP entry: {e}"))?;
            if entry.is_symlink() || entry.enclosed_name().is_none() {
                return Err("Shader ZIP contains an unsafe path or symlink".to_owned());
            }
            if let Ok(name) = entry.name() {
                let norm = name.replace('\\', "/").to_ascii_lowercase();
                if norm.starts_with("shaders/") || norm.contains("/shaders/") {
                    has_shaders_dir = true;
                }
            }
        }
        if !has_shaders_dir {
            return Err("Not a Java shader pack (missing shaders/ folder inside ZIP)".to_owned());
        }
    } else {
        if len > 64 * 1024 * 1024 {
            return Err("Native shader pack is too large (max 64 MB)".to_owned());
        }
        horizon_shader_api::Pack::read(src)
            .map_err(|e| format!("Invalid .hshader pack: {e}"))?;
    }
    let dir = home.join("shaderpacks");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create shaderpacks folder: {e}"))?;
    let dst = dir.join(&fname);
    let same_file = match (std::fs::canonicalize(src), std::fs::canonicalize(&dst)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same_file {
        std::fs::copy(src, &dst)
            .map_err(|e| format!("Shader import failed: {e}"))?;
    }
    Ok((fname, is_java_zip))
}

/// Lightweight OS folder picker (`zenity`/`kdialog` on Linux, `FolderBrowserDialog` on Windows).
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("zenity")
            .args(["--file-selection", "--directory", "--title", title])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        if let Ok(out) = std::process::Command::new("kdialog")
            .args(["--getexistingdirectory", "."])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = '{}'; \
             if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.SelectedPath }}",
            title.replace('\'', "")
        );
        if let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .output()
            && out.status.success()
        {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = title;
        None
    }
}

/// Computes process RSS memory in MiB on Windows & Linux for startup/crash diagnostics.
pub fn current_ram_mb() -> u64 {
    horizon_threads::process_memory::resident_bytes()
        .map(|b| b / (1024 * 1024))
        .unwrap_or(0)
}

/// Total installed physical RAM in MiB (`0` if unavailable), cached once via `OnceLock`.
pub fn system_total_ram_mb() -> u64 {
    static TOTAL_RAM_MB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *TOTAL_RAM_MB.get_or_init(|| {
        #[cfg(windows)]
        {
            if let Some([_, _, total]) = horizon_threads::process_memory::usage() {
                return total / (1024 * 1024);
            }
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
                for line in text.lines() {
                    if let Some(rest) = line.strip_prefix("MemTotal:")
                        && let Some(kb) = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok())
                    {
                        return kb / 1024;
                    }
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Ok(out) = std::process::Command::new("sysctl")
                .args(["-n", "hw.memsize"])
                .output()
                && out.status.success()
                && let Ok(text) = String::from_utf8(out.stdout)
                && let Ok(bytes) = text.trim().parse::<u64>()
            {
                return bytes / (1024 * 1024);
            }
        }
        0
    })
}

/// CPU model name cached once via `OnceLock` (zero runtime overhead).
pub fn detect_cpu_model() -> &'static str {
    static CPU_MODEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CPU_MODEL
        .get_or_init(|| {
            #[cfg(target_os = "linux")]
            {
                if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
                    for line in text.lines() {
                        if let Some(rest) = line.strip_prefix("model name")
                            && let Some((_, val)) = rest.split_once(':')
                        {
                            let v = val.trim();
                            if !v.is_empty() {
                                return v.chars().take(96).collect();
                            }
                        }
                    }
                }
            }
            #[cfg(windows)]
            {
                if let Ok(v) = std::env::var("PROCESSOR_IDENTIFIER") {
                    let t = v.trim();
                    if !t.is_empty() {
                        return t.chars().take(96).collect();
                    }
                }
            }
            #[cfg(target_os = "macos")]
            {
                if let Ok(out) = std::process::Command::new("sysctl")
                    .args(["-n", "machdep.cpu.brand_string"])
                    .output()
                    && out.status.success()
                {
                    let t = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if !t.is_empty() {
                        return t.chars().take(96).collect();
                    }
                }
            }
            "Unknown CPU".to_owned()
        })
        .as_str()
}

/// Logical CPU core count cached once via `OnceLock`.
pub fn detect_cpu_cores() -> u32 {
    static CPU_CORES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *CPU_CORES.get_or_init(|| {
        std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1)
    })
}

/// Builds a compact hardware/config specs JSON object for checkin, perf-live, crashes, and feedback.
#[allow(clippy::too_many_arguments)]
pub fn build_device_specs_json(
    gpu_name: &str,
    backend: &str,
    driver: &str,
    resolution: &str,
    render_distance: i32,
    render_scale: u32,
    present_mode: &str,
    shader: &str,
) -> serde_json::Value {
    serde_json::json!({
        "os": detect_os_version(),
        "device": detect_device_model(gpu_name),
        "cpu": detect_cpu_model(),
        "cores": detect_cpu_cores(),
        "gpu": gpu_name.trim(),
        "driver": driver.trim(),
        "backend": backend.trim(),
        "ram_total_mb": system_total_ram_mb(),
        "rss_mb": current_ram_mb(),
        "resolution": resolution,
        "render_distance": render_distance,
        "render_scale": render_scale,
        "present_mode": present_mode,
        "shader": shader,
        "app_version": LAUNCHER_VERSION,
    })
}

/// True when running on a low-memory PC (<= 6 GB total RAM, e.g., 4-6 GB Windows laptops).
pub fn is_low_ram_pc() -> bool {
    let total = system_total_ram_mb();
    total > 0 && total <= 6144
}

/// Human-readable OS label for Freedom Security Hub device/crash reports.
pub fn detect_os_version() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Concise PC device summary for Freedom Security Hub telemetry & crash reports.
pub fn detect_device_model(gpu_name: &str) -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "ARM64",
        "x86_64" => "x64",
        "x86" => "x86",
        other => other,
    };
    let os_name = if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        "Desktop"
    };
    let os = format!("{os_name} {arch} PC");
    let ram_gb = (system_total_ram_mb() as f32 / 1024.0).round() as u64;
    let gpu = gpu_name.trim();
    if !gpu.is_empty() && gpu != "none" {
        if ram_gb > 0 {
            format!("{os} ({ram_gb}GB RAM, {gpu})")
        } else {
            format!("{os} ({gpu})")
        }
    } else if ram_gb > 0 {
        format!("{os} ({ram_gb}GB RAM)")
    } else {
        os.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_config_clamps_bounds() {
        let mut cfg = PcConfig::default();
        assert_eq!(cfg.shader_pack, "");
        let expected_pm = if is_low_ram_pc() { "fifo" } else { "auto" };
        assert_eq!(cfg.present_mode, expected_pm);
        assert_eq!(cfg.render_scale, 100);
        assert!(cfg.entity_culling);
        assert!(cfg.shadow_cache);
        assert!(cfg.enabled_mods.is_empty());
        assert_eq!(cfg.perf_profile_version, 6);
        assert_eq!(cfg.shader_style, 0);
        assert!(cfg.pipeline_cache);
        cfg.render_scale = 20;
        cfg.shader_tier = 9;
        cfg.voice_nr_mode = 9;
        cfg.render_distance = 6;
        cfg.simulation_distance = 12;
        cfg.sanitize();
        assert_eq!(cfg.render_scale, 75);
        assert_eq!(cfg.shader_tier, 2);
        assert_eq!(cfg.voice_nr_mode, 1);
        assert!(cfg.simulation_distance <= cfg.render_distance);
    }
}

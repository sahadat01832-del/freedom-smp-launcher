//! Freedom SMP Launcher — Native Rust Pre-Game Desktop UI (`Windows x64` + `Linux x64`).
//!
//! Renders a flat-dark Obsidian desktop launcher using `horizon_client::ui_theme::Ui`
//! (bundled fonts + GPU-accelerated `wgpu`), so it launches crisply even before Minecraft
//! 26.3 resources are configured. Clicking `PLAY FREEDOM SMP` persists all settings and
//! hands off straight into the native `horizon-client` engine.

use super::*;
use horizon_client::freedom_pc::{
    self, FREEDOM_BRIDGE_URL, LAUNCHER_VERSION, OFFICIAL_MODS, PC_CHANGELOG, PcConfig,
    SHADER_STYLES, SHADER_TIERS,
    net_api::{self, RemotePcConfig, ServerLiveStatus},
    skins::{self, FaceCache, SKIN_GROUPS},
    voice,
};
use horizon_client::ui_theme::{Face, Ui, color};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use winit::event::MouseButton;
use winit::keyboard::Key;

// Flat-dark Obsidian Palette (matching FreedomGlassKit v2.5)
const BG_CANVAS: u32 = color::hex(0x0A0E15, 255);
const BG_SIDEBAR: u32 = color::hex(0x0F141E, 255);
const BG_HEADER: u32 = color::hex(0x0D121B, 255);
const BG_CARD: u32 = color::hex(0x141A26, 255);
const BG_CARD_SEL: u32 = color::hex(0x1B2436, 255);
const BG_INPUT: u32 = color::hex(0x0B0F17, 255);
const BG_BTN: u32 = color::hex(0x1E293B, 255);
const BG_BTN_HOVER: u32 = color::hex(0x28354C, 255);
const BORDER_SUBTLE: u32 = color::hex(0x222E42, 255);
const ACCENT: u32 = color::hex(0xF59E0B, 255);
const ACCENT_HOVER: u32 = color::hex(0xFBBF24, 255);
const ON_ACCENT: u32 = color::hex(0x0B1120, 255);
const EMERALD: u32 = color::hex(0x10B981, 255);
const SKY: u32 = color::hex(0x38BDF8, 255);
const CORAL: u32 = color::hex(0xEF4444, 255);
const TEXT: u32 = color::hex(0xF8FAFC, 255);
const TEXT_SEC: u32 = color::hex(0x94A3B8, 255);
const TEXT_MUTED: u32 = color::hex(0x64748B, 255);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavPage {
    Home,
    Shaders,
    Mods,
    Skins,
    Graphics,
    Voice,
    Updates,
}

impl NavPage {
    const ALL: [NavPage; 7] = [
        NavPage::Home,
        NavPage::Shaders,
        NavPage::Mods,
        NavPage::Skins,
        NavPage::Graphics,
        NavPage::Voice,
        NavPage::Updates,
    ];
    fn label(self) -> &'static str {
        match self {
            NavPage::Home => "Home & Play",
            NavPage::Shaders => "Shaders",
            NavPage::Mods => "Mods & Packs",
            NavPage::Skins => "Skins",
            NavPage::Graphics => "Graphics",
            NavPage::Voice => "Voice Chat",
            NavPage::Updates => "Updates",
        }
    }
    fn subtitle(self) -> &'static str {
        match self {
            NavPage::Home => "Join Freedom SMP, account, live server status & PC changelog",
            NavPage::Shaders => "Freedom Native WGSL shader with instant Tier & Style controls",
            NavPage::Mods => "Built-in official mods & local resource pack management",
            NavPage::Skins => "30+ starter wardrobe skins + custom PNG import (Android/PC synced)",
            NavPage::Graphics => "Backend, render scale, VSync/FPS cap, PipelineCache & iGPU tuning",
            NavPage::Voice => "Desktop 3D & Team Voice settings for pumpkin-voice-relay",
            NavPage::Updates => "Auto-updater checks freedom-smp-config for new PC releases",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EditField {
    None,
    Username,
    TeamName,
    ResourcesPath,
}

#[derive(Clone, Debug)]
enum ClickAct {
    Nav(NavPage),
    PlaySmp,
    LaunchMenu,
    ToggleAutoJoin,
    CancelAutoJoin,
    FocusField(EditField),
    OpenGameDir,
    BrowseResources,
    SetShaderPack(String),
    SetShaderTier(u8),
    SetShaderStyle(u8),
    ToggleWaving,
    ToggleBloom,
    StepFog(i8),
    OpenShaderDir,
    ImportShader,
    ToggleMod(String),
    OpenModsDir,
    OpenPacksDir,
    SetSkinGroup(usize),
    SelectSkin(String),
    ToggleSkinModel,
    ImportSkin,
    SetApi(String),
    SetPresent(String),
    SetRenderScale(u32),
    SetMaxFps(u32),
    SetRenderDist(i32),
    TogglePipelineCache,
    ToggleXyzHud,
    ToggleFpsPill,
    ToggleCornerMap,
    ApplyIgpuPreset,
    ApplyLowRamPreset,
    CopyLastCrash,
    CycleMicDevice,
    ToggleOpenMic,
    ToggleMute,
    StepMicGain(i8),
    StepNoiseGate(i8),
    StepSpeakerVol(i8),
    SetTeamMode(u8),
    CheckUpdates,
    OpenUrl(String),
    CopyText(String, String),
    ToggleFullscreen,
}

pub(super) enum LaunchOutcome {
    Quit,
    Launch { join_smp: bool, resources: PathBuf },
}

pub(super) fn should_show_launcher(options: &Options) -> bool {
    if std::env::var("FREEDOM_SKIP_LAUNCHER").as_deref() == Ok("1") {
        return false;
    }
    options.execution_role.is_client()
        && options.world.is_none()
        && options.server.is_none()
        && options.quick_play.is_none()
        && options.dedicated.is_none()
        && options.benchmark.is_none()
        && options.frames.is_none()
        && options.world_frames.is_none()
        && options.control.is_none()
        && !options.offscreen
        && !options.headless
}

pub(super) fn maybe_show(options: &mut Options, settings: &mut Settings) -> Result<bool> {
    if !should_show_launcher(options) {
        if std::env::var("FREEDOM_SKIP_LAUNCHER").as_deref() == Ok("1")
            && options.execution_role.is_client()
            && let Ok(home) = std::env::current_dir()
        {
            let cfg = PcConfig::load(&home);
            cfg.write_native_shader_options(&home.join("shaderpacks"));
            cfg.apply_to_settings(settings);
            cfg.seed_freedom_bridge();
            horizon_client::memory_governor::set_pipeline_cache_override(cfg.pipeline_cache);
        }
        return Ok(true);
    }
    let home = std::env::current_dir()?;
    let mut cfg = PcConfig::load(&home);
    if cfg.username.trim().is_empty() {
        cfg.username = options.player_name();
    }
    let shader_installed = freedom_pc::install_bundled_assets(&home, &cfg);
    let _ = skins::apply_active_skin(&home, &cfg.username, &cfg.skin_id, &cfg.skin_model);
    horizon_client::memory_governor::set_pipeline_cache_override(cfg.pipeline_cache);
    cfg.apply_to_settings(settings);

    let smoke_test = std::env::var("FREEDOM_SMOKE_TEST").as_deref() == Ok("1");
    let smoke_exit_after = std::env::var("FREEDOM_SMOKE_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(5);

    let initial_resources = freedom_pc::resolve_resources_dir(&options.resources, &cfg.custom_resources_path);
    // Keep startup instant on 4 GB Windows PCs: run mic enumeration, shader check,
    // crash report scan/upload, and server polls asynchronously on background threads.
    let (status_tx, status_rx) = mpsc::channel();
    let (cfg_tx, cfg_rx) = mpsc::channel();
    let (skin_tx, skin_rx) = mpsc::channel();
    let (mic_tx, mic_rx) = mpsc::channel();
    let (shader_tx, shader_rx) = mpsc::channel();
    let (crash_tx, crash_rx) = mpsc::channel();

    spawn_status_fetch(
        status_tx.clone(),
        cfg.security_udp_host.clone(),
        cfg.security_udp_port,
        cfg.server_host.clone(),
        cfg.server_port,
    );
    spawn_remote_cfg_fetch(cfg_tx.clone());
    {
        let _ = std::thread::Builder::new()
            .name("freedom-pc-mics".into())
            .spawn(move || {
                let _ = mic_tx.send(voice::list_input_devices());
            });
    }
    {
        let sp = home.join("shaderpacks/freedom_native.hshader");
        let _ = std::thread::Builder::new()
            .name("freedom-pc-shader-check".into())
            .spawn(move || {
                let _ = shader_tx.send(check_bundled_shader(&sp, shader_installed));
            });
    }

    let mut app = PcLauncherApp {
        home: home.clone(),
        cfg,
        page: NavPage::Home,
        window: None,
        renderer: None,
        gui_atlas: Some(HudAtlas::build(&options.resources).unwrap_or_else(|_| HudAtlas::boot())),
        panorama: Arc::new(horizon_client::gfx::panorama::Faces {
            size: 1,
            pixels: [0u8; 4].repeat(6),
        }),
        pointer: (0.0, 0.0),
        scroll: 0.0,
        hits: Vec::new(),
        focus: EditField::None,
        fullscreen: false,
        resources_dir: initial_resources,
        shader_check_text: "Checking shader...".to_owned(),
        mic_devices: Vec::new(),
        mic_rx,
        shader_rx,
        crash_rx,
        crash_tx,
        last_crash: None,
        skin_group: 0,
        faces: FaceCache::default(),
        status: None,
        status_rx,
        status_tx,
        last_status_poll: Instant::now(),
        remote_cfg: None,
        cfg_rx,
        cfg_tx,
        skin_rx,
        skin_tx,
        toast: None,
        auto_join_at: None,
        outcome: LaunchOutcome::Quit,
        frames: 0,
        fps: 0.0,
        fps_frames: 0,
        fps_at: Instant::now(),
        started: Instant::now(),
        smoke_test,
        smoke_exit_secs: smoke_exit_after,
        logged_backend: false,
        dirty: true,
        ctrl_held: false,
        error: None,
    };

    if app.cfg.auto_join_smp && app.resources_dir.is_some() && !smoke_test {
        app.auto_join_at = Some(Instant::now() + Duration::from_secs(3));
    }

    horizon_client::hud::GUI_SCALE.store(1, Ordering::Relaxed);
    EventLoop::new()?.run_app(&mut app)?;
    if let Some(err) = app.error.take() {
        return Err(err);
    }

    // Persist final desktop settings into options.txt & freedom-pc.json.
    app.cfg.save(&home);
    app.cfg.write_native_shader_options(&home.join("shaderpacks"));
    app.cfg.apply_to_settings(settings);
    app.cfg.seed_freedom_bridge();
    horizon_client::memory_governor::set_pipeline_cache_override(app.cfg.pipeline_cache);
    settings.save(&home.join("options.txt"));

    let outcome = std::mem::replace(&mut app.outcome, LaunchOutcome::Quit);
    let username = app.cfg.username.trim().to_owned();
    let server_addr = app.cfg.server_address();
    let fullscreen = app.fullscreen;
    let udp_host = app.cfg.security_udp_host.clone();
    let udp_port = app.cfg.security_udp_port;
    let gpu_name = app
        .renderer
        .as_ref()
        .map_or_else(String::new, |r| r.info.name.clone());
    // Release the launcher's winit window, Vulkan device, and audio handles before spawning/execing.
    drop(app);

    match outcome {
        LaunchOutcome::Quit => Ok(false),
        LaunchOutcome::Launch {
            join_smp,
            resources,
        } => {
            // Fire non-blocking server activity telemetry (matches Android /api/security/activity).
            let target_srv = if join_smp {
                server_addr.clone()
            } else {
                "Title Menu".to_owned()
            };
            let user_for_bg = username.clone();
            let _ = std::thread::Builder::new()
                .name("freedom-pc-activity".into())
                .spawn(move || {
                    let _ = net_api::send_security_activity(
                        &udp_host,
                        udp_port,
                        &user_for_bg,
                        &gpu_name,
                        if join_smp { "Freedom SMP" } else { "Title Menu" },
                        &target_srv,
                    );
                });
            // winit forbids creating a second EventLoop in the same process, so hand off to a fresh
            // game process with FREEDOM_SKIP_LAUNCHER=1 instead of returning into game.rs's loop.
            let exe = std::env::current_exe()?;
            let mut cmd = std::process::Command::new(exe);
            cmd.current_dir(&home);
            cmd.env("FREEDOM_SKIP_LAUNCHER", "1");

            let mut skip_next = false;
            for arg in std::env::args_os().skip(1) {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if let Some(s) = arg.to_str() {
                    match s {
                        "--resources" | "--game-dir" | "--gameDir" | "--name" | "--server"
                        | "--quickPlayMultiplayer" => {
                            skip_next = true;
                            continue;
                        }
                        "--fullscreen" => continue,
                        _ => {}
                    }
                }
                cmd.arg(arg);
            }
            cmd.arg("--game-dir").arg(&home);
            cmd.arg("--resources").arg(&resources);
            if !username.is_empty() {
                cmd.arg("--name").arg(&username);
            }
            if join_smp && !server_addr.is_empty() {
                cmd.arg("--server").arg(&server_addr);
            }
            if fullscreen {
                cmd.arg("--fullscreen");
            }

            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                let err = cmd.exec();
                Err(format!("failed to exec game process: {err}").into())
            }
            #[cfg(not(unix))]
            {
                cmd.spawn()
                    .map_err(|err| format!("failed to launch game process: {err}"))?;
                Ok(false)
            }
        }
    }
}

fn check_bundled_shader(path: &Path, installed: bool) -> String {
    if !installed || !path.is_file() {
        return "Bundled shader not found".to_owned();
    }
    match horizon_shader_api::Pack::read(path).and_then(|p| {
        horizon_shader_api::check(&p)
            .map(|r| (p.manifest.version, r.stages.len()))
            .map_err(|e| format!("{} error(s)", e.len()))
    }) {
        Ok((ver, stages)) => format!("Verified v{ver} • {stages} stages OK"),
        Err(e) => format!("Check failed: {e}"),
    }
}

fn spawn_status_fetch(
    tx: mpsc::Sender<ServerLiveStatus>,
    udp_host: String,
    udp_port: u16,
    mc_host: String,
    mc_port: u16,
) {
    let _ = std::thread::Builder::new()
        .name("freedom-pc-status".into())
        .spawn(move || {
            let st = net_api::fetch_server_status(&udp_host, udp_port, &mc_host, mc_port);
            let _ = tx.send(st);
        });
}

fn spawn_remote_cfg_fetch(tx: mpsc::Sender<Option<RemotePcConfig>>) {
    let _ = std::thread::Builder::new()
        .name("freedom-pc-updater".into())
        .spawn(move || {
            let _ = tx.send(net_api::fetch_remote_config());
        });
}

struct PcLauncherApp {
    home: PathBuf,
    cfg: PcConfig,
    page: NavPage,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    gui_atlas: Option<HudAtlas>,
    panorama: Arc<horizon_client::gfx::panorama::Faces>,
    pointer: (f64, f64),
    scroll: f32,
    hits: Vec<([f32; 4], ClickAct)>,
    focus: EditField,
    fullscreen: bool,
    resources_dir: Option<PathBuf>,
    shader_check_text: String,
    mic_devices: Vec<String>,
    mic_rx: Receiver<Vec<String>>,
    shader_rx: Receiver<String>,
    crash_rx: Receiver<Option<(String, String)>>,
    crash_tx: mpsc::Sender<Option<(String, String)>>,
    last_crash: Option<(String, String)>,
    skin_group: usize,
    faces: FaceCache,
    status: Option<ServerLiveStatus>,
    status_rx: Receiver<ServerLiveStatus>,
    status_tx: mpsc::Sender<ServerLiveStatus>,
    last_status_poll: Instant,
    remote_cfg: Option<RemotePcConfig>,
    cfg_rx: Receiver<Option<RemotePcConfig>>,
    cfg_tx: mpsc::Sender<Option<RemotePcConfig>>,
    skin_rx: Receiver<String>,
    skin_tx: mpsc::Sender<String>,
    toast: Option<(String, u32, Instant)>,
    auto_join_at: Option<Instant>,
    outcome: LaunchOutcome,
    frames: u64,
    fps: f32,
    fps_frames: u32,
    fps_at: Instant,
    started: Instant,
    smoke_test: bool,
    smoke_exit_secs: u64,
    logged_backend: bool,
    dirty: bool,
    ctrl_held: bool,
    error: Option<Box<dyn std::error::Error>>,
}

impl PcLauncherApp {
    fn show_toast(&mut self, msg: impl Into<String>, col: u32) {
        self.toast = Some((msg.into(), col, Instant::now() + Duration::from_secs(4)));
        self.dirty = true;
    }

    fn size(&self) -> [u32; 2] {
        self.renderer
            .as_ref()
            .map_or([1160, 720], |r| [r.config.width, r.config.height])
    }

    fn poll_bg(&mut self) {
        while let Ok(st) = self.status_rx.try_recv() {
            self.status = Some(st);
            self.dirty = true;
        }
        while let Ok(devs) = self.mic_rx.try_recv() {
            self.mic_devices = devs;
            self.dirty = true;
        }
        while let Ok(s) = self.shader_rx.try_recv() {
            self.shader_check_text = s;
            self.dirty = true;
        }
        while let Ok(c) = self.crash_rx.try_recv() {
            if c.is_some() {
                self.last_crash = c;
                self.dirty = true;
            }
        }
        while let Ok(opt) = self.cfg_rx.try_recv() {
            if let Some(rc) = opt {
                if !rc.voice_host.is_empty() {
                    self.cfg.voice_host = rc.voice_host.clone();
                }
                if rc.voice_port > 0 {
                    self.cfg.voice_port = rc.voice_port;
                }
                if !rc.security_udp_host.is_empty() {
                    self.cfg.security_udp_host = rc.security_udp_host.clone();
                }
                if rc.security_udp_port > 0 {
                    self.cfg.security_udp_port = rc.security_udp_port;
                }
                if rc.update_available {
                    self.show_toast(
                        format!("Update available: PC v{}", rc.pc_version),
                        SKY,
                    );
                }
                self.remote_cfg = Some(rc);
                self.dirty = true;
            }
        }
        while let Ok(msg) = self.skin_rx.try_recv() {
            self.show_toast(msg, EMERALD);
        }
        if self.last_status_poll.elapsed() >= Duration::from_secs(20) {
            self.last_status_poll = Instant::now();
            spawn_status_fetch(
                self.status_tx.clone(),
                self.cfg.security_udp_host.clone(),
                self.cfg.security_udp_port,
                self.cfg.server_host.clone(),
                self.cfg.server_port,
            );
        }
    }

    fn sync_skin_bg(&self, png_bytes: Vec<u8>) {
        let host = self.cfg.security_udp_host.clone();
        let port = self.cfg.security_udp_port;
        let user = self.cfg.username.clone();
        let model = self.cfg.skin_model.clone();
        let tx = self.skin_tx.clone();
        let _ = std::thread::Builder::new()
            .name("freedom-pc-skin-sync".into())
            .spawn(move || {
                let ok = net_api::upload_skin_sync(&host, port, &user, &png_bytes, &model);
                let _ = tx.send(if ok {
                    "Skin synced to Freedom SMP (Android + PC)".to_owned()
                } else {
                    "Skin saved locally (server sync offline)".to_owned()
                });
            });
    }

    fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        if let Some(w) = &self.window {
            w.set_fullscreen(
                self.fullscreen
                    .then_some(winit::window::Fullscreen::Borderless(None)),
            );
        }
    }

    fn btn(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, label: &str, primary: bool, act: ClickAct) {
        let hovered = hit_rect(ui.cursor, [x, y, w, h]);
        let (fill, ink) = if primary {
            (if hovered { ACCENT_HOVER } else { ACCENT }, ON_ACCENT)
        } else {
            (if hovered { BG_BTN_HOVER } else { BG_BTN }, TEXT)
        };
        ui.rounded(x, y, w, h, 8.0, fill);
        if !primary {
            ui.border(x, y, w, h, 8.0, BORDER_SUBTLE);
        }
        let fit = ui.fit_text(Face::Medium, 12.0, label, w - 16.0);
        let tw = ui.measure(Face::Medium, 12.0, &fit);
        ui.text(Face::Medium, 12.0, x + (w - tw) * 0.5, y + (h - 17.0) * 0.5, ink, &fit);
        self.hits.push(([x, y, w, h], act));
    }

    fn chip(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, label: &str, selected: bool, act: ClickAct) {
        let hovered = hit_rect(ui.cursor, [x, y, w, h]);
        let fill = if selected {
            ACCENT
        } else if hovered {
            BG_BTN_HOVER
        } else {
            BG_CARD
        };
        let ink = if selected { ON_ACCENT } else { TEXT_SEC };
        ui.rounded(x, y, w, h, 7.0, fill);
        ui.border(x, y, w, h, 7.0, if selected { ACCENT } else { BORDER_SUBTLE });
        let fit = ui.fit_text(Face::Medium, 11.0, label, w - 10.0);
        let tw = ui.measure(Face::Medium, 11.0, &fit);
        ui.text(Face::Medium, 11.0, x + (w - tw) * 0.5, y + (h - 15.0) * 0.5, ink, &fit);
        self.hits.push(([x, y, w, h], act));
    }

    fn toggle_row(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, desc: &str, on: bool, act: ClickAct) {
        ui.rounded(x, y, w, 46.0, 9.0, BG_CARD);
        ui.border(x, y, w, 46.0, 9.0, BORDER_SUBTLE);
        ui.text(Face::Medium, 12.5, x + 14.0, y + 7.0, TEXT, title);
        let d = ui.fit_text(Face::Regular, 10.5, desc, w - 90.0);
        ui.text(Face::Regular, 10.5, x + 14.0, y + 25.0, TEXT_MUTED, &d);
        let sw_x = x + w - 58.0;
        let sw_y = y + 12.0;
        ui.rounded(sw_x, sw_y, 42.0, 22.0, 11.0, if on { EMERALD } else { BG_BTN });
        let knob_x = if on { sw_x + 22.0 } else { sw_x + 3.0 };
        ui.rounded(knob_x, sw_y + 3.0, 16.0, 16.0, 8.0, TEXT);
        self.hits.push(([x, y, w, 46.0], act));
    }

    fn draw_ui(&mut self, ui: &mut Ui) {
        self.hits.clear();
        let (w, h) = (ui.w, ui.h);
        ui.fill(0.0, 0.0, w, h, BG_CANVAS);

        // Sidebar
        let side_w = 196.0f32.min(w * 0.28);
        ui.fill(0.0, 0.0, side_w, h, BG_SIDEBAR);
        ui.fill(side_w - 1.0, 0.0, 1.0, h, BORDER_SUBTLE);

        // Brand mark
        ui.rounded(16.0, 16.0, 32.0, 32.0, 8.0, ACCENT);
        ui.text_centered(Face::SemiBold, 16.0, 32.0, 21.0, ON_ACCENT, "F");
        ui.text(Face::SemiBold, 14.5, 56.0, 15.0, TEXT, "Freedom SMP");
        ui.text(Face::Mono, 10.0, 56.0, 33.0, ACCENT, &format!("PC v{LAUNCHER_VERSION}"));

        // Nav items
        let mut ny = 70.0;
        for pg in NavPage::ALL {
            let active = self.page == pg;
            let rect = [12.0, ny, side_w - 24.0, 34.0];
            let hov = hit_rect(ui.cursor, rect);
            if active || hov {
                ui.rounded(rect[0], rect[1], rect[2], rect[3], 8.0, if active { BG_CARD_SEL } else { BG_CARD });
                if active {
                    ui.rounded(rect[0], rect[1] + 6.0, 3.0, 22.0, 1.5, ACCENT);
                }
            }
            ui.text(
                Face::Medium,
                12.0,
                rect[0] + 14.0,
                rect[1] + 8.0,
                if active { TEXT } else { TEXT_SEC },
                pg.label(),
            );
            if pg == NavPage::Updates
                && self.remote_cfg.as_ref().is_some_and(|c| c.update_available)
            {
                ui.rounded(rect[0] + rect[2] - 18.0, rect[1] + 13.0, 8.0, 8.0, 4.0, EMERALD);
            }
            self.hits.push((rect, ClickAct::Nav(pg)));
            ny += 38.0;
        }

        // Bottom sidebar controls
        self.btn(ui, 12.0, h - 82.0, side_w - 24.0, 30.0, "Open Game Folder", false, ClickAct::OpenGameDir);
        self.btn(
            ui,
            12.0,
            h - 44.0,
            side_w - 24.0,
            30.0,
            if self.fullscreen { "Windowed (F11)" } else { "Fullscreen (F11)" },
            false,
            ClickAct::ToggleFullscreen,
        );

        // Header
        let cx = side_w;
        let cw = w - side_w;
        ui.fill(cx, 0.0, cw, 58.0, BG_HEADER);
        ui.fill(cx, 57.0, cw, 1.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 17.0, cx + 22.0, 11.0, TEXT, self.page.label());
        let sub = ui.fit_text(Face::Regular, 11.0, self.page.subtitle(), cw - 340.0);
        ui.text(Face::Regular, 11.0, cx + 22.0, 33.0, TEXT_MUTED, &sub);

        // Live server status pill in header
        let (st_col, st_txt) = match &self.status {
            Some(s) if s.online => (
                EMERALD,
                format!("{} / {} online • {} ms", s.players_online, s.max_players, s.ping_ms),
            ),
            Some(_) => (CORAL, "Server offline".to_owned()),
            None => (TEXT_MUTED, "Checking server...".to_owned()),
        };
        let pill_w = 186.0;
        let px = cx + cw - pill_w - 150.0;
        if px > cx + 200.0 {
            ui.rounded(px, 15.0, pill_w, 28.0, 14.0, BG_CARD);
            ui.border(px, 15.0, pill_w, 28.0, 14.0, BORDER_SUBTLE);
            ui.rounded(px + 11.0, 25.0, 8.0, 8.0, 4.0, st_col);
            let fit = ui.fit_text(Face::Medium, 10.5, &st_txt, pill_w - 30.0);
            ui.text(Face::Medium, 10.5, px + 25.0, 21.0, TEXT, &fit);
        }

        // Skin + Username badge in header
        let ux = cx + cw - 140.0;
        ui.rounded(ux, 13.0, 124.0, 32.0, 16.0, BG_CARD);
        ui.border(ux, 13.0, 124.0, 32.0, 16.0, BORDER_SUBTLE);
        if let Some(head) = self.faces.get(&self.home, &self.cfg.skin_id) {
            skins::draw_head(ui, ux + 6.0, 19.0, 20.0, &head);
        } else {
            ui.rounded(ux + 6.0, 19.0, 20.0, 20.0, 4.0, ACCENT);
        }
        let ulabel = ui.fit_text(Face::Medium, 11.0, &self.cfg.username, 86.0);
        ui.text(Face::Medium, 11.0, ux + 32.0, 21.0, TEXT, &ulabel);
        self.hits.push(([ux, 13.0, 124.0, 32.0], ClickAct::Nav(NavPage::Skins)));

        // Content viewport (drawn before sidebar/header backdrop edges for crisp scroll clipping)
        let body = [cx + 22.0, 72.0, cw - 44.0, h - 88.0];
        let content_x = body[0];
        let content_y = body[1] - self.scroll;
        let content_w = body[2];
        match self.page {
            NavPage::Home => self.draw_home(ui, content_x, content_y, content_w),
            NavPage::Shaders => self.draw_shaders(ui, content_x, content_y, content_w),
            NavPage::Mods => self.draw_mods(ui, content_x, content_y, content_w),
            NavPage::Skins => self.draw_skins(ui, content_x, content_y, content_w),
            NavPage::Graphics => self.draw_graphics(ui, content_x, content_y, content_w),
            NavPage::Voice => self.draw_voice(ui, content_x, content_y, content_w),
            NavPage::Updates => self.draw_updates(ui, content_x, content_y, content_w),
        }
        // Keep scrolled content cleanly clipped below header bar.
        ui.fill(cx, 0.0, cw, 58.0, BG_HEADER);
        ui.fill(cx, 57.0, cw, 1.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 17.0, cx + 22.0, 11.0, TEXT, self.page.label());
        ui.text(Face::Regular, 11.0, cx + 22.0, 33.0, TEXT_MUTED, &sub);
        if px > cx + 200.0 {
            ui.rounded(px, 15.0, pill_w, 28.0, 14.0, BG_CARD);
            ui.border(px, 15.0, pill_w, 28.0, 14.0, BORDER_SUBTLE);
            ui.rounded(px + 11.0, 25.0, 8.0, 8.0, 4.0, st_col);
            let fit = ui.fit_text(Face::Medium, 10.5, &st_txt, pill_w - 30.0);
            ui.text(Face::Medium, 10.5, px + 25.0, 21.0, TEXT, &fit);
        }
        ui.rounded(ux, 13.0, 124.0, 32.0, 16.0, BG_CARD);
        ui.border(ux, 13.0, 124.0, 32.0, 16.0, BORDER_SUBTLE);
        if let Some(head) = self.faces.get(&self.home, &self.cfg.skin_id) {
            skins::draw_head(ui, ux + 6.0, 19.0, 20.0, &head);
        } else {
            ui.rounded(ux + 6.0, 19.0, 20.0, 20.0, 4.0, ACCENT);
        }
        ui.text(Face::Medium, 11.0, ux + 32.0, 21.0, TEXT, &ulabel);
        self.hits.retain(|(r, _)| r[0] < cx || r[1] >= 58.0);
        self.hits.push(([ux, 13.0, 124.0, 32.0], ClickAct::Nav(NavPage::Skins)));

        // Toast pill
        if let Some((msg, col, until)) = &self.toast {
            if Instant::now() < *until {
                let tw = (ui.measure(Face::Medium, 11.5, msg) + 32.0).min(cw - 40.0);
                let tx = cx + (cw - tw) * 0.5;
                let ty = h - 46.0;
                ui.rounded(tx, ty, tw, 32.0, 16.0, color::hex(0x0F172A, 245));
                ui.border(tx, ty, tw, 32.0, 16.0, *col);
                let fit = ui.fit_text(Face::Medium, 11.5, msg, tw - 20.0);
                ui.text_centered(Face::Medium, 11.5, tx + tw * 0.5, ty + 8.0, TEXT, &fit);
            } else {
                self.toast = None;
            }
        }
    }

    fn draw_home(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        // Hero play card
        ui.rounded(x, y, w, 140.0, 12.0, BG_CARD);
        ui.border(x, y, w, 140.0, 12.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 20.0, x + 22.0, y + 18.0, TEXT, "Freedom SMP — PC Edition");
        ui.text(
            Face::Regular,
            12.0,
            x + 22.0,
            y + 46.0,
            TEXT_SEC,
            "100% Native Rust Desktop Client • Vulkan / DX12 / OpenGL • Android + PC Cross-Play",
        );

        let play_label = if let Some(at) = self.auto_join_at {
            let secs = at.saturating_duration_since(Instant::now()).as_secs() + 1;
            format!("AUTO-JOINING IN {secs}s...")
        } else {
            "PLAY FREEDOM SMP".to_owned()
        };
        self.btn(ui, x + 22.0, y + 82.0, 210.0, 40.0, &play_label, true, ClickAct::PlaySmp);
        self.btn(ui, x + 244.0, y + 82.0, 140.0, 40.0, "Open Title Menu", false, ClickAct::LaunchMenu);
        if self.auto_join_at.is_some() {
            self.btn(ui, x + 396.0, y + 82.0, 96.0, 40.0, "Cancel", false, ClickAct::CancelAutoJoin);
        }

        // Auto-Join toggle pill
        let aj_x = x + w - 196.0;
        ui.rounded(aj_x, y + 82.0, 174.0, 40.0, 8.0, BG_INPUT);
        ui.border(aj_x, y + 82.0, 174.0, 40.0, 8.0, BORDER_SUBTLE);
        ui.text(Face::Medium, 11.5, aj_x + 12.0, y + 94.0, TEXT, "Auto-Join SMP");
        let sw_x = aj_x + 120.0;
        ui.rounded(sw_x, y + 91.0, 42.0, 22.0, 11.0, if self.cfg.auto_join_smp { EMERALD } else { BG_BTN });
        ui.rounded(if self.cfg.auto_join_smp { sw_x + 22.0 } else { sw_x + 3.0 }, y + 94.0, 16.0, 16.0, 8.0, TEXT);
        self.hits.push(([aj_x, y + 82.0, 174.0, 40.0], ClickAct::ToggleAutoJoin));

        // Account & Skin + Prepared Resources row
        let half = (w - 14.0) * 0.5;
        let r1y = y + 154.0;
        ui.rounded(x, r1y, half, 118.0, 10.0, BG_CARD);
        ui.border(x, r1y, half, 118.0, 10.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 13.0, x + 16.0, r1y + 12.0, TEXT, "Account & Skin Preview");
        if let Some(head) = self.faces.get(&self.home, &self.cfg.skin_id) {
            skins::draw_head(ui, x + 16.0, r1y + 42.0, 56.0, &head);
        } else {
            ui.rounded(x + 16.0, r1y + 42.0, 56.0, 56.0, 8.0, BG_BTN);
        }
        let ubox = [x + 86.0, r1y + 44.0, half - 104.0, 32.0];
        let u_active = self.focus == EditField::Username;
        ui.rounded(ubox[0], ubox[1], ubox[2], ubox[3], 6.0, BG_INPUT);
        ui.border(ubox[0], ubox[1], ubox[2], ubox[3], 6.0, if u_active { ACCENT } else { BORDER_SUBTLE });
        let utext = if u_active {
            format!("{}|", self.cfg.username)
        } else {
            self.cfg.username.clone()
        };
        let ufit = ui.fit_text(Face::Medium, 12.0, &utext, ubox[2] - 16.0);
        ui.text(Face::Medium, 12.0, ubox[0] + 10.0, ubox[1] + 8.0, TEXT, &ufit);
        self.hits.push((ubox, ClickAct::FocusField(EditField::Username)));
        let skin_meta = format!("Skin: {} ({})", self.cfg.skin_id.trim_end_matches(".png"), self.cfg.skin_model);
        let sm_fit = ui.fit_text(Face::Regular, 10.5, &skin_meta, half - 104.0);
        ui.text(Face::Regular, 10.5, x + 86.0, r1y + 84.0, TEXT_MUTED, &sm_fit);

        // Resources status card
        let rx = x + half + 14.0;
        ui.rounded(rx, r1y, half, 118.0, 10.0, BG_CARD);
        ui.border(rx, r1y, half, 118.0, 10.0, if self.resources_dir.is_some() { BORDER_SUBTLE } else { ACCENT });
        ui.text(Face::SemiBold, 13.0, rx + 16.0, r1y + 12.0, TEXT, "Minecraft 26.3 Resources");
        let (res_col, res_msg) = match &self.resources_dir {
            Some(p) => (EMERALD, format!("Ready: {}", p.display())),
            None => (ACCENT, "Missing 26.3 resources — select prepared folder or install Horizon".to_owned()),
        };
        let rfit = ui.fit_text(Face::Regular, 10.5, &res_msg, half - 32.0);
        ui.text(Face::Regular, 10.5, rx + 16.0, r1y + 34.0, res_col, &rfit);
        if self.focus == EditField::ResourcesPath {
            let pbox = [rx + 16.0, r1y + 52.0, half - 32.0, 22.0];
            ui.rounded(pbox[0], pbox[1], pbox[2], pbox[3], 5.0, BG_INPUT);
            ui.border(pbox[0], pbox[1], pbox[2], pbox[3], 5.0, ACCENT);
            let ptxt = ui.fit_text(Face::Mono, 9.5, &format!("{}|", self.cfg.custom_resources_path), pbox[2] - 12.0);
            ui.text(Face::Mono, 9.5, pbox[0] + 6.0, pbox[1] + 4.0, TEXT, &ptxt);
            ui.text(Face::Regular, 9.0, rx + 16.0, r1y + 78.0, TEXT_MUTED, "Paste path with Ctrl+V, then press Enter");
            self.btn(ui, rx + 16.0, r1y + 92.0, 120.0, 22.0, "Select Folder", false, ClickAct::BrowseResources);
        } else {
            self.btn(ui, rx + 16.0, r1y + 62.0, 126.0, 32.0, "Select Folder...", false, ClickAct::BrowseResources);
            self.btn(ui, rx + 150.0, r1y + 62.0, 102.0, 32.0, "Paste Path", false, ClickAct::FocusField(EditField::ResourcesPath));
            if self.resources_dir.is_none() {
                self.btn(
                    ui,
                    rx + 260.0,
                    r1y + 62.0,
                    (half - 276.0).max(96.0),
                    32.0,
                    "Get Horizon",
                    true,
                    ClickAct::OpenUrl("https://playhorizon.dev/".to_owned()),
                );
            }
        }

        // PC Changelog + Shortcut cheat sheet (+ previous crash banner when present)
        let r2y = r1y + 132.0;
        if let Some((cname, _)) = &self.last_crash {
            ui.rounded(x, r2y, w, 36.0, 8.0, color::hex(0x451A1A, 255));
            ui.border(x, r2y, w, 36.0, 8.0, CORAL);
            let cf = ui.fit_text(Face::Medium, 11.0, &format!("Last crash captured ({cname}) — uploaded to Freedom Hub when online"), w - 180.0);
            ui.text(Face::Medium, 11.0, x + 14.0, r2y + 10.0, TEXT, &cf);
            self.btn(ui, x + w - 150.0, r2y + 5.0, 138.0, 26.0, "Copy Crash Log", false, ClickAct::CopyLastCrash);
        }
        let cly = if self.last_crash.is_some() { r2y + 46.0 } else { r2y };
        ui.rounded(x, cly, w, 210.0, 10.0, BG_CARD);
        ui.border(x, cly, w, 210.0, 10.0, BORDER_SUBTLE);
        ui.text(
            Face::SemiBold,
            13.0,
            x + 16.0,
            cly + 12.0,
            TEXT,
            &format!("PC Edition v{LAUNCHER_VERSION} Changelog & Keybinds"),
        );
        let mut cy = cly + 38.0;
        for line in PC_CHANGELOG {
            let f = ui.fit_text(Face::Regular, 11.0, &format!("•  {line}"), w - 32.0);
            ui.text(Face::Regular, 11.0, x + 16.0, cy, TEXT_SEC, &f);
            cy += 20.0;
        }
        ui.rounded(x + 16.0, cly + 166.0, w - 32.0, 30.0, 7.0, BG_INPUT);
        ui.text(
            Face::Mono,
            10.5,
            x + 26.0,
            cly + 174.0,
            SKY,
            "Right Shift / F8: Freedom Hub  •  N: 2D/3D Map  •  V: Voice PTT/Toggle  •  M: Mute  •  F11: Fullscreen",
        );
    }

    fn draw_shaders(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let active_native = self.cfg.shader_pack == "freedom_native.hshader";
        ui.rounded(x, y, w, 152.0, 12.0, if active_native { BG_CARD_SEL } else { BG_CARD });
        ui.border(x, y, w, 152.0, 12.0, if active_native { ACCENT } else { BORDER_SUBTLE });
        ui.text(Face::SemiBold, 16.0, x + 18.0, y + 14.0, TEXT, "Freedom Native Shader");
        ui.text(Face::Mono, 10.5, x + 18.0, y + 38.0, EMERALD, &self.shader_check_text);

        self.btn(
            ui,
            x + w - 280.0,
            y + 16.0,
            130.0,
            32.0,
            if active_native { "Active" } else { "Enable Native" },
            active_native,
            ClickAct::SetShaderPack("freedom_native.hshader".to_owned()),
        );
        self.btn(
            ui,
            x + w - 138.0,
            y + 16.0,
            120.0,
            32.0,
            "OFF (Vanilla)",
            self.cfg.shader_pack.is_empty(),
            ClickAct::SetShaderPack(String::new()),
        );

        // Tier selector
        ui.text(Face::Medium, 11.5, x + 18.0, y + 66.0, TEXT_SEC, "Performance Tier");
        let mut tx = x + 18.0;
        for (i, label) in SHADER_TIERS.iter().enumerate() {
            let extra = match i {
                0 => "Fast (No Shadows)",
                1 => "Balanced (512px) ★",
                _ => "Ultra (1024px + Mirror)",
            };
            let _ = label;
            self.chip(ui, tx, y + 86.0, 168.0, 32.0, extra, self.cfg.shader_tier == i as u8, ClickAct::SetShaderTier(i as u8));
            tx += 178.0;
        }

        // Style selector
        ui.text(Face::Medium, 11.5, x + 18.0, y + 124.0, TEXT_MUTED, "Style:");
        let mut sx = x + 64.0;
        for (i, label) in SHADER_STYLES.iter().enumerate() {
            self.chip(ui, sx, y + 120.0, 112.0, 24.0, label, self.cfg.shader_style == i as u8, ClickAct::SetShaderStyle(i as u8));
            sx += 120.0;
        }

        let mut ry = y + 168.0;
        self.toggle_row(ui, x, ry, w, "Waving World", "Gentle wind animation on leaves, crops, plants and water", self.cfg.waving_world, ClickAct::ToggleWaving);
        ry += 56.0;
        self.toggle_row(ui, x, ry, w, "Quarter-Res Bloom", "Soft 0.25x glow on sun, torches, lava and glowing ores", self.cfg.bloom, ClickAct::ToggleBloom);
        ry += 56.0;

        ui.rounded(x, ry, w, 46.0, 9.0, BG_CARD);
        ui.border(x, ry, w, 46.0, 9.0, BORDER_SUBTLE);
        ui.text(Face::Medium, 12.5, x + 14.0, ry + 13.0, TEXT, &format!("Atmospheric Fog Density: {:.1}", self.cfg.fog_density));
        self.btn(ui, x + w - 120.0, ry + 8.0, 48.0, 30.0, "-", false, ClickAct::StepFog(-1));
        self.btn(ui, x + w - 62.0, ry + 8.0, 48.0, 30.0, "+", false, ClickAct::StepFog(1));
        ry += 62.0;

        self.btn(ui, x, ry, 180.0, 36.0, "Open Shader Folder", false, ClickAct::OpenShaderDir);
        self.btn(ui, x + 194.0, ry, 180.0, 36.0, "Import .hshader...", true, ClickAct::ImportShader);
        ui.text(Face::Regular, 10.5, x + 390.0, ry + 11.0, TEXT_MUTED, "Tip: Drag & drop any .hshader onto this window");
    }

    fn draw_mods(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        for (id, name, desc) in OFFICIAL_MODS {
            let on = self.cfg.enabled_mods.iter().any(|m| m == id);
            self.toggle_row(ui, x, ry, w, name, desc, on, ClickAct::ToggleMod(id.to_owned()));
            ry += 54.0;
        }
        ry += 10.0;
        self.btn(ui, x, ry, 180.0, 36.0, "Open Mods Folder", false, ClickAct::OpenModsDir);
        self.btn(ui, x + 194.0, ry, 210.0, 36.0, "Open Resource Packs Folder", false, ClickAct::OpenPacksDir);
    }

    fn draw_skins(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        self.btn(ui, x, y, 168.0, 34.0, "+ Import Skin (.png)", true, ClickAct::ImportSkin);
        let model_label = if self.cfg.skin_model == "slim" {
            "Model: Slim (Alex)"
        } else {
            "Model: Classic (Steve)"
        };
        self.btn(ui, x + 180.0, y, 180.0, 34.0, model_label, false, ClickAct::ToggleSkinModel);

        let mut gx = x;
        let gy = y + 46.0;
        for (i, g) in SKIN_GROUPS.iter().enumerate() {
            let cw = (ui.measure(Face::Medium, 11.0, g) + 22.0).max(58.0);
            self.chip(ui, gx, gy, cw, 28.0, g, self.skin_group == i, ClickAct::SetSkinGroup(i));
            gx += cw + 8.0;
        }

        let entries = skins::list_skins(&self.home, SKIN_GROUPS[self.skin_group]);
        let cols = ((w / 118.0).floor() as usize).max(4);
        let card_w = (w - (cols as f32 - 1.0) * 10.0) / cols as f32;
        let mut sy = gy + 42.0;
        for row in entries.chunks(cols) {
            if sy + 88.0 > ui.h - 10.0 {
                break;
            }
            for (c, entry) in row.iter().enumerate() {
                let cx = x + c as f32 * (card_w + 10.0);
                let sel = self.cfg.skin_id == entry.id;
                ui.rounded(cx, sy, card_w, 84.0, 9.0, if sel { BG_CARD_SEL } else { BG_CARD });
                ui.border(cx, sy, card_w, 84.0, 9.0, if sel { ACCENT } else { BORDER_SUBTLE });
                if let Some(head) = self.faces.get(&self.home, &entry.id) {
                    skins::draw_head(ui, cx + (card_w - 40.0) * 0.5, sy + 12.0, 40.0, &head);
                } else {
                    ui.rounded(cx + (card_w - 40.0) * 0.5, sy + 12.0, 40.0, 40.0, 6.0, BG_BTN);
                }
                let lbl = ui.fit_text(Face::Medium, 10.5, &entry.label, card_w - 10.0);
                ui.text_centered(Face::Medium, 10.5, cx + card_w * 0.5, sy + 59.0, if sel { ACCENT } else { TEXT }, &lbl);
                self.hits.push(([cx, sy, card_w, 84.0], ClickAct::SelectSkin(entry.id.clone())));
            }
            sy += 94.0;
        }
    }

    fn draw_graphics(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        self.btn(ui, x, ry, 236.0, 32.0, "Low-RAM 4GB Preset (Fast)", true, ClickAct::ApplyLowRamPreset);
        self.btn(ui, x + 248.0, ry, 250.0, 32.0, "Ryzen / Vega iGPU Preset", false, ClickAct::ApplyIgpuPreset);
        let total_gb = (freedom_pc::system_total_ram_mb() as f32 / 1024.0).round() as u64;
        if total_gb > 0 {
            ui.text(Face::Mono, 10.5, x + 512.0, ry + 8.0, TEXT_MUTED, &format!("Detected RAM: ~{total_gb} GB"));
        }
        ry += 44.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Graphics Backend");
        let mut bx = x;
        for (id, label) in [("auto", "Auto"), ("vulkan", "Vulkan"), ("dx12", "DX12"), ("opengl", "OpenGL")] {
            self.chip(ui, bx, ry + 20.0, 100.0, 30.0, label, self.cfg.graphics_api == id, ClickAct::SetApi(id.to_owned()));
            bx += 110.0;
        }
        ry += 62.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Render Scale");
        let mut sx = x;
        for pct in [75, 80, 85, 90, 95, 100] {
            self.chip(ui, sx, ry + 20.0, 68.0, 30.0, &format!("{pct}%"), self.cfg.render_scale == pct, ClickAct::SetRenderScale(pct));
            sx += 76.0;
        }
        ry += 62.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "VSync / Present Mode");
        let mut vx = x;
        for (id, label) in [("fifo", "Fifo (VSync)"), ("mailbox", "Mailbox"), ("immediate", "Immediate")] {
            self.chip(ui, vx, ry + 20.0, 128.0, 30.0, label, self.cfg.present_mode == id, ClickAct::SetPresent(id.to_owned()));
            vx += 138.0;
        }
        ry += 62.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "FPS Cap");
        let mut fx = x;
        for fps in [60, 90, 120, 144, 165, 240, 0] {
            let lbl = if fps == 0 { "Uncapped".to_owned() } else { fps.to_string() };
            self.chip(ui, fx, ry + 20.0, 74.0, 30.0, &lbl, self.cfg.max_fps == fps, ClickAct::SetMaxFps(fps));
            fx += 82.0;
        }
        ry += 62.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Render Distance (Chunks)");
        let mut dx = x;
        for rd in [4, 6, 8, 10, 12, 16] {
            self.chip(ui, dx, ry + 20.0, 68.0, 30.0, &format!("{rd}"), self.cfg.render_distance == rd, ClickAct::SetRenderDist(rd));
            dx += 76.0;
        }
        ry += 62.0;

        self.toggle_row(ui, x, ry, w, "Persistent Vulkan PipelineCache", "Speeds up shader compilation on relaunch (self-healing)", self.cfg.pipeline_cache, ClickAct::TogglePipelineCache);
        ry += 54.0;
        self.toggle_row(ui, x, ry, w, "Top-Left XYZ + Facing HUD Pill", "Compact live coordinates overlay inside gameplay", self.cfg.show_xyz_hud, ClickAct::ToggleXyzHud);
        ry += 54.0;
        self.toggle_row(ui, x, ry, w, "Corner Minimap & FPS Pill", "Toggle crisp corner minimap + FPS readout", self.cfg.show_corner_minimap && self.cfg.show_fps_pill, ClickAct::ToggleCornerMap);
    }

    fn draw_voice(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        let mic_label = if self.cfg.mic_device.is_empty() {
            "System Default Microphone".to_owned()
        } else {
            self.cfg.mic_device.clone()
        };
        ui.rounded(x, ry, w, 52.0, 9.0, BG_CARD);
        ui.border(x, ry, w, 52.0, 9.0, BORDER_SUBTLE);
        ui.text(Face::Medium, 12.0, x + 14.0, ry + 8.0, TEXT, "Input Microphone (click to cycle)");
        let mf = ui.fit_text(Face::Mono, 11.0, &mic_label, w - 180.0);
        ui.text(Face::Mono, 11.0, x + 14.0, ry + 28.0, SKY, &mf);
        self.btn(ui, x + w - 134.0, ry + 11.0, 120.0, 30.0, "Switch Mic", false, ClickAct::CycleMicDevice);
        ry += 64.0;

        self.toggle_row(ui, x, ry, w, "Open-Mic Mode (Off = Push-to-Talk 'V')", "Toggle between hold-to-talk (V) and always-listening voice", self.cfg.voice_open_mic, ClickAct::ToggleOpenMic);
        ry += 54.0;
        self.toggle_row(ui, x, ry, w, "Start Muted (Hotkey 'M')", "Mute outgoing microphone audio across all servers", self.cfg.voice_muted, ClickAct::ToggleMute);
        ry += 58.0;

        for (label, val_txt, act_m, act_p) in [
            ("Mic Gain", format!("{:.0}%", self.cfg.voice_mic_gain * 100.0), ClickAct::StepMicGain(-1), ClickAct::StepMicGain(1)),
            ("Noise Gate", format!("{:.1}%", self.cfg.voice_noise_gate * 100.0), ClickAct::StepNoiseGate(-1), ClickAct::StepNoiseGate(1)),
            ("Speaker Volume", format!("{:.0}%", self.cfg.voice_speaker_vol * 100.0), ClickAct::StepSpeakerVol(-1), ClickAct::StepSpeakerVol(1)),
        ] {
            ui.rounded(x, ry, w, 44.0, 9.0, BG_CARD);
            ui.border(x, ry, w, 44.0, 9.0, BORDER_SUBTLE);
            ui.text(Face::Medium, 12.0, x + 14.0, ry + 13.0, TEXT, &format!("{label}: {val_txt}"));
            self.btn(ui, x + w - 118.0, ry + 7.0, 48.0, 30.0, "-", false, act_m);
            self.btn(ui, x + w - 60.0, ry + 7.0, 48.0, 30.0, "+", false, act_p);
            ry += 52.0;
        }

        ry += 6.0;
        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Voice Routing Mode");
        let mut mx = x;
        for (i, lbl) in [(0, "Proximity 3D"), (1, "Team Only"), (2, "Hybrid (3D + Team)")] {
            self.chip(ui, mx, ry + 20.0, 152.0, 30.0, lbl, self.cfg.voice_team_mode == i, ClickAct::SetTeamMode(i));
            mx += 162.0;
        }
        ry += 62.0;
        ui.text(
            Face::Mono,
            10.5,
            x,
            ry,
            TEXT_MUTED,
            &format!("Relay: {}:{}  •  Per-server room isolation active", self.cfg.voice_host, self.cfg.voice_port),
        );
    }

    fn draw_updates(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        ui.rounded(x, y, w, 148.0, 12.0, BG_CARD);
        ui.border(x, y, w, 148.0, 12.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 16.0, x + 18.0, y + 16.0, TEXT, &format!("Installed: Freedom SMP PC v{LAUNCHER_VERSION}"));
        let (col, msg) = match &self.remote_cfg {
            Some(rc) if rc.update_available => (EMERALD, format!("New version available: PC v{} — {}", rc.pc_version, rc.pc_changelog)),
            Some(rc) if !rc.pc_version.is_empty() => (EMERALD, format!("Up to date (latest remote: v{})", rc.pc_version)),
            Some(_) => (TEXT_SEC, "Connected to freedom-smp-config (no newer PC release listed)".to_owned()),
            None => (TEXT_MUTED, "Checking freedom-smp-config config.json...".to_owned()),
        };
        let fit = ui.fit_text(Face::Regular, 11.5, &msg, w - 36.0);
        ui.text(Face::Regular, 11.5, x + 18.0, y + 48.0, col, &fit);
        self.btn(ui, x + 18.0, y + 88.0, 140.0, 34.0, "Check Again", false, ClickAct::CheckUpdates);
        if let Some(rc) = &self.remote_cfg {
            let url = if cfg!(target_os = "windows") {
                rc.pc_windows_url.clone()
            } else {
                rc.pc_linux_url.clone()
            };
            if !url.is_empty() {
                self.btn(ui, x + 170.0, y + 88.0, 180.0, 34.0, "Download Release", true, ClickAct::OpenUrl(url));
            }
        }

        let r2 = y + 166.0;
        ui.rounded(x, r2, w, 108.0, 10.0, BG_CARD);
        ui.border(x, r2, w, 108.0, 10.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 13.5, x + 18.0, r2 + 14.0, TEXT, "FreedomBridge.jar Plugin (for External Server Owners)");
        ui.text(Face::Regular, 11.0, x + 18.0, r2 + 38.0, TEXT_SEC, "Drop into Paper / Spigot / Purpur plugins/ — zero extra ports needed.");
        self.btn(
            ui,
            x + 18.0,
            r2 + 64.0,
            180.0,
            30.0,
            "Copy Plugin Link",
            true,
            ClickAct::CopyText(FREEDOM_BRIDGE_URL.to_owned(), "FreedomBridge link copied!".to_owned()),
        );
    }

    fn apply_action(&mut self, act: ClickAct, event_loop: &ActiveEventLoop) {
        self.auto_join_at = None;
        match act {
            ClickAct::Nav(p) => {
                self.page = p;
                self.scroll = 0.0;
                self.focus = EditField::None;
            }
            ClickAct::PlaySmp => self.try_launch(true, event_loop),
            ClickAct::LaunchMenu => self.try_launch(false, event_loop),
            ClickAct::ToggleAutoJoin => {
                self.cfg.auto_join_smp = !self.cfg.auto_join_smp;
                self.cfg.save(&self.home);
            }
            ClickAct::CancelAutoJoin => self.auto_join_at = None,
            ClickAct::FocusField(f) => self.focus = f,
            ClickAct::OpenGameDir => freedom_pc::open_folder(&self.home),
            ClickAct::BrowseResources => {
                if let Some(p) = freedom_pc::pick_folder("Select prepared Minecraft 26.3 resources folder") {
                    let chosen = freedom_pc::resolve_resources_dir(&p, &p.display().to_string());
                    self.cfg.custom_resources_path = p.display().to_string();
                    self.resources_dir = chosen.clone();
                    self.cfg.save(&self.home);
                    if let Some(valid) = chosen {
                        self.cfg.custom_resources_path = valid.display().to_string();
                        self.cfg.save(&self.home);
                        self.show_toast("Verified & linked Minecraft 26.3 resources!", EMERALD);
                    } else {
                        let reason = freedom_pc::verify_resources_dir(&p)
                            .err()
                            .unwrap_or_else(|| "Missing horizon-resources.json".to_owned());
                        self.show_toast(reason, CORAL);
                    }
                }
            }
            ClickAct::SetShaderPack(name) => {
                self.cfg.shader_pack = name;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
            }
            ClickAct::SetShaderTier(t) => {
                let idx = t.min(2);
                self.cfg.shader_tier = idx;
                self.cfg.shader_pack = "freedom_native.hshader".to_owned();
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
                self.show_toast(format!("Shader Tier: {}", SHADER_TIERS[idx as usize]), ACCENT);
            }
            ClickAct::SetShaderStyle(s) => {
                let idx = s.min(2);
                self.cfg.shader_style = idx;
                self.cfg.shader_pack = "freedom_native.hshader".to_owned();
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
                self.show_toast(format!("Shader Style: {}", SHADER_STYLES[idx as usize]), SKY);
            }
            ClickAct::ToggleWaving => {
                self.cfg.waving_world = !self.cfg.waving_world;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleBloom => {
                self.cfg.bloom = !self.cfg.bloom;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
            }
            ClickAct::StepFog(d) => {
                self.cfg.fog_density = (self.cfg.fog_density + d as f32 * 0.1).clamp(0.4, 2.0);
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
            }
            ClickAct::OpenShaderDir => freedom_pc::open_folder(&self.home.join("shaderpacks")),
            ClickAct::ImportShader => {
                if let Some(p) = freedom_pc::pick_file("Import .hshader pack", "hshader") {
                    self.import_file(&p);
                }
            }
            ClickAct::ToggleMod(id) => {
                if let Some(pos) = self.cfg.enabled_mods.iter().position(|m| m == &id) {
                    self.cfg.enabled_mods.remove(pos);
                } else {
                    self.cfg.enabled_mods.push(id);
                }
                self.cfg.save(&self.home);
            }
            ClickAct::OpenModsDir => freedom_pc::open_folder(&self.home.join("horizon-mods")),
            ClickAct::OpenPacksDir => freedom_pc::open_folder(&self.home.join("resourcepacks")),
            ClickAct::SetSkinGroup(i) => self.skin_group = i.min(SKIN_GROUPS.len() - 1),
            ClickAct::SelectSkin(id) => {
                self.cfg.skin_id = id.clone();
                self.cfg.save(&self.home);
                match skins::apply_active_skin(&self.home, &self.cfg.username, &id, &self.cfg.skin_model) {
                    Ok(bytes) => self.sync_skin_bg(bytes),
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::ToggleSkinModel => {
                self.cfg.skin_model = if self.cfg.skin_model == "slim" { "classic" } else { "slim" }.to_owned();
                self.cfg.save(&self.home);
                if let Ok(bytes) = skins::apply_active_skin(&self.home, &self.cfg.username, &self.cfg.skin_id, &self.cfg.skin_model) {
                    self.sync_skin_bg(bytes);
                }
            }
            ClickAct::ImportSkin => {
                if let Some(p) = freedom_pc::pick_file("Import Skin PNG (64x64)", "png") {
                    self.import_file(&p);
                }
            }
            ClickAct::SetApi(a) => {
                self.cfg.graphics_api = a;
                self.cfg.save(&self.home);
                self.show_toast("Backend saved (applied on Play)", SKY);
            }
            ClickAct::SetPresent(m) => {
                self.cfg.present_mode = m;
                self.cfg.save(&self.home);
            }
            ClickAct::SetRenderScale(pct) => {
                self.cfg.render_scale = pct;
                self.cfg.save(&self.home);
            }
            ClickAct::SetMaxFps(f) => {
                self.cfg.max_fps = f;
                self.cfg.save(&self.home);
            }
            ClickAct::SetRenderDist(d) => {
                self.cfg.render_distance = d;
                self.cfg.save(&self.home);
            }
            ClickAct::TogglePipelineCache => {
                self.cfg.pipeline_cache = !self.cfg.pipeline_cache;
                horizon_client::memory_governor::set_pipeline_cache_override(self.cfg.pipeline_cache);
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleXyzHud => {
                self.cfg.show_xyz_hud = !self.cfg.show_xyz_hud;
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleFpsPill => {
                self.cfg.show_fps_pill = !self.cfg.show_fps_pill;
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleCornerMap => {
                self.cfg.show_corner_minimap = !self.cfg.show_corner_minimap;
                self.cfg.save(&self.home);
            }
            ClickAct::ApplyLowRamPreset => {
                self.cfg.graphics_api = "auto".to_owned();
                self.cfg.shader_pack = "freedom_native.hshader".to_owned();
                self.cfg.shader_tier = 0; // Fast (shadowless)
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                self.cfg.render_scale = 75;
                self.cfg.present_mode = "fifo".to_owned();
                self.cfg.max_fps = 60;
                self.cfg.render_distance = 6;
                self.cfg.show_corner_minimap = false;
                self.cfg.pipeline_cache = true;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
                self.show_toast("Applied 4 GB Low-RAM Preset (Fast, 75%, 60 FPS)", EMERALD);
            }
            ClickAct::CopyLastCrash => {
                if let Some((_, body)) = &self.last_crash {
                    if freedom_pc::copy_to_clipboard(body) {
                        self.show_toast("Crash log copied to clipboard!", EMERALD);
                    } else {
                        self.show_toast("Clipboard unavailable", CORAL);
                    }
                }
            }
            ClickAct::ApplyIgpuPreset => {
                self.cfg.graphics_api = "auto".to_owned();
                self.cfg.shader_pack = "freedom_native.hshader".to_owned();
                self.cfg.shader_tier = 1; // Balanced 512px shadows
                self.cfg.render_scale = 90;
                self.cfg.present_mode = "fifo".to_owned();
                self.cfg.max_fps = 120;
                self.cfg.render_distance = 8;
                self.cfg.pipeline_cache = true;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
                self.show_toast("Applied Ryzen / Vega iGPU preset (Balanced shadows)", EMERALD);
            }
            ClickAct::CycleMicDevice => {
                if self.mic_devices.is_empty() {
                    self.mic_devices = voice::list_input_devices();
                }
                if self.mic_devices.is_empty() {
                    self.show_toast("No microphone detected on this system", ACCENT);
                } else {
                    let cur = self.mic_devices.iter().position(|d| d == &self.cfg.mic_device);
                    let next = match cur {
                        None => Some(self.mic_devices[0].clone()),
                        Some(i) if i + 1 < self.mic_devices.len() => Some(self.mic_devices[i + 1].clone()),
                        Some(_) => None,
                    };
                    self.cfg.mic_device = next.unwrap_or_default();
                    self.cfg.save(&self.home);
                }
            }
            ClickAct::ToggleOpenMic => {
                self.cfg.voice_open_mic = !self.cfg.voice_open_mic;
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleMute => {
                self.cfg.voice_muted = !self.cfg.voice_muted;
                self.cfg.save(&self.home);
            }
            ClickAct::StepMicGain(d) => {
                self.cfg.voice_mic_gain = (self.cfg.voice_mic_gain + d as f32 * 0.1).clamp(0.0, 2.0);
                self.cfg.save(&self.home);
            }
            ClickAct::StepNoiseGate(d) => {
                self.cfg.voice_noise_gate = (self.cfg.voice_noise_gate + d as f32 * 0.005).clamp(0.0, 0.25);
                self.cfg.save(&self.home);
            }
            ClickAct::StepSpeakerVol(d) => {
                self.cfg.voice_speaker_vol = (self.cfg.voice_speaker_vol + d as f32 * 0.1).clamp(0.0, 2.0);
                self.cfg.save(&self.home);
            }
            ClickAct::SetTeamMode(m) => {
                self.cfg.voice_team_mode = m;
                self.cfg.save(&self.home);
            }
            ClickAct::CheckUpdates => {
                spawn_remote_cfg_fetch(self.cfg_tx.clone());
                self.show_toast("Checking freedom-smp-config...", SKY);
            }
            ClickAct::OpenUrl(url) => freedom_pc::open_uri(&url),
            ClickAct::CopyText(txt, note) => {
                if freedom_pc::copy_to_clipboard(&txt) {
                    self.show_toast(note, EMERALD);
                } else {
                    self.show_toast("Clipboard unavailable", CORAL);
                }
            }
            ClickAct::ToggleFullscreen => self.toggle_fullscreen(),
        }
    }

    fn import_file(&mut self, path: &Path) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "hshader" {
            let Some(fname_os) = path.file_name() else {
                self.show_toast("Invalid shader file path", CORAL);
                return;
            };
            let dir = self.home.join("shaderpacks");
            let _ = std::fs::create_dir_all(&dir);
            let dst = dir.join(fname_os);
            match std::fs::copy(path, &dst) {
                Ok(_) => {
                    let fname = dst.file_name().unwrap_or_default().to_string_lossy().to_string();
                    self.cfg.shader_pack = fname.clone();
                    self.cfg.save(&self.home);
                    self.show_toast(format!("Imported shader: {fname}"), EMERALD);
                }
                Err(e) => self.show_toast(format!("Shader import failed: {e}"), CORAL),
            }
        } else if ext == "png" {
            match skins::import_custom_skin(&self.home, path) {
                Ok(id) => {
                    self.faces.clear();
                    self.cfg.skin_id = id.clone();
                    self.cfg.save(&self.home);
                    if let Ok(bytes) = skins::apply_active_skin(&self.home, &self.cfg.username, &id, &self.cfg.skin_model) {
                        self.sync_skin_bg(bytes);
                    }
                    self.show_toast("Custom skin imported!", EMERALD);
                }
                Err(e) => self.show_toast(e, CORAL),
            }
        }
    }

    fn try_launch(&mut self, join_smp: bool, event_loop: &ActiveEventLoop) {
        if let Some(res) = self.resources_dir.clone() {
            self.outcome = LaunchOutcome::Launch {
                join_smp,
                resources: res,
            };
            event_loop.exit();
        } else {
            self.show_toast("Select your prepared Minecraft 26.3 folder first (horizon-resources.json)", ACCENT);
        }
    }

    fn draw(&mut self) {
        let mut batch = HudBatch::new(self.size());
        let cursor = (
            self.pointer.0 as f32 / batch.scale,
            self.pointer.1 as f32 / batch.scale,
        );
        if let Some(atlas) = self.gui_atlas.take() {
            let mut ui = Ui::new(&atlas, &mut batch, cursor);
            self.draw_ui(&mut ui);
            ui.finish();
            self.gui_atlas = Some(atlas);
        }
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        if !self.logged_backend {
            self.logged_backend = true;
            let gpu_name = renderer.info.name.clone();
            let backend_str = format!("{:?}", renderer.info.backend);
            log::info!(
                "[FreedomPC] v{LAUNCHER_VERSION} backend={backend_str} gpu=\"{gpu_name}\" driver=\"{}\" shader=\"{}\" ram_mb={} total_ram_mb={}",
                renderer.info.driver,
                self.shader_check_text,
                freedom_pc::current_ram_mb(),
                freedom_pc::system_total_ram_mb(),
            );
            // Send non-blocking device check-in & flush any previous crash report to Freedom Security Hub.
            if !self.smoke_test {
                let home = self.home.clone();
                let host = self.cfg.security_udp_host.clone();
                let port = self.cfg.security_udp_port;
                let user = self.cfg.username.clone();
                let shader = self.cfg.shader_pack.clone();
                let tier = format!("tier={}", self.cfg.shader_tier);
                let tx = self.crash_tx.clone();
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-telemetry".into())
                    .spawn(move || {
                        let _ = net_api::send_security_checkin(
                            &host,
                            port,
                            &user,
                            &gpu_name,
                            &backend_str,
                            "PC Launcher",
                        );
                        let latest = net_api::scan_and_flush_crash_reports(
                            &home,
                            &host,
                            port,
                            &user,
                            &gpu_name,
                            &shader,
                            &tier,
                        );
                        let _ = tx.send(latest);
                    });
            }
        }
        match renderer.render(&loading_frame(&batch)) {
            Ok(true) => {
                self.frames += 1;
                self.fps_frames += 1;
                if self.fps_at.elapsed() >= Duration::from_secs(1) {
                    self.fps = self.fps_frames as f32 / self.fps_at.elapsed().as_secs_f32();
                    self.fps_frames = 0;
                    self.fps_at = Instant::now();
                }
            }
            Ok(false) => {
                horizon_client::ui_theme::reset_atlas();
            }
            Err(e) => log::warn!("[FreedomPC] frame failed: {e}"),
        }
    }
}

fn hit_rect((cx, cy): (f32, f32), [x, y, w, h]: [f32; 4]) -> bool {
    cx >= x && cx < x + w && cy >= y && cy < y + h
}

impl ApplicationHandler for PcLauncherApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Freedom SMP Launcher — PC Edition")
            .with_window_icon(horizon_client::window::icon())
            .with_inner_size(winit::dpi::LogicalSize::new(1160.0, 720.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(880.0, 560.0));
        let made = event_loop.create_window(attrs).map_err(Into::into).and_then(|w| {
            let w = Arc::new(w);
            let r = loading_renderer(
                w.clone(),
                false,
                self.gui_atlas.as_ref(),
                Some(self.panorama.as_ref()),
                None,
                self.cfg.graphics_api_enum(),
            )?;
            Ok((w, r))
        });
        match made {
            Ok((w, r)) => {
                w.request_redraw();
                self.window = Some(w);
                self.renderer = Some(r);
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone().filter(|w| w.id() == id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(r) = &mut self.renderer {
                    r.resize(size.width, size.height);
                }
                self.dirty = true;
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.dirty = false;
                self.draw();
            }
            WindowEvent::DroppedFile(path) => {
                self.import_file(&path);
                self.dirty = true;
                window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = (position.x, position.y);
                self.dirty = true;
                window.request_redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y * 28.0,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                self.scroll = (self.scroll - dy).clamp(0.0, 260.0);
                self.dirty = true;
                window.request_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.ctrl_held = mods.state().control_key();
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let batch = HudBatch::new(self.size());
                let density = (batch.width * batch.scale / 1040.0)
                    .min(batch.height * batch.scale / 700.0)
                    .clamp(1.0, 4.0);
                let cursor = (self.pointer.0 as f32 / density, self.pointer.1 as f32 / density);
                let hit = self
                    .hits
                    .iter()
                    .rev()
                    .find(|(r, _)| hit_rect(cursor, *r))
                    .map(|(_, a)| a.clone());
                if let Some(act) = hit {
                    self.apply_action(act, event_loop);
                } else {
                    self.focus = EditField::None;
                }
                self.dirty = true;
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if event.physical_key == PhysicalKey::Code(KeyCode::F11) && !event.repeat {
                    self.toggle_fullscreen();
                } else if event.physical_key == PhysicalKey::Code(KeyCode::Escape) {
                    if self.focus != EditField::None {
                        self.focus = EditField::None;
                    } else {
                        event_loop.exit();
                    }
                } else if self.focus != EditField::None {
                    let max_len = match self.focus {
                        EditField::Username => 16,
                        EditField::TeamName => 24,
                        EditField::ResourcesPath => 260,
                        EditField::None => unreachable!(),
                    };
                    let is_paste = self.ctrl_held
                        && event.physical_key == PhysicalKey::Code(KeyCode::KeyV);
                    let target = match self.focus {
                        EditField::Username => &mut self.cfg.username,
                        EditField::TeamName => &mut self.cfg.voice_team_name,
                        EditField::ResourcesPath => &mut self.cfg.custom_resources_path,
                        EditField::None => unreachable!(),
                    };
                    if event.physical_key == PhysicalKey::Code(KeyCode::Backspace) {
                        target.pop();
                    } else if event.physical_key == PhysicalKey::Code(KeyCode::Enter) {
                        self.cfg.save(&self.home);
                        if self.focus == EditField::ResourcesPath {
                            let raw = self.cfg.custom_resources_path.trim().trim_matches('"').to_owned();
                            let found = freedom_pc::resolve_resources_dir(Path::new(&raw), &raw);
                            self.resources_dir = found.clone();
                            if let Some(valid) = found {
                                self.cfg.custom_resources_path = valid.display().to_string();
                                self.cfg.save(&self.home);
                                self.show_toast("Verified & linked Minecraft 26.3 resources!", EMERALD);
                            } else {
                                let err = freedom_pc::verify_resources_dir(Path::new(&raw))
                                    .err()
                                    .unwrap_or_else(|| "Missing horizon-resources.json".to_owned());
                                self.show_toast(err, CORAL);
                            }
                        }
                        self.focus = EditField::None;
                    } else if is_paste && let Some(clip) = freedom_pc::paste_from_clipboard() {
                        for c in clip.chars().filter(|c| !c.is_control()) {
                            if target.len() < max_len {
                                target.push(c);
                            }
                        }
                    } else if let Key::Character(ch) = &event.logical_key {
                        for c in ch.chars().filter(|c| !c.is_control()) {
                            if target.len() < max_len {
                                target.push(c);
                            }
                        }
                    }
                }
                self.dirty = true;
                window.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if horizon_threads::stop_requests() > 0 {
            event_loop.exit();
            return;
        }
        self.poll_bg();
        if let Some((_, _, until)) = &self.toast
            && Instant::now() >= *until
        {
            self.toast = None;
            self.dirty = true;
        }
        if let Some(at) = self.auto_join_at {
            if Instant::now() >= at {
                self.try_launch(true, event_loop);
                return;
            }
            self.dirty = true;
        }
        if self.smoke_test && self.started.elapsed() >= Duration::from_secs(self.smoke_exit_secs) {
            let backend = self
                .renderer
                .as_ref()
                .map_or("none".to_owned(), |r| format!("{:?}", r.info.backend));
            let gpu = self
                .renderer
                .as_ref()
                .map_or("none".to_owned(), |r| r.info.name.clone());
            println!(
                "[FreedomPC][SmokeTest] PASS version={LAUNCHER_VERSION} backend={backend} gpu=\"{gpu}\" fps={:.1} frames={} ram_mb={} total_ram_mb={} shader=\"{}\" skins={} mics={}",
                self.fps.max(self.frames as f32 / self.started.elapsed().as_secs_f32().max(0.1)),
                self.frames,
                freedom_pc::current_ram_mb(),
                freedom_pc::system_total_ram_mb(),
                self.shader_check_text,
                skins::BUNDLED_SKINS.len(),
                self.mic_devices.len(),
            );
            event_loop.exit();
            return;
        }
        // Only redraw when state changed (or smoke test) — stops idle 700+ FPS burn on 4 GB PCs!
        if (self.dirty || self.smoke_test)
            && let Some(w) = &self.window
        {
            w.request_redraw();
        }
        let wait_ms = if self.smoke_test {
            16
        } else if self.auto_join_at.is_some() || self.toast.is_some() {
            100
        } else {
            250
        };
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(wait_ms),
        ));
    }
}

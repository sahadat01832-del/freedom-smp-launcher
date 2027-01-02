//! Freedom SMP Launcher — Native Rust Pre-Game Desktop UI (Windows, Linux, macOS; x64 + ARM64).
//!
//! Renders a flagship Obsidian-Navy desktop launcher using `horizon_client::ui_theme::Ui`
//! (bundled fonts + GPU-accelerated `wgpu`). On first run with no game files, clicking
//! `DOWNLOAD & PLAY` fetches Minecraft 26.3 Lite (< 90 MB, SHA-1 verified) directly from
//! Mojang HTTPS servers via `official_install`, prepares world registries from the bundled
//! `engine-data.zip`, and auto-joins Freedom SMP in one click.

use super::*;
use horizon_client::freedom_pc::{
    self, FREEDOM_BRIDGE_URL, LAUNCHER_VERSION, OFFICIAL_MODS, PC_CHANGELOG, PcConfig,
    RELEASES_PAGE_URL, SHADER_STYLES, SHADER_TIERS,
    net_api::{self, RemotePcConfig, ServerLiveStatus},
    skins::{self, FaceCache, SKIN_GROUPS},
    voice,
};
use horizon_client::official_install::{InstallProgress, InstallStage};
use horizon_client::shader_pack_list::{self, Entry as ShaderEntry, Kind as ShaderKind};
use horizon_client::ui_theme::{Face, GradientDirection, Icon, Ui, color};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use winit::event::MouseButton;
use winit::keyboard::Key;

// Freedom Midnight Palette: deep obsidian surfaces, aurora teal accent, crisp neutral text.
const BG_CANVAS: u32 = color::hex(0x05080F, 255);
const BG_SIDEBAR: u32 = color::hex(0x080D16, 255);
const BG_HEADER: u32 = color::hex(0x090F19, 255);
const BG_CARD: u32 = color::hex(0x0F1724, 255);
const BG_CARD_HOVER: u32 = color::hex(0x141F30, 255);
const BG_CARD_SEL: u32 = color::hex(0x172A3C, 255);
const BG_INPUT: u32 = color::hex(0x060A12, 255);
const BG_BTN: u32 = color::hex(0x162235, 255);
const BG_BTN_HOVER: u32 = color::hex(0x1F3049, 255);
const BORDER_SUBTLE: u32 = color::hex(0xFFFFFF, 20);
const BORDER_STRONG: u32 = color::hex(0xFFFFFF, 52);

const ACCENT: u32 = color::hex(0x2DD4BF, 255);
const ACCENT_HOVER: u32 = color::hex(0x5EEAD4, 255);
const ACCENT_SOFT: u32 = color::hex(0x2DD4BF, 30);
const ACCENT_BORDER: u32 = color::hex(0x2DD4BF, 150);
const ON_ACCENT: u32 = color::hex(0x03110F, 255);

const EMERALD: u32 = color::hex(0x34D399, 255);
const EMERALD_SOFT: u32 = color::hex(0x34D399, 30);
const SKY: u32 = color::hex(0x60A5FA, 255);
const SKY_SOFT: u32 = color::hex(0x60A5FA, 30);
const CORAL: u32 = color::hex(0xF87171, 255);
const CORAL_BG: u32 = color::hex(0x3A1A20, 255);

const TEXT: u32 = color::hex(0xF8FAFC, 255);
const TEXT_SEC: u32 = color::hex(0xCBD5E1, 255);
const TEXT_MUTED: u32 = color::hex(0x7D8DA3, 255);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavPage {
    Home,
    Shaders,
    Mods,
    Store,
    Instances,
    Skins,
    Graphics,
    Voice,
    Updates,
}

impl NavPage {
    const ALL: [NavPage; 9] = [
        NavPage::Home,
        NavPage::Shaders,
        NavPage::Mods,
        NavPage::Store,
        NavPage::Instances,
        NavPage::Skins,
        NavPage::Graphics,
        NavPage::Voice,
        NavPage::Updates,
    ];
    fn label(self) -> &'static str {
        match self {
            NavPage::Home => "Dashboard",
            NavPage::Shaders => "Shaders",
            NavPage::Mods => "Mods & Content",
            NavPage::Store => "Browse & Install",
            NavPage::Instances => "Instances",
            NavPage::Skins => "Skins",
            NavPage::Graphics => "Graphics",
            NavPage::Voice => "Voice Chat",
            NavPage::Updates => "Updates",
        }
    }
    fn subtitle(self) -> &'static str {
        match self {
            NavPage::Home => "One-click play, live server status, profile and release notes",
            NavPage::Shaders => "Freedom Native WGSL shader plus Java zip and Iris packs",
            NavPage::Mods => "Installed mods, resource packs and per-item controls",
            NavPage::Store => "One-tap Modrinth and Horizon installs with checksum verification",
            NavPage::Instances => "Isolated worlds, mods, packs and shaders per instance",
            NavPage::Skins => "30+ starter skins with custom PNG import, synced to Android",
            NavPage::Graphics => "Backend, render scale, VSync, FPS cap, pipeline cache and RAM tuning",
            NavPage::Voice => "Desktop 3D and team voice with per-server isolation",
            NavPage::Updates => "Release channel and server bridge status for Freedom SMP",
        }
    }
    fn icon(self) -> Icon {
        match self {
            NavPage::Home => Icon::Play,
            NavPage::Shaders => Icon::Shaders,
            NavPage::Mods => Icon::Mods,
            NavPage::Store => Icon::Installed,
            NavPage::Instances => Icon::Folder,
            NavPage::Skins => Icon::Skins,
            NavPage::Graphics => Icon::Monitor,
            NavPage::Voice => Icon::Settings,
            NavPage::Updates => Icon::Installed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EditField {
    None,
    Username,
    ResourcesPath,
    FeedbackComment,
    StoreQuery,
    InstanceName,
}

#[derive(Clone, Debug)]
enum ClickAct {
    Nav(NavPage),
    PlaySmp,
    LaunchMenu,
    RetryInstall,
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
    RefreshShaders,
    ToggleMod(String),
    ToggleInstalledMod(String),
    ImportMod,
    ImportPack,
    DeleteMod(String),
    DeletePack(String),
    OpenModsDir,
    OpenPacksDir,
    TogglePack(String),
    MovePack(String, i8),
    StoreKind(freedom_pc::store::Kind),
    StoreSearch,
    StoreHorizon,
    StoreInstall(freedom_pc::store::Project),
    StoreUninstall(String),
    StoreCheckUpdates,
    InstanceCreate,
    InstanceClone,
    InstanceRename,
    InstanceDelete(String),
    InstanceSwitch(String),
    InstanceOpenFolder,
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
    ToggleEntityCulling,
    ToggleShadowCache,
    ToggleFloatingHubBtn,
    ToggleXyzHud,
    ToggleFpsPill,
    ToggleCornerMap,
    ApplyMaxFpsPreset,
    ApplyIgpuPreset,
    ApplyLowRamPreset,
    ApplyAutoPreset,
    ApplyPotatoPreset,
    ApplyBalancedPreset,
    ApplyUltraPreset,
    InstallUpdate,
    DismissUpdateModal,
    SendDiagnostics,
    CopyLastCrash,
    CycleMicDevice,
    ToggleOpenMic,
    ToggleMute,
    StepMicGain(i8),
    StepNoiseGate(i8),
    ToggleNoiseCancel,
    SetVoiceNrMode(u8),
    StepSpeakerVol(i8),
    SetTeamMode(u8),
    CheckUpdates,
    OpenUrl(String),
    CopyText(String, String),
    ToggleFullscreen,
    SetFeedbackCat(u8),
    SendFeedback,
}

enum InstallEvent {
    Progress(InstallProgress),
    Done(std::result::Result<PathBuf, String>),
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

    let initial_resources =
        freedom_pc::resolve_resources_dir(&options.resources, &cfg.custom_resources_path);
    let shader_packs = shader_pack_list::scan(&home.join("shaderpacks"));

    // Keep startup instant on 4 GB PCs: run mic enumeration, shader check,
    // crash report scan/upload, and server polls asynchronously.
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
    let mic_tx_init = mic_tx.clone();
    let _ = std::thread::Builder::new()
        .name("freedom-pc-mics".into())
        .spawn(move || {
            let _ = mic_tx_init.send(voice::list_input_devices());
        });
    let sp = home.join("shaderpacks/golden_hour.hshader");
    let _ = std::thread::Builder::new()
        .name("freedom-pc-shader-check".into())
        .spawn(move || {
            let _ = shader_tx.send(check_bundled_shader(&sp, shader_installed));
        });

    let instances = horizon_client::instances::ensure(&home);
    let root_home = home.clone();
    let initial_active_inst = horizon_client::instances::active_id(&root_home);
    let initial_shader_error = read_shader_error(&home);
    let mut app = PcLauncherApp {
        home,
        root_home,
        cfg,
        store: freedom_pc::store::StoreView::new(),
        store_query: String::new(),
        instances,
        instance_input: String::new(),
        cached_active_instance_id: initial_active_inst,
        cached_mods: Vec::new(),
        cached_enabled_mods: std::collections::BTreeSet::new(),
        cached_packs: Vec::new(),
        cached_enabled_packs: Vec::new(),
        cached_store_records: Vec::new(),
        cached_skins: Vec::new(),
        cached_skins_group: usize::MAX,
        shader_error_cached: initial_shader_error,
        prev_store_busy: false,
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
        installing: false,
        install_rx: None,
        install_stage: String::new(),
        install_stage_kind: InstallStage::Metadata,
        install_done: 0,
        install_total: 0,
        install_error: None,
        pending_launch: None,
        shader_check_text: "Checking shader...".to_owned(),
        shader_packs,
        mic_devices: Vec::new(),
        mic_tx,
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
        page_changed_at: Instant::now(),
        feedback_cat: 0,
        feedback_comment: String::new(),
        last_perf_hb: Instant::now() - Duration::from_secs(10),
        update_busy: false,
        update_msg: None,
        update_progress: None,
        update_started_at: None,
        update_visual_pct: 0.0,
        update_last_anim_at: Instant::now(),
        update_modal_dismissed: false,
        update_prog_rx: None,
        update_rx: None,
        pending_update_restart: None,
        error: None,
    };

    if app.cfg.auto_join_smp && app.resources_dir.is_some() && !smoke_test {
        app.auto_join_at = Some(Instant::now() + Duration::from_secs(3));
    }

    horizon_client::hud::GUI_SCALE.store(0, Ordering::Relaxed);
    EventLoop::new()?.run_app(&mut app)?;
    if let Some(err) = app.error.take() {
        return Err(err);
    }

    let home = app.home.clone();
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
    drop(app);

    match outcome {
        LaunchOutcome::Quit => Ok(false),
        LaunchOutcome::Launch {
            join_smp,
            resources,
        } => {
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
            // winit forbids creating a second EventLoop in one process, so hand off to a fresh
            // game process with FREEDOM_SKIP_LAUNCHER=1.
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
                let mut child = cmd
                    .spawn()
                    .map_err(|err| format!("failed to launch game process: {err}"))?;
                // Verify the child game process survives startup (~500ms) instead of exiting silently.
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_millis(50));
                    match child.try_wait() {
                        Ok(Some(status)) if !status.success() => {
                            let dll_hint = if status.code() == Some(-1073741515_i32) {
                                " (0xC0000135: missing runtime DLL)"
                            } else {
                                ""
                            };
                            return Err(format!(
                                "Game process exited immediately with status {status}{dll_hint}. Check logs/startup_error.txt and logs/latest.log."
                            )
                            .into());
                        }
                        Ok(Some(_)) => return Ok(false),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
                Ok(false)
            }
        }
    }
}

fn read_shader_error(home: &Path) -> Option<String> {
    let text = std::fs::read_to_string(
        home.join("shaderpacks").join(freedom_pc::SHADER_ERROR_FILE),
    )
    .ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(700).collect())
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

fn fmt_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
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
    root_home: PathBuf,
    cfg: PcConfig,
    store: freedom_pc::store::StoreView,
    store_query: String,
    instances: Vec<horizon_client::instances::Instance>,
    instance_input: String,
    cached_active_instance_id: String,
    cached_mods: Vec<String>,
    cached_enabled_mods: std::collections::BTreeSet<String>,
    cached_packs: Vec<String>,
    cached_enabled_packs: Vec<String>,
    cached_store_records: Vec<freedom_pc::store::InstalledRecord>,
    cached_skins: Vec<skins::SkinEntry>,
    cached_skins_group: usize,
    shader_error_cached: Option<String>,
    prev_store_busy: bool,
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
    installing: bool,
    install_rx: Option<Receiver<InstallEvent>>,
    install_stage: String,
    install_stage_kind: InstallStage,
    install_done: u64,
    install_total: u64,
    install_error: Option<String>,
    pending_launch: Option<bool>,
    shader_check_text: String,
    shader_packs: Vec<ShaderEntry>,
    mic_devices: Vec<String>,
    mic_tx: mpsc::Sender<Vec<String>>,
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
    page_changed_at: Instant,
    feedback_cat: u8,
    feedback_comment: String,
    last_perf_hb: Instant,
    update_busy: bool,
    update_msg: Option<String>,
    update_progress: Option<freedom_pc::updater::UpdateProgress>,
    update_started_at: Option<Instant>,
    update_visual_pct: f32,
    update_last_anim_at: Instant,
    update_modal_dismissed: bool,
    update_prog_rx: Option<Receiver<freedom_pc::updater::UpdateProgress>>,
    update_rx: Option<Receiver<std::result::Result<freedom_pc::updater::PreparedUpdate, String>>>,
    pending_update_restart: Option<freedom_pc::updater::PreparedUpdate>,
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

    /// Launcher layout canvas: fixed 1160x720 design units scaled uniformly to the
    /// real window in physical pixels. Drawing and hit-testing use this same scale.
    fn ui_batch(size: [u32; 2]) -> HudBatch {
        let mut batch = HudBatch::new(size);
        let sw = size[0].max(1) as f32;
        let sh = size[1].max(1) as f32;
        let scale = (sw / 1160.0).min(sh / 720.0).clamp(0.4, 4.0);
        batch.scale = scale;
        batch.width = sw / scale;
        batch.height = sh / scale;
        batch
    }

    fn fit_window_size(monitor: Option<(u32, u32, f64)>) -> winit::dpi::LogicalSize<f64> {
        let (mut w, mut h) = (1160.0_f64, 720.0_f64);
        if let Some((mw, mh, factor)) = monitor {
            let logical_w = mw as f64 / factor.max(0.5);
            let logical_h = mh as f64 / factor.max(0.5);
            w = (logical_w - 60.0).clamp(760.0, 1160.0);
            h = (logical_h - 110.0).clamp(520.0, 720.0);
        }
        winit::dpi::LogicalSize::new(w, h)
    }

    fn hardware_ram_gb() -> u64 {
        (freedom_pc::system_total_ram_mb() as f32 / 1024.0).round() as u64
    }

    /// Applies a complete graphics profile tuned for 2 GB, 8 GB or 12 GB+ PCs.
    fn active_gpu_is_integrated(&self) -> bool {
        let name = self.renderer.as_ref().map(|r| r.info.name.clone()).unwrap_or_else(|| {
            freedom_pc::read_gpu_profile(&self.home)
                .get("gpu")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned()
        });
        freedom_pc::gpu_name_is_integrated(&name)
    }

    fn apply_preset_profile(&mut self, requested: &str) {
        let ram_gb = Self::hardware_ram_gb();
        let integrated = self.active_gpu_is_integrated();
        let mode = if requested == "auto" {
            if ram_gb > 0 && ram_gb <= 3 {
                "potato"
            } else if (ram_gb > 0 && ram_gb <= 6) || (integrated && ram_gb > 0 && ram_gb <= 8) {
                "lite"
            } else if ram_gb >= 11 && !integrated {
                "ultra"
            } else {
                "balanced"
            }
        } else {
            requested
        };
        self.cfg.graphics_api = "auto".to_owned();
        let low_ram = freedom_pc::is_low_ram_pc();
        self.cfg.present_mode = if low_ram || integrated {
            "fifo".to_owned()
        } else {
            "auto".to_owned()
        };
        self.cfg.pipeline_cache = true;
        self.cfg.cave_culling = true;
        match mode {
            "potato" => {
                self.cfg.shader_pack = String::new(); // OFF (Vanilla) on weak devices
                self.cfg.shader_tier = 0;
                self.cfg.shader_style = 0;
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                self.cfg.visual_polish = false;
                // Keep 100% sharp native scale; tune FPS cap, RD, and culling instead of blurring.
                self.cfg.render_scale = 100;
                self.cfg.max_fps = 60;
                self.cfg.render_distance = 4;
                self.cfg.simulation_distance = 4;
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.show_corner_minimap = false;
                self.cfg.models_quality = 1;
                self.cfg.show_perf_profiler = false;
            }
            "lite" => {
                // 4-6 GB PCs and iGPUs: OFF (Vanilla), full 100% native scale, FIFO + capped FPS.
                self.cfg.shader_pack = String::new();
                self.cfg.shader_tier = 0;
                self.cfg.shader_style = 0;
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                self.cfg.visual_polish = false;
                self.cfg.render_scale = 100;
                self.cfg.present_mode = "fifo".to_owned();
                self.cfg.max_fps = if low_ram { 60 } else { 120 };
                self.cfg.render_distance = 6;
                self.cfg.simulation_distance = 5;
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.show_corner_minimap = false;
                self.cfg.models_quality = 1;
                self.cfg.show_perf_profiler = false;
            }
            "ultra" => {
                self.cfg.shader_pack = if self.home.join("shaderpacks/golden_hour.hshader").is_file() {
                    "golden_hour.hshader".to_owned()
                } else {
                    String::new()
                };
                self.cfg.shader_tier = 2;
                self.cfg.shader_style = 1;
                self.cfg.waving_world = true;
                self.cfg.bloom = true;
                self.cfg.visual_polish = true;
                self.cfg.render_scale = 100;
                self.cfg.max_fps = 120;
                self.cfg.render_distance = 12;
                self.cfg.simulation_distance = 10;
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.show_corner_minimap = true;
                self.cfg.models_quality = 3;
            }
            _ => {
                self.cfg.shader_pack = String::new(); // OFF default for balanced / iGPU
                self.cfg.shader_tier = 1;
                self.cfg.shader_style = 0;
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                self.cfg.visual_polish = false;
                self.cfg.render_scale = 100;
                self.cfg.max_fps = 120;
                self.cfg.render_distance = 8;
                self.cfg.simulation_distance = 8;
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.show_corner_minimap = true;
                self.cfg.models_quality = 0;
            }
        }
        self.cfg.perf_profile_version = 6;
        self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
        self.cfg.save(&self.home);
        let note = match mode {
            "potato" => "2 GB Lite applied: Vanilla, FIFO 60 FPS, 100% sharp scale, RD 4, culling ON",
            "lite" => "4-6 GB Auto Lite applied: Vanilla, FIFO capped, 100% scale, RD 6, culling ON",
            "ultra" => "12 GB+ Ultra applied: Native Ultra shader, shadows + mirror, RD 12",
            _ => "Balanced applied: Vanilla, 100% scale, RD 8",
        };
        self.show_toast(note, EMERALD);
    }

    fn shader_error(&self) -> Option<String> {
        read_shader_error(&self.home)
    }

    fn refresh_shader_packs(&mut self) {
        self.shader_packs = shader_pack_list::scan(&self.home.join("shaderpacks"));
        self.shader_error_cached = read_shader_error(&self.home);
    }

    fn refresh_content_cache(&mut self) {
        let mut mods: Vec<String> = std::fs::read_dir(self.home.join("horizon-mods"))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let p = e.path();
                        let n = p.file_name()?.to_string_lossy().to_string();
                        let ok = n.ends_with(".hmod")
                            || n.ends_with(".hnmod")
                            || (p.is_dir() && p.join("horizon-mod.toml").is_file());
                        ok.then_some(n)
                    })
                    .collect()
            })
            .unwrap_or_default();
        mods.sort();
        self.cached_mods = mods;
        self.cached_enabled_mods = horizon_client::mod_list::ModList::load(&self.home).enabled;

        let mut packs: Vec<String> = std::fs::read_dir(self.home.join("resourcepacks"))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let p = e.path();
                        let n = p.file_name()?.to_string_lossy().to_string();
                        (n.ends_with(".zip") || p.is_dir()).then_some(n)
                    })
                    .collect()
            })
            .unwrap_or_default();
        packs.sort();
        self.cached_packs = packs;
        self.cached_enabled_packs =
            horizon_client::settings::Settings::load(&self.home.join("options.txt")).resource_packs;
    }

    fn refresh_store_records_cache(&mut self) {
        self.cached_store_records = freedom_pc::store::installed_records(&self.home);
    }

    fn refresh_skins_cache(&mut self) {
        self.cached_skins = skins::list_skins(&self.home, SKIN_GROUPS[self.skin_group]);
        self.cached_skins_group = self.skin_group;
    }

    fn active_shader_meta(&self) -> (&'static str, u32, String) {
        let name = self.cfg.shader_pack.trim();
        if name.is_empty() {
            return ("OFF", TEXT_MUTED, "Vanilla Rendering".to_owned());
        }
        if name == "golden_hour.hshader" {
            return ("HORIZON", ACCENT, "Golden Hour (official Horizon pack)".to_owned());
        }
        if name == "golden_hour_0_2.hshader" {
            return ("HORIZON", ACCENT, "Golden Hour API 0.2 (experimental HDR)".to_owned());
        }
        if name.to_ascii_lowercase().ends_with(".hshader") {
            return ("NATIVE", ACCENT, name.to_owned());
        }
        if let Some(entry) = self.shader_packs.iter().find(|e| e.file == name) {
            return match entry.kind {
                ShaderKind::Classic => ("JAVA .ZIP", SKY, entry.title.clone()),
                ShaderKind::Horizon => ("NATIVE", ACCENT, entry.title.clone()),
            };
        }
        ("JAVA .ZIP", SKY, name.to_owned())
    }

    fn start_install(&mut self, pending_launch: Option<bool>) {
        if self.installing {
            if pending_launch.is_some() {
                self.pending_launch = pending_launch;
            }
            return;
        }
        if !freedom_pc::has_engine_data(&self.home) {
            self.install_error = Some(
                "Bundled engine data is missing. Please extract the full launcher archive.".to_owned(),
            );
            self.show_toast("Missing engine-data.zip in launcher folder", CORAL);
            return;
        }
        let _ = freedom_pc::install_bundled_assets(&self.home, &self.cfg);
        let install_root = freedom_pc::shared_pc_data_root().unwrap_or_else(|| self.home.clone());
        let _ = std::fs::create_dir_all(&install_root);
        let dst_engine = install_root.join("engine-data.zip");
        let src_engine = {
            let local = self.home.join("engine-data.zip");
            if local.is_file() {
                Some(local)
            } else {
                freedom_pc::find_bundled_file("engine-data.zip")
            }
        };
        if let Some(src) = src_engine
            && src != dst_engine
        {
            let src_len = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
            let dst_len = std::fs::metadata(&dst_engine).map(|m| m.len()).unwrap_or(0);
            if src_len > 0 && dst_len != src_len {
                let _ = std::fs::copy(&src, &dst_engine);
            }
        }
        let (tx, rx) = mpsc::channel();
        self.installing = true;
        self.install_rx = Some(rx);
        self.install_stage = "Connecting to Mojang...".to_owned();
        self.install_stage_kind = InstallStage::Metadata;
        self.install_done = 0;
        self.install_total = 0;
        self.install_error = None;
        self.pending_launch = pending_launch;
        self.dirty = true;

        let spawned = std::thread::Builder::new()
            .name("freedom-pc-installer".into())
            .spawn(move || {
                let res =
                    horizon_client::official_install::install_with_progress(&install_root, |p| {
                        let _ = tx.send(InstallEvent::Progress(p));
                    });
                let event = match res {
                    Ok(()) => {
                        let target = install_root
                            .join(".local/horizon-client")
                            .join(horizon_core::VANILLA_VERSION);
                        match freedom_pc::resolve_resources_dir(&target, "") {
                            Some(dir) => InstallEvent::Done(Ok(dir)),
                            None => InstallEvent::Done(Err(
                                freedom_pc::verify_resources_dir(&target)
                                    .err()
                                    .unwrap_or_else(|| "Downloaded game files failed verification".to_owned()),
                            )),
                        }
                    }
                    Err(e) => InstallEvent::Done(Err(e.to_string())),
                };
                let _ = tx.send(event);
            });
        if let Err(e) = spawned {
            self.installing = false;
            self.install_rx = None;
            self.install_error = Some(format!("Could not start downloader: {e}"));
        }
    }

    fn poll_bg(&mut self) -> Option<bool> {
        if self.store.poll() {
            self.dirty = true;
        }
        if self.prev_store_busy && !self.store.busy {
            self.refresh_store_records_cache();
            self.refresh_content_cache();
            self.refresh_shader_packs();
        }
        self.prev_store_busy = self.store.busy;
        let mut auto_launch = None;
        if let Some(rx) = self.install_rx.take() {
            let mut keep = true;
            loop {
                match rx.try_recv() {
                    Ok(InstallEvent::Progress(p)) => {
                        self.install_stage_kind = p.stage;
                        self.install_stage = match p.stage {
                            InstallStage::Download => "Downloading Minecraft 26.3 Lite".to_owned(),
                            other => other.label().to_owned(),
                        };
                        self.install_done = p.done;
                        self.install_total = p.total;
                        self.dirty = true;
                    }
                    Ok(InstallEvent::Done(Ok(dir))) => {
                        self.installing = false;
                        self.install_error = None;
                        self.resources_dir = Some(dir.clone());
                        self.cfg.custom_resources_path = dir.display().to_string();
                        self.cfg.save(&self.home);
                        self.show_toast("Minecraft 26.3 ready! Launching...", EMERALD);
                        auto_launch = self.pending_launch.take();
                        keep = false;
                        break;
                    }
                    Ok(InstallEvent::Done(Err(err))) => {
                        self.installing = false;
                        self.install_error = Some(err);
                        self.show_toast("Download failed — click Retry", CORAL);
                        keep = false;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.installing = false;
                        self.install_error =
                            Some("Download stopped unexpectedly. Please retry.".to_owned());
                        keep = false;
                        break;
                    }
                }
            }
            if keep {
                self.install_rx = Some(rx);
            }
        }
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
                    self.show_toast(format!("Update available: PC v{}", rc.pc_version), SKY);
                }
                self.remote_cfg = Some(rc);
                self.dirty = true;
            }
        }
        while let Ok(msg) = self.skin_rx.try_recv() {
            self.show_toast(msg, EMERALD);
        }
        if let Some(rx) = self.update_prog_rx.take() {
            let mut keep = true;
            loop {
                match rx.try_recv() {
                    Ok(p) => {
                        self.update_msg = Some(p.stage.label().to_owned());
                        self.update_progress = Some(p);
                        self.dirty = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        keep = false;
                        break;
                    }
                }
            }
            if keep {
                self.update_prog_rx = Some(rx);
            }
        }
        if let Some(rx) = self.update_rx.take() {
            match rx.try_recv() {
                Ok(Ok(update)) => {
                    self.update_busy = false;
                    self.update_rx = None;
                    self.update_prog_rx = None;
                    self.update_progress = Some(freedom_pc::updater::UpdateProgress {
                        stage: freedom_pc::updater::UpdateStage::Restarting,
                        downloaded: 1,
                        total: 1,
                    });
                    self.update_visual_pct = 1.0;
                    self.update_msg = Some(format!(
                        "Ready! Restarting into PC v{}...",
                        update.version
                    ));
                    self.pending_update_restart = Some(update);
                    self.dirty = true;
                }
                Ok(Err(e)) => {
                    self.update_busy = false;
                    self.update_rx = None;
                    self.update_prog_rx = None;
                    self.update_progress = None;
                    self.update_started_at = None;
                    self.update_visual_pct = 0.0;
                    self.update_msg = Some(e.clone());
                    self.show_toast(format!("Update failed: {e}"), CORAL);
                    self.dirty = true;
                }
                Err(TryRecvError::Empty) => {
                    self.update_rx = Some(rx);
                }
                Err(TryRecvError::Disconnected) => {
                    self.update_busy = false;
                    self.update_rx = None;
                    self.update_prog_rx = None;
                    self.update_progress = None;
                    self.update_started_at = None;
                    self.update_visual_pct = 0.0;
                    self.update_msg = Some("Update download stopped unexpectedly".to_owned());
                    self.show_toast("Update download stopped unexpectedly", CORAL);
                    self.dirty = true;
                }
            }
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
        auto_launch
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

    #[allow(clippy::too_many_arguments)]
    fn btn(
        &mut self,
        ui: &mut Ui,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        primary: bool,
        icon: Option<Icon>,
        act: ClickAct,
    ) {
        let hovered = hit_rect(ui.cursor, [x, y, w, h]);
        let (fill, ink) = if primary {
            (if hovered { ACCENT_HOVER } else { ACCENT }, ON_ACCENT)
        } else {
            (if hovered { BG_BTN_HOVER } else { BG_BTN }, TEXT)
        };
        if primary && hovered {
            ui.rounded(x - 1.5, y - 1.5, w + 3.0, h + 3.0, 10.0, ACCENT_SOFT);
        }
        ui.rounded(x, y, w, h, 8.0, fill);
        if !primary {
            ui.border(x, y, w, h, 8.0, if hovered { BORDER_STRONG } else { BORDER_SUBTLE });
        }
        let icon_w = if icon.is_some() { 18.0 } else { 0.0 };
        let font_sz = if h >= 40.0 { 12.5 } else { 11.5 };
        let fit = ui.fit_text(Face::SemiBold, font_sz, label, (w - 18.0 - icon_w).max(10.0));
        let tw = ui.measure(Face::SemiBold, font_sz, &fit);
        let content_x = x + (w - (tw + icon_w)) * 0.5;
        if let Some(ic) = icon {
            ui.icon(ic, content_x, y + (h - 14.0) * 0.5, 14.0, ink);
        }
        ui.text(
            Face::SemiBold,
            font_sz,
            content_x + icon_w,
            y + (h - 16.0) * 0.5,
            ink,
            &fit,
        );
        self.hits.push(([x, y, w, h], act));
    }

    #[allow(clippy::too_many_arguments)]
    fn chip(
        &mut self,
        ui: &mut Ui,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        selected: bool,
        act: ClickAct,
    ) {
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
        ui.border(
            x,
            y,
            w,
            h,
            7.0,
            if selected {
                ACCENT
            } else if hovered {
                BORDER_STRONG
            } else {
                BORDER_SUBTLE
            },
        );
        let fit = ui.fit_text(Face::Medium, 11.0, label, w - 10.0);
        let tw = ui.measure(Face::Medium, 11.0, &fit);
        ui.text(Face::Medium, 11.0, x + (w - tw) * 0.5, y + (h - 15.0) * 0.5, ink, &fit);
        self.hits.push(([x, y, w, h], act));
    }

    fn badge(&self, ui: &mut Ui, x: f32, y: f32, text: &str, fg: u32, bg: u32) -> f32 {
        let bw = (ui.measure(Face::SemiBold, 9.0, text) + 14.0).max(36.0);
        ui.rounded(x, y, bw, 18.0, 9.0, bg);
        ui.text(Face::SemiBold, 9.0, x + 7.0, y + 3.0, fg, text);
        bw
    }

    #[allow(clippy::too_many_arguments)]
    fn toggle_row(
        &mut self,
        ui: &mut Ui,
        x: f32,
        y: f32,
        w: f32,
        title: &str,
        desc: &str,
        on: bool,
        act: ClickAct,
    ) {
        let hovered = hit_rect(ui.cursor, [x, y, w, 46.0]);
        ui.rounded(x, y, w, 46.0, 10.0, if hovered { BG_CARD_HOVER } else { BG_CARD });
        ui.border(x, y, w, 46.0, 10.0, if hovered { BORDER_STRONG } else { BORDER_SUBTLE });
        ui.text(Face::Medium, 12.5, x + 15.0, y + 7.0, TEXT, title);
        let d = ui.fit_text(Face::Regular, 10.5, desc, w - 92.0);
        ui.text(Face::Regular, 10.5, x + 15.0, y + 25.0, TEXT_MUTED, &d);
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
        if let Some(msg) = self.block_reason() {
            let is_kill = self.remote_cfg.as_ref().is_some_and(|rc| rc.kill_switch);
            if !is_kill {
                self.draw_update_modal(ui, true);
                return;
            }
            let card_w = (w - 200.0).clamp(440.0, 680.0);
            let card_h = 200.0;
            let cx = (w - card_w) * 0.5;
            let cy = (h - card_h) * 0.5;
            ui.rounded(cx, cy, card_w, card_h, 16.0, BG_CARD);
            ui.border(cx, cy, card_w, card_h, 16.0, CORAL);
            ui.text_centered(Face::SemiBold, 20.0, w * 0.5, cy + 28.0, CORAL, "Freedom SMP Launcher Disabled");
            let body = ui.fit_text(Face::Regular, 12.5, &msg, card_w - 60.0);
            ui.text_centered(Face::Regular, 12.5, w * 0.5, cy + 68.0, TEXT, &body);
            return;
        }

        // Slim anchored sidebar
        let side_w = 208.0f32.min(w * 0.25);
        ui.fill(0.0, 0.0, side_w, h, BG_SIDEBAR);
        ui.fill(side_w - 1.0, 0.0, 1.0, h, BORDER_SUBTLE);

        // Brand crest with soft aurora ring
        ui.rounded(10.0, 10.0, 46.0, 46.0, 13.0, ACCENT_SOFT);
        ui.rounded(13.0, 13.0, 40.0, 40.0, 11.0, BG_CARD);
        ui.border(13.0, 13.0, 40.0, 40.0, 11.0, ACCENT_BORDER);
        ui.text_centered(Face::SemiBold, 18.0, 33.0, 22.0, ACCENT, "F");
        ui.text(Face::SemiBold, 13.5, 64.0, 14.0, TEXT, "FREEDOM");
        ui.text(Face::Medium, 8.5, 64.0, 33.0, ACCENT, "SMP LAUNCHER");
        self.badge(ui, 64.0, 46.0, &format!("v{LAUNCHER_VERSION}"), TEXT_SEC, BG_CARD);

        // Navigation rail
        ui.text(Face::SemiBold, 8.5, 18.0, 78.0, TEXT_MUTED, "NAVIGATION");
        ui.fill(18.0, 91.0, side_w - 36.0, 1.0, BORDER_SUBTLE);
        let mut ny = 101.0;
        for pg in NavPage::ALL {
            let active = self.page == pg;
            let rect = [12.0, ny, side_w - 24.0, 36.0];
            let hov = hit_rect(ui.cursor, rect);
            if active {
                ui.rounded(rect[0], rect[1], rect[2], rect[3], 10.0, BG_CARD_SEL);
                ui.border(rect[0], rect[1], rect[2], rect[3], 10.0, ACCENT_BORDER);
                ui.rounded(rect[0], rect[1] + 8.0, 3.0, 20.0, 1.5, ACCENT);
            } else if hov {
                ui.rounded(rect[0], rect[1], rect[2], rect[3], 10.0, BG_CARD);
            }
            let ic_col = if active { ACCENT } else { TEXT_MUTED };
            ui.icon(pg.icon(), rect[0] + 12.0, rect[1] + 10.0, 15.0, ic_col);
            ui.text(
                Face::Medium,
                12.0,
                rect[0] + 34.0,
                rect[1] + 9.0,
                if active { TEXT } else { TEXT_SEC },
                pg.label(),
            );
            if pg == NavPage::Updates
                && self.remote_cfg.as_ref().is_some_and(|c| c.update_available)
            {
                ui.rounded(rect[0] + rect[2] - 16.0, rect[1] + 14.0, 8.0, 8.0, 4.0, EMERALD);
            }
            self.hits.push((rect, ClickAct::Nav(pg)));
            ny += 38.0;
        }

        // Server endpoint pill
        let server_dot = match &self.status {
            Some(s) if s.online => EMERALD,
            Some(_) => CORAL,
            None => ACCENT,
        };
        let addr = format!("{}:{}", self.cfg.server_host, self.cfg.server_port);
        ui.rounded(12.0, h - 154.0, side_w - 24.0, 28.0, 8.0, BG_CARD);
        ui.border(12.0, h - 154.0, side_w - 24.0, 28.0, 8.0, BORDER_SUBTLE);
        ui.rounded(22.0, h - 144.0, 7.0, 7.0, 3.5, server_dot);
        let afit = ui.fit_text(Face::Mono, 9.0, &addr, side_w - 50.0);
        ui.text(Face::Mono, 9.0, 34.0, h - 146.0, TEXT_SEC, &afit);

        // Bottom device RAM profile badge
        let total_mb = freedom_pc::system_total_ram_mb();
        let low_ram = total_mb > 0 && total_mb <= 5120;
        let ram_gb = (total_mb as f32 / 1024.0).round() as u64;
        let profile_txt = if ram_gb > 0 {
            if low_ram {
                format!("~{ram_gb} GB • Fast Mode")
            } else {
                format!("~{ram_gb} GB • Balanced")
            }
        } else {
            "Auto-Tuned Profile".to_owned()
        };
        ui.rounded(12.0, h - 118.0, side_w - 24.0, 28.0, 7.0, BG_CARD);
        ui.border(12.0, h - 118.0, side_w - 24.0, 28.0, 7.0, BORDER_SUBTLE);
        ui.rounded(22.0, h - 108.0, 7.0, 7.0, 3.5, if low_ram { ACCENT } else { EMERALD });
        let pfit = ui.fit_text(Face::Mono, 9.5, &profile_txt, side_w - 50.0);
        ui.text(Face::Mono, 9.5, 34.0, h - 110.0, TEXT_SEC, &pfit);

        self.btn(
            ui,
            12.0,
            h - 82.0,
            side_w - 24.0,
            31.0,
            "Open Folder",
            false,
            Some(Icon::Folder),
            ClickAct::OpenGameDir,
        );
        self.btn(
            ui,
            12.0,
            h - 44.0,
            side_w - 24.0,
            31.0,
            if self.fullscreen {
                "Windowed (F11)"
            } else {
                "Fullscreen (F11)"
            },
            false,
            None,
            ClickAct::ToggleFullscreen,
        );

        // Main content viewport (clipped cleanly beneath header bar with M3 stagger transition)
        let cx = side_w;
        let cw = w - side_w;
        let content_x = cx + 22.0;
        let content_y = 74.0 - self.scroll;
        let content_w = cw - 44.0;
        let page_t = (self.page_changed_at.elapsed().as_secs_f32() / 0.26).clamp(0.0, 1.0);
        ui.set_stagger_transition(page_t, content_x, 58.0);
        ui.clipped([cx, 58.0, cw, (h - 58.0).max(0.0)], |ui| {
            match self.page {
                NavPage::Home => self.draw_home(ui, content_x, content_y, content_w),
                NavPage::Shaders => self.draw_shaders(ui, content_x, content_y, content_w),
                NavPage::Mods => self.draw_mods(ui, content_x, content_y, content_w),
                NavPage::Store => self.draw_store(ui, content_x, content_y, content_w),
                NavPage::Instances => self.draw_instances(ui, content_x, content_y, content_w),
                NavPage::Skins => self.draw_skins(ui, content_x, content_y, content_w),
                NavPage::Graphics => self.draw_graphics(ui, content_x, content_y, content_w),
                NavPage::Voice => self.draw_voice(ui, content_x, content_y, content_w),
                NavPage::Updates => self.draw_updates(ui, content_x, content_y, content_w),
            }
        });
        ui.set_stagger_transition(1.0, 0.0, 0.0);
        // Drop clickable hit regions outside the visible content viewport or sidebar.
        self.hits.retain(|(r, _)| {
            if r[0] + r[2] <= cx + 0.5 {
                r[1] >= 0.0 && r[1] < h
            } else {
                r[0] >= cx && r[1] >= 58.0 && r[1] < h - 4.0
            }
        });

        // Crisp top header bar with page icon tile
        ui.fill(cx, 0.0, cw, 58.0, BG_HEADER);
        ui.fill(cx, 57.0, cw, 1.0, BORDER_SUBTLE);
        ui.rounded(cx + 18.0, 13.0, 32.0, 32.0, 9.0, BG_CARD);
        ui.border(cx + 18.0, 13.0, 32.0, 32.0, 9.0, BORDER_SUBTLE);
        ui.icon(self.page.icon(), cx + 27.0, 22.0, 14.0, ACCENT);
        ui.text(Face::SemiBold, 16.5, cx + 62.0, 10.0, TEXT, self.page.label());
        let sub = ui.fit_text(Face::Regular, 10.5, self.page.subtitle(), (cw - 430.0).max(80.0));
        ui.text(Face::Regular, 10.5, cx + 62.0, 33.0, TEXT_MUTED, &sub);

        let (st_col, st_txt) = match &self.status {
            Some(s) if s.online => (
                EMERALD,
                if s.ping_ms >= 0 {
                    format!("{} / {} online • {} ms", s.players_online, s.max_players, s.ping_ms)
                } else {
                    format!("{} / {} online • -- ms", s.players_online, s.max_players)
                },
            ),
            Some(_) => (CORAL, "Server offline".to_owned()),
            None => (TEXT_MUTED, "Checking server...".to_owned()),
        };
        let pill_w = 188.0;
        let px = cx + cw - pill_w - 150.0;
        if px > cx + 210.0 {
            ui.rounded(px, 15.0, pill_w, 28.0, 14.0, BG_CARD);
            ui.border(px, 15.0, pill_w, 28.0, 14.0, BORDER_SUBTLE);
            ui.rounded(px + 11.0, 25.0, 8.0, 8.0, 4.0, st_col);
            let fit = ui.fit_text(Face::Medium, 10.5, &st_txt, pill_w - 30.0);
            ui.text(Face::Medium, 10.5, px + 25.0, 21.0, TEXT, &fit);
        }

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

        // Auto-show floating Update Modal on Home/Launch when an update is available
        // (and not dismissed this session) or while an update is actively downloading.
        let show_optional_modal = !self.update_modal_dismissed
            && self.remote_cfg.as_ref().is_some_and(|rc| rc.update_available)
            && (self.page != NavPage::Updates
                || self.update_busy
                || self.update_progress.is_some());
        if show_optional_modal {
            self.hits.clear();
            self.draw_update_modal(ui, false);
        }

        // Toast pill
        if let Some((msg, col, until)) = &self.toast {
            if Instant::now() < *until {
                let tw = (ui.measure(Face::Medium, 11.5, msg) + 34.0).min(cw - 40.0);
                let tx = cx + (cw - tw) * 0.5;
                let ty = h - 46.0;
                ui.rounded(tx, ty, tw, 32.0, 16.0, color::hex(0x0D1422, 245));
                ui.border(tx, ty, tw, 32.0, 16.0, *col);
                let fit = ui.fit_text(Face::Medium, 11.5, msg, tw - 20.0);
                ui.text_centered(Face::Medium, 11.5, tx + tw * 0.5, ty + 8.0, TEXT, &fit);
            } else {
                self.toast = None;
            }
        }
    }

    fn draw_hero_art(&self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
        // Soft elevation drop shadow beneath the hero banner
        ui.rounded(x + 2.0, y + 6.0, w - 4.0, h, 16.0, color::hex(0x000000, 120));
        // Twilight sky + subtle aurora + glowing sun corona clipped to the banner frame
        ui.clipped([x, y, w, h], |ui| {
            ui.fill_gradient(
                x,
                y,
                w,
                h,
                GradientDirection::Vertical,
                color::hex(0x050D1A, 255),
                color::hex(0x101B2E, 255),
                Some((0.54, color::hex(0x0C2233, 255))),
                28,
            );
            // Diagonal ambient aurora veil (teal -> blue glow)
            for (fx, fy, rw, rh, col) in [
                (0.40, -0.08, 0.36, 0.44, color::hex(0x2DD4BF, 22)),
                (0.55, 0.04, 0.30, 0.38, color::hex(0x60A5FA, 20)),
                (0.66, 0.16, 0.38, 0.56, color::hex(0x0EA5E9, 18)),
            ] {
                let rad = (h * rh * 0.5).max(20.0);
                ui.rounded(x + w * fx, y + h * fy, w * rw, h * rh, rad, col);
            }
            // Crisp deterministic star field across the upper twilight sky
            const STARS: [(f32, f32, f32, u8); 18] = [
                (0.48, 0.14, 1.5, 110), (0.53, 0.08, 2.0, 155), (0.59, 0.21, 1.5, 120),
                (0.65, 0.11, 2.0, 175), (0.71, 0.19, 1.5, 130), (0.77, 0.09, 2.5, 195),
                (0.83, 0.16, 1.5, 120), (0.89, 0.07, 2.0, 180), (0.94, 0.22, 1.5, 115),
                (0.62, 0.28, 1.5, 95),  (0.74, 0.30, 2.0, 135), (0.87, 0.29, 1.5, 110),
                (0.44, 0.22, 1.5, 85),  (0.38, 0.10, 1.5, 75),  (0.96, 0.12, 2.0, 150),
                (0.69, 0.06, 1.5, 100), (0.81, 0.24, 1.5, 95),  (0.57, 0.13, 1.5, 90),
            ];
            for (fx, fy, sz, alpha) in STARS {
                ui.rounded(x + w * fx, y + h * fy, sz, sz, sz * 0.5, color::hex(0xF8FAFC, alpha));
            }
            // Layered radiant sunset corona behind stylized voxel peaks
            let sun_x = x + w * 0.78;
            let sun_y = y + h * 0.58;
            for (r, col) in [
                (136.0, color::hex(0x2DD4BF, 14)),
                (96.0, color::hex(0x2DD4BF, 30)),
                (64.0, color::hex(0x5EEAD4, 58)),
                (40.0, color::hex(0xA7F3EB, 118)),
                (26.0, color::hex(0xD5FAF4, 220)),
            ] {
                ui.rounded(sun_x - r, sun_y - r, r * 2.0, r * 2.0, r, col);
            }
            // Floating sky-island voxel silhouette
            let ix = x + w * 0.58;
            let iy = y + h * 0.34;
            ui.rounded(ix, iy, 54.0, 8.0, 2.0, color::hex(0x1E3A3A, 220));
            ui.fill(ix + 6.0, iy + 8.0, 42.0, 7.0, color::hex(0x182236, 220));
            ui.fill(ix + 16.0, iy + 15.0, 22.0, 6.0, color::hex(0x11192A, 210));
            ui.fill(ix + 24.0, iy - 12.0, 4.0, 12.0, color::hex(0x1F2937, 220));
            ui.rounded(ix + 16.0, iy - 22.0, 20.0, 12.0, 3.0, color::hex(0x0E3A32, 225));
            // Far voxel mountain ridge with subtle aurora rim light
            let far_col = color::hex(0x101D30, 255);
            for (fx, fw, fh) in [
                (0.49, 0.10, 0.30), (0.58, 0.11, 0.44), (0.67, 0.09, 0.35),
                (0.75, 0.12, 0.48), (0.85, 0.09, 0.39), (0.92, 0.10, 0.32),
            ] {
                let bx = x + w * fx;
                let bh = h * fh;
                let by = y + h - bh;
                ui.fill(bx, by, w * fw, bh, far_col);
                ui.fill(bx, by, w * fw, 2.0, color::hex(0x5EEAD4, 60));
            }
            // Atmospheric mist band between far and near ridges
            ui.fill_gradient(
                x + w * 0.42,
                y + h * 0.62,
                w * 0.60,
                h * 0.38,
                GradientDirection::Vertical,
                color::hex(0x2DD4BF, 0),
                color::hex(0x2DD4BF, 24),
                None,
                10,
            );
            // Near obsidian foreground blocks
            let near_col = color::hex(0x060C16, 255);
            for (fx, fw, fh) in [
                (0.44, 0.09, 0.15), (0.52, 0.12, 0.24), (0.63, 0.10, 0.19),
                (0.72, 0.09, 0.27), (0.80, 0.13, 0.22), (0.91, 0.11, 0.28),
            ] {
                let bx = x + w * fx;
                let bh = h * fh;
                ui.fill(bx, y + h - bh, w * fw, bh, near_col);
            }
            // Left readability shade + aurora hairline rim
            ui.fill_gradient(
                x,
                y,
                w * 0.64,
                h,
                GradientDirection::Horizontal,
                color::hex(0x05080F, 226),
                color::hex(0x05080F, 0),
                None,
                16,
            );
            ui.fill(x, y + h - 2.5, w, 2.5, color::hex(0x2DD4BF, 82));
        });
        ui.stroke_rounded(x, y, w, h, 14.0, 1.0, BORDER_STRONG);
    }

    fn draw_home(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let hero_h = 196.0;
        self.draw_hero_art(ui, x, y, w, hero_h);

        // Top badge pill inside Hero
        let bw = self.badge(ui, x + 24.0, y + 20.0, "FREEDOM SMP  •  MINECRAFT 26.3", ACCENT, color::hex(0x07131C, 220));
        let _ = bw;

        // 1-Click Smoothness / Performance Mode switcher pill (top-right inside Hero)
        if w >= 660.0 {
            let is_max_fps = self.cfg.shader_pack.is_empty() && self.cfg.present_mode == "immediate";
            let is_smooth = self.cfg.shader_pack.is_empty()
                && self.cfg.present_mode == "fifo";
            let is_ultra = self.cfg.shader_pack == "golden_hour.hshader";
            let pw = 258.0;
            let px = x + w - pw - 20.0;
            let py = y + 18.0;
            ui.rounded(px, py, pw, 30.0, 15.0, color::hex(0x080D16, 220));
            ui.border(px, py, pw, 30.0, 15.0, BORDER_STRONG);
            let modes = [
                ("SMOOTH", is_smooth, ClickAct::ApplyIgpuPreset),
                ("MAX FPS", is_max_fps, ClickAct::ApplyMaxFpsPreset),
                ("SHADERS", is_ultra, ClickAct::SetShaderPack("golden_hour.hshader".to_owned())),
            ];
            for (idx, (lbl, active, act)) in modes.into_iter().enumerate() {
                let mx = px + 3.0 + idx as f32 * 84.0;
                if active {
                    ui.rounded(mx, py + 3.0, 82.0, 24.0, 12.0, ACCENT);
                }
                ui.text_centered(
                    Face::SemiBold,
                    9.0,
                    mx + 41.0,
                    py + 9.0,
                    if active { ON_ACCENT } else { TEXT_SEC },
                    lbl,
                );
                self.hits.push(([mx, py + 3.0, 82.0, 24.0], act));
            }
        }

        ui.text(Face::SemiBold, 30.0, x + 24.0, y + 46.0, TEXT, "Freedom SMP");
        ui.rounded(x + 24.0, y + 86.0, 38.0, 2.5, 1.25, ACCENT);
        ui.text(
            Face::Regular,
            11.5,
            x + 24.0,
            y + 94.0,
            TEXT_SEC,
            "Native Desktop Client  •  Shaders  •  Mods  •  3D Voice",
        );

        // Action area: M3 Expressive wavy live downloader bar OR Error retry OR 1-Click Play
        let ay = y + 118.0;
        if self.installing {
            let bar_w = (w - 48.0).max(200.0);
            let frac = if self.install_total > 0 {
                (self.install_done as f32 / self.install_total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ui.rounded(x + 24.0, ay, bar_w, 56.0, 12.0, color::hex(0x080D16, 232));
            ui.border(x + 24.0, ay, bar_w, 56.0, 12.0, ACCENT_BORDER);
            let stage_fit = ui.fit_text(Face::SemiBold, 11.5, &self.install_stage, bar_w - 170.0);
            ui.text(Face::SemiBold, 11.5, x + 38.0, ay + 9.0, TEXT, &stage_fit);
            let stats = if self.install_total > 0 {
                if self.install_stage_kind == InstallStage::Download {
                    format!(
                        "{:.1} / {:.1} MB  ({:.0}%)",
                        self.install_done as f32 / 1_048_576.0,
                        self.install_total as f32 / 1_048_576.0,
                        frac * 100.0
                    )
                } else {
                    format!(
                        "{} / {} files  ({:.0}%)",
                        fmt_commas(self.install_done),
                        fmt_commas(self.install_total),
                        frac * 100.0
                    )
                }
            } else {
                "Please wait...".to_owned()
            };
            let st_w = ui.measure(Face::Mono, 10.5, &stats);
            ui.text(Face::Mono, 10.5, x + 24.0 + bar_w - st_w - 14.0, ay + 10.0, ACCENT, &stats);

            let tr_x = x + 38.0;
            let tr_y = ay + 34.0;
            let tr_w = bar_w - 28.0;
            let phase = (self.started.elapsed().as_secs_f32() * 0.9).fract();
            if self.install_total > 0 {
                ui.m3_wavy_progress(tr_x, tr_y, tr_w, 10.0, frac, phase, false);
            } else {
                ui.rounded(tr_x, tr_y, tr_w, 10.0, 5.0, BG_BTN);
                let seg_w = (tr_w * 0.28).max(40.0);
                let t = (self.started.elapsed().as_secs_f32() * 1.1).fract();
                ui.rounded(tr_x + (tr_w - seg_w) * t, tr_y, seg_w, 10.0, 5.0, ACCENT);
            }
        } else if let Some(err) = self.install_error.clone() {
            self.btn(
                ui,
                x + 24.0,
                ay,
                192.0,
                42.0,
                "RETRY DOWNLOAD",
                true,
                Some(Icon::Play),
                ClickAct::RetryInstall,
            );
            self.btn(
                ui,
                x + 228.0,
                ay,
                148.0,
                42.0,
                "Select Folder",
                false,
                Some(Icon::Folder),
                ClickAct::BrowseResources,
            );
            let efit = ui.fit_text(Face::Regular, 10.5, &err, w - 48.0);
            ui.text(Face::Regular, 10.5, x + 24.0, ay + 48.0, CORAL, &efit);
        } else {
            let ready = self.resources_dir.is_some();
            let play_label = if let Some(at) = self.auto_join_at {
                let secs = at.saturating_duration_since(Instant::now()).as_secs() + 1;
                format!("JOINING IN {secs}s...")
            } else if ready {
                "PLAY FREEDOM SMP".to_owned()
            } else {
                "DOWNLOAD & PLAY".to_owned()
            };
            self.btn(
                ui,
                x + 24.0,
                ay,
                226.0,
                44.0,
                &play_label,
                true,
                Some(Icon::Play),
                ClickAct::PlaySmp,
            );
            self.btn(
                ui,
                x + 262.0,
                ay,
                130.0,
                44.0,
                "Title Menu",
                false,
                None,
                ClickAct::LaunchMenu,
            );
            if self.auto_join_at.is_some() {
                self.btn(ui, x + 404.0, ay, 88.0, 44.0, "Cancel", false, None, ClickAct::CancelAutoJoin);
            }

            // Auto-Join toggle pill on right side of hero banner
            let aj_x = x + w - 196.0;
            let aj_fits = if self.auto_join_at.is_some() {
                aj_x > x + 506.0
            } else {
                aj_x > x + 406.0
            };
            if aj_fits {
                ui.rounded(aj_x, ay + 2.0, 172.0, 40.0, 9.0, color::hex(0x080D16, 210));
                ui.border(aj_x, ay + 2.0, 172.0, 40.0, 9.0, BORDER_SUBTLE);
                ui.text(Face::Medium, 11.0, aj_x + 12.0, ay + 14.0, TEXT, "Auto-Join SMP");
                let sw_x = aj_x + 118.0;
                ui.rounded(sw_x, ay + 11.0, 42.0, 22.0, 11.0, if self.cfg.auto_join_smp { EMERALD } else { BG_BTN });
                ui.rounded(
                    if self.cfg.auto_join_smp { sw_x + 22.0 } else { sw_x + 3.0 },
                    ay + 14.0,
                    16.0,
                    16.0,
                    8.0,
                    TEXT,
                );
                self.hits.push(([aj_x, ay + 2.0, 172.0, 40.0], ClickAct::ToggleAutoJoin));
            }

            if !ready {
                ui.text(
                    Face::Regular,
                    10.5,
                    x + 24.0,
                    ay + 50.0,
                    TEXT_SEC,
                    "One-click official Mojang download (< 90 MB) • No Java or extra launcher needed",
                );
            }
        }

        // 3-Card Dashboard Row
        let r1y = y + hero_h + 14.0;
        let card_h = 116.0;
        let gap = 14.0;
        let cw3 = (w - gap * 2.0) / 3.0;

        // Card 1: Player & Skin
        ui.rounded(x, r1y, cw3, card_h, 11.0, BG_CARD);
        ui.border(x, r1y, cw3, card_h, 11.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 12.0, x + 14.0, r1y + 11.0, TEXT, "Player & Skin");
        if let Some(head) = self.faces.get(&self.home, &self.cfg.skin_id) {
            skins::draw_head(ui, x + 14.0, r1y + 39.0, 52.0, &head);
        } else {
            ui.rounded(x + 14.0, r1y + 39.0, 52.0, 52.0, 8.0, BG_BTN);
        }
        self.hits.push(([x + 14.0, r1y + 39.0, 52.0, 52.0], ClickAct::Nav(NavPage::Skins)));
        let ubox = [x + 76.0, r1y + 41.0, cw3 - 90.0, 30.0];
        let u_active = self.focus == EditField::Username;
        ui.rounded(ubox[0], ubox[1], ubox[2], ubox[3], 6.0, BG_INPUT);
        ui.border(ubox[0], ubox[1], ubox[2], ubox[3], 6.0, if u_active { ACCENT } else { BORDER_SUBTLE });
        let utext = if u_active { format!("{}|", self.cfg.username) } else { self.cfg.username.clone() };
        let ufit = ui.fit_text(Face::Medium, 11.5, &utext, ubox[2] - 14.0);
        ui.text(Face::Medium, 11.5, ubox[0] + 8.0, ubox[1] + 7.0, TEXT, &ufit);
        self.hits.push((ubox, ClickAct::FocusField(EditField::Username)));
        let skin_meta = format!("{} • {}", self.cfg.skin_id.trim_end_matches(".png"), self.cfg.skin_model);
        let sm_fit = ui.fit_text(Face::Regular, 10.0, &skin_meta, cw3 - 90.0);
        ui.text(Face::Regular, 10.0, x + 76.0, r1y + 79.0, TEXT_MUTED, &sm_fit);

        // Card 2: Active Shader
        let sx = x + cw3 + gap;
        let (skind, scol, sname) = self.active_shader_meta();
        ui.rounded(sx, r1y, cw3, card_h, 11.0, BG_CARD);
        ui.border(sx, r1y, cw3, card_h, 11.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 12.0, sx + 14.0, r1y + 11.0, TEXT, "Active Shader");
        self.badge(ui, sx + 14.0, r1y + 37.0, skind, scol, if scol == SKY { SKY_SOFT } else if scol == ACCENT { ACCENT_SOFT } else { BG_BTN });
        let sfit = ui.fit_text(Face::Medium, 11.5, &sname, cw3 - 28.0);
        ui.text(Face::Medium, 11.5, sx + 14.0, r1y + 60.0, TEXT, &sfit);
        self.btn(ui, sx + 14.0, r1y + 82.0, (cw3 - 28.0).min(132.0), 24.0, "Configure Shaders", false, None, ClickAct::Nav(NavPage::Shaders));

        // Card 3: Game Files
        let gx = x + (cw3 + gap) * 2.0;
        let res_ready = self.resources_dir.is_some();
        ui.rounded(gx, r1y, cw3, card_h, 11.0, BG_CARD);
        ui.border(gx, r1y, cw3, card_h, 11.0, if res_ready { BORDER_SUBTLE } else { ACCENT_BORDER });
        ui.text(Face::SemiBold, 12.0, gx + 14.0, r1y + 11.0, TEXT, "Game Files");
        if self.focus == EditField::ResourcesPath {
            let pbox = [gx + 14.0, r1y + 36.0, cw3 - 28.0, 26.0];
            ui.rounded(pbox[0], pbox[1], pbox[2], pbox[3], 5.0, BG_INPUT);
            ui.border(pbox[0], pbox[1], pbox[2], pbox[3], 5.0, ACCENT);
            let ptxt = ui.fit_text(Face::Mono, 9.5, &format!("{}|", self.cfg.custom_resources_path), pbox[2] - 10.0);
            ui.text(Face::Mono, 9.5, pbox[0] + 6.0, pbox[1] + 6.0, TEXT, &ptxt);
            ui.text(Face::Regular, 9.0, gx + 14.0, r1y + 66.0, TEXT_MUTED, "Ctrl+V to paste, then Enter");
            self.btn(ui, gx + 14.0, r1y + 82.0, 108.0, 24.0, "Select Folder", false, None, ClickAct::BrowseResources);
        } else {
            if res_ready {
                self.badge(ui, gx + 14.0, r1y + 37.0, "VERIFIED • READY", EMERALD, EMERALD_SOFT);
            } else {
                self.badge(ui, gx + 14.0, r1y + 37.0, "AUTO-DOWNLOAD READY", ACCENT, ACCENT_SOFT);
            }
            let rmsg = match &self.resources_dir {
                Some(p) => p.display().to_string(),
                None => "Minecraft 26.3 Lite (~90 MB)".to_owned(),
            };
            let rfit = ui.fit_text(Face::Mono, 9.5, &rmsg, cw3 - 28.0);
            ui.text(Face::Mono, 9.5, gx + 14.0, r1y + 61.0, TEXT_SEC, &rfit);
            let half_b = (cw3 - 36.0) * 0.5;
            self.btn(ui, gx + 14.0, r1y + 82.0, half_b, 24.0, if res_ready { "Change Folder" } else { "Select Folder" }, false, None, ClickAct::BrowseResources);
            self.btn(ui, gx + 22.0 + half_b, r1y + 82.0, half_b, 24.0, "Paste Path", false, None, ClickAct::FocusField(EditField::ResourcesPath));
        }

        // Optional crash alert strip
        let mut r2y = r1y + card_h + 14.0;
        if let Some((cname, _)) = &self.last_crash {
            ui.rounded(x, r2y, w, 36.0, 9.0, CORAL_BG);
            ui.border(x, r2y, w, 36.0, 9.0, CORAL);
            let cf = ui.fit_text(
                Face::Medium,
                11.0,
                &format!("Last crash captured ({cname}) — uploaded to Freedom Hub when online"),
                w - 176.0,
            );
            ui.text(Face::Medium, 11.0, x + 14.0, r2y + 10.0, TEXT, &cf);
            self.btn(ui, x + w - 150.0, r2y + 5.0, 138.0, 26.0, "Copy Crash Log", false, Some(Icon::Copy), ClickAct::CopyLastCrash);
            r2y += 46.0;
        }

        // Compact What's New + Keycap shortcut bar
        ui.rounded(x, r2y, w, 212.0, 11.0, BG_CARD);
        ui.border(x, r2y, w, 212.0, 11.0, BORDER_SUBTLE);
        ui.text(
            Face::SemiBold,
            13.0,
            x + 18.0,
            r2y + 13.0,
            TEXT,
            &format!("What's New in PC Edition v{LAUNCHER_VERSION}"),
        );
        let mut cy = r2y + 39.0;
        for line in PC_CHANGELOG {
            ui.rounded(x + 18.0, cy + 5.0, 5.0, 5.0, 2.5, ACCENT);
            let f = ui.fit_text(Face::Regular, 11.0, line, w - 48.0);
            ui.text(Face::Regular, 11.0, x + 30.0, cy, TEXT_SEC, &f);
            cy += 20.0;
        }
        // Keycap strip
        let mut kx = x + 18.0;
        let ky = r2y + 168.0;
        for (key, desc) in [
            ("R-Shift / F8", "Hub"),
            ("N", "Map"),
            ("V", "Voice"),
            ("M", "Mute"),
            ("F11", "Fullscreen"),
        ] {
            let kw = ui.measure(Face::Mono, 10.0, key) + 14.0;
            let dw = ui.measure(Face::Regular, 10.5, desc) + 14.0;
            if kx + kw + dw > x + w - 14.0 {
                break;
            }
            ui.rounded(kx, ky, kw, 26.0, 6.0, BG_INPUT);
            ui.border(kx, ky, kw, 26.0, 6.0, BORDER_STRONG);
            ui.text(Face::Mono, 10.0, kx + 7.0, ky + 6.0, SKY, key);
            ui.text(Face::Regular, 10.5, kx + kw + 5.0, ky + 6.0, TEXT_SEC, desc);
            kx += kw + dw + 10.0;
        }
    }

    fn draw_shaders(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let active_pack = self.cfg.shader_pack.clone();
        let golden_active = active_pack == "golden_hour.hshader";
        ui.rounded(x, y, w, 112.0, 12.0, if golden_active { BG_CARD_SEL } else { BG_CARD });
        ui.border(x, y, w, 112.0, 12.0, if golden_active { ACCENT_BORDER } else { BORDER_SUBTLE });
        ui.text(Face::SemiBold, 16.0, x + 18.0, y + 14.0, TEXT, "Horizon Shader Packs");
        self.badge(ui, x + 226.0, y + 16.0, "REAL WGSL", ACCENT, ACCENT_SOFT);
        ui.text(Face::Mono, 10.0, x + 18.0, y + 39.0, EMERALD, &self.shader_check_text);
        self.btn(
            ui,
            x + w - 278.0,
            y + 16.0,
            128.0,
            32.0,
            if golden_active { "Active" } else { "Golden Hour" },
            golden_active,
            None,
            ClickAct::SetShaderPack("golden_hour.hshader".to_owned()),
        );
        self.btn(
            ui,
            x + w - 138.0,
            y + 16.0,
            120.0,
            32.0,
            "OFF (Vanilla)",
            active_pack.is_empty(),
            None,
            ClickAct::SetShaderPack(String::new()),
        );
        ui.text(
            Face::Regular,
            10.5,
            x + 18.0,
            y + 70.0,
            TEXT_MUTED,
            "Off (Vanilla) is the clean default for low-end GPUs and iGPUs. Real Horizon packs and Modrinth/Iris .zip packs work from Installed Shader Packs below.",
        );
        let mut ry = y + 128.0;
        if let Some(err) = self.shader_error_cached.clone() {
            ui.rounded(x, ry, w, 58.0, 10.0, CORAL_BG);
            ui.border(x, ry, w, 58.0, 10.0, CORAL);
            ui.text(Face::SemiBold, 11.0, x + 14.0, ry + 8.0, CORAL, "Last shader error (pack fell back to vanilla)");
            let l1 = ui.fit_text(Face::Mono, 10.0, &err, w - 28.0);
            ui.text(Face::Mono, 10.0, x + 14.0, ry + 27.0, TEXT_SEC, &l1);
            ry += 68.0;
        }
        ui.text(Face::SemiBold, 14.5, x, ry + 2.0, TEXT, "Installed Shader Packs");
        if w >= 680.0 {
            self.badge(ui, x + 184.0, ry + 4.0, "NATIVE + JAVA .ZIP", SKY, SKY_SOFT);
        }
        self.btn(ui, x + w - 384.0, ry, 188.0, 32.0, "Import (.zip / .hshader)", true, Some(Icon::Plus), ClickAct::ImportShader);
        self.btn(ui, x + w - 186.0, ry, 112.0, 32.0, "Open Folder", false, Some(Icon::Folder), ClickAct::OpenShaderDir);
        self.btn(ui, x + w - 64.0, ry, 64.0, 32.0, "Refresh", false, None, ClickAct::RefreshShaders);
        ry += 38.0;
        ui.text(
            Face::Regular,
            10.5,
            x,
            ry,
            TEXT_MUTED,
            "Supports real Horizon .hshader packs and Iris / OptiFine .zip packs (BSL, Complementary, MakeUp) — drag & drop onto this window.",
        );
        ry += 22.0;
        let packs = self.shader_packs.clone();
        if packs.is_empty() {
            ui.rounded(x, ry, w, 64.0, 10.0, BG_CARD);
            ui.border(x, ry, w, 64.0, 10.0, BORDER_SUBTLE);
            ui.text_centered(
                Face::Regular,
                11.5,
                x + w * 0.5,
                ry + 23.0,
                TEXT_SEC,
                "No shader packs found in shaderpacks/. Click \"Import (.zip / .hshader)\" or drag a pack here.",
            );
            return;
        }
        let cols = 2usize;
        let gap = 12.0;
        let card_w = (w - gap) / cols as f32;
        for row in packs.chunks(cols) {
            for (c, entry) in row.iter().enumerate() {
                let cx = x + c as f32 * (card_w + gap);
                let active = self.cfg.shader_pack == entry.file;
                let hov = hit_rect(ui.cursor, [cx, ry, card_w, 60.0]);
                ui.rounded(cx, ry, card_w, 60.0, 10.0, if active { BG_CARD_SEL } else if hov { BG_CARD_HOVER } else { BG_CARD });
                ui.border(cx, ry, card_w, 60.0, 10.0, if active { ACCENT_BORDER } else { BORDER_SUBTLE });
                ui.text(Face::SemiBold, 12.0, cx + 12.0, ry + 10.0, TEXT, &ui.fit_text(Face::SemiBold, 12.0, &entry.title, card_w - 92.0));
                let kind = if entry.kind == shader_pack_list::Kind::Classic { "Java .zip" } else { "Horizon WGSL" };
                ui.text(Face::Regular, 9.5, cx + 12.0, ry + 32.0, TEXT_MUTED, kind);
                if active {
                    self.badge(ui, cx + card_w - 66.0, ry + 10.0, "ON", EMERALD, EMERALD_SOFT);
                }
                self.hits.push(([cx, ry, card_w, 60.0], ClickAct::SetShaderPack(entry.file.clone())));
            }
            ry += 70.0;
        }
    }

    fn draw_mods(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        ui.text(Face::SemiBold, 11.0, x, ry, TEXT, "Freedom Built-In Mods");
        ry += 22.0;
        for (id, name, desc) in OFFICIAL_MODS {
            let on = self.cfg.enabled_mods.iter().any(|m| m == id);
            self.toggle_row(ui, x, ry, w, name, desc, on, ClickAct::ToggleMod(id.to_owned()));
            ry += 54.0;
        }
        ry += 4.0;
        self.btn(ui, x, ry, 168.0, 34.0, "Import .hmod Mod", true, Some(Icon::Plus), ClickAct::ImportMod);
        self.btn(ui, x + 178.0, ry, 178.0, 34.0, "Import .zip Pack", false, Some(Icon::Plus), ClickAct::ImportPack);
        self.btn(ui, x + 366.0, ry, 130.0, 34.0, "Modrinth", false, None, ClickAct::OpenUrl("https://modrinth.com/".to_owned()));
        ry += 46.0;

        ui.text(Face::SemiBold, 11.0, x, ry, TEXT, "Installed Mods");
        ry += 22.0;
        let mods = self.cached_mods.clone();
        let enabled_mods = self.cached_enabled_mods.clone();
        if mods.is_empty() {
            ui.text(Face::Regular, 10.0, x, ry + 4.0, TEXT_MUTED, "No custom mods yet. Drop a .hmod here or click Import.");
            ry += 28.0;
        }
        for name in &mods {
            let id = name.trim_end_matches(".hmod").trim_end_matches(".hnmod").to_owned();
            let on = enabled_mods.contains(&id);
            ui.rounded(x, ry, w, 34.0, 7.0, BG_CARD);
            ui.text(Face::Medium, 10.5, x + 12.0, ry + 9.0, TEXT, name);
            self.btn(ui, x + w - 208.0, ry + 4.0, 90.0, 26.0, if on { "Enabled" } else { "Disabled" }, on, None, ClickAct::ToggleInstalledMod(id));
            self.btn(ui, x + w - 110.0, ry + 4.0, 98.0, 26.0, "Delete", false, None, ClickAct::DeleteMod(name.clone()));
            ry += 40.0;
        }
        ry += 12.0;

        ui.text(Face::SemiBold, 11.0, x, ry, TEXT, "Resource Packs (resourcepacks/)");
        ry += 22.0;
        let packs = self.cached_packs.clone();
        let enabled_packs = self.cached_enabled_packs.clone();
        if packs.is_empty() {
            ui.text(Face::Regular, 10.0, x, ry + 4.0, TEXT_MUTED, "No resource packs yet. Drop a .zip here or click Import.");
            ry += 28.0;
        }
        for name in &packs {
            let enabled = enabled_packs.iter().any(|p| p == &format!("file/{name}"));
            ui.rounded(x, ry, w, 34.0, 7.0, BG_CARD);
            ui.text(Face::Medium, 10.5, x + 12.0, ry + 9.0, TEXT, name);
            self.btn(ui, x + w - 246.0, ry + 4.0, 86.0, 26.0, if enabled { "Enabled" } else { "Enable" }, enabled, None, ClickAct::TogglePack(name.clone()));
            self.btn(ui, x + w - 156.0, ry + 4.0, 30.0, 26.0, "Up", false, None, ClickAct::MovePack(name.clone(), -1));
            self.btn(ui, x + w - 122.0, ry + 4.0, 38.0, 26.0, "Down", false, None, ClickAct::MovePack(name.clone(), 1));
            self.btn(ui, x + w - 80.0, ry + 4.0, 72.0, 26.0, "Delete", false, None, ClickAct::DeletePack(name.clone()));
            ry += 40.0;
        }
        ry += 10.0;
        self.btn(ui, x, ry, 182.0, 36.0, "Open Mods Folder", false, Some(Icon::Folder), ClickAct::OpenModsDir);
        self.btn(ui, x + 194.0, ry, 218.0, 36.0, "Open Resource Packs", false, Some(Icon::Folder), ClickAct::OpenPacksDir);
    }

    fn draw_store(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        let kinds = freedom_pc::store::Kind::ALL;
        let selected = self.store.kind;
        let mut bx = x;
        for k in kinds {
            let bw = 132.0;
            self.chip(ui, bx, ry, bw, 30.0, k.label(), k == selected, ClickAct::StoreKind(k));
            bx += bw + 8.0;
        }
        ry += 42.0;
        let field_w = (w - 268.0).max(180.0);
        ui.rounded(x, ry, field_w, 34.0, 8.0, BG_CARD);
        ui.border(x, ry, field_w, 34.0, 8.0, if self.focus == EditField::StoreQuery { ACCENT_BORDER } else { BORDER_SUBTLE });
        let qtext = if self.store_query.is_empty() { "Search Modrinth...".to_owned() } else { self.store_query.clone() };
        ui.text(Face::Regular, 11.0, x + 12.0, ry + 10.0, if self.store_query.is_empty() { TEXT_MUTED } else { TEXT }, &qtext);
        self.hits.push(([x, ry, field_w, 34.0], ClickAct::FocusField(EditField::StoreQuery)));
        let can_act = self.store.can_act();
        if can_act {
            self.btn(ui, x + field_w + 8.0, ry, 110.0, 34.0, "Search", true, None, ClickAct::StoreSearch);
            self.btn(ui, x + field_w + 126.0, ry, 134.0, 34.0, "Horizon Official", false, None, ClickAct::StoreHorizon);
        } else {
            self.btn(ui, x + field_w + 8.0, ry, 110.0, 34.0, "Working...", false, None, ClickAct::StoreSearch);
            self.btn(ui, x + field_w + 126.0, ry, 134.0, 34.0, "Horizon Official", false, None, ClickAct::StoreHorizon);
        }
        ry += 44.0;
        if !self.store.status.is_empty() {
            let col = if self.store.status_is_error { CORAL } else { TEXT_SEC };
            ui.text(Face::Regular, 10.5, x, ry, col, &self.store.status);
            ry += 20.0;
        }
        if self.store.busy {
            let p = self.store.progress.clamp(0.0, 1.0);
            ui.rounded(x, ry, w, 8.0, 4.0, BG_CARD);
            if p > 0.01 {
                ui.rounded(x, ry, (w * p).max(4.0), 8.0, 4.0, ACCENT);
            }
            ry += 18.0;
        }
        let results = self.store.results.clone();
        let home = self.home.clone();
        let busy = self.store.busy || self.store.loading;
        let mut shown = 0usize;
        for project in results.iter().take(8) {
            ui.rounded(x, ry, w, 52.0, 8.0, BG_CARD);
            ui.border(x, ry, w, 52.0, 8.0, BORDER_SUBTLE);
            let title = ui.fit_text(Face::SemiBold, 11.5, &project.title, w - 220.0);
            ui.text(Face::SemiBold, 11.5, x + 12.0, ry + 7.0, TEXT, &title);
            let source = if project.source == freedom_pc::store::Source::Horizon { "Horizon" } else { "Modrinth" };
            ui.text(Face::Regular, 9.5, x + 12.0, ry + 25.0, TEXT_MUTED, &format!("{source} | {}", project.kind.label()));
            let desc = ui.fit_text(Face::Regular, 9.5, &project.description, w - 190.0);
            ui.text(Face::Regular, 9.5, x + 12.0, ry + 38.0, TEXT_SEC, &desc);
            if !busy {
                self.btn(ui, x + w - 120.0, ry + 10.0, 108.0, 32.0, "1-Tap Install", true, None, ClickAct::StoreInstall(project.clone()));
            } else {
                self.btn(ui, x + w - 120.0, ry + 10.0, 108.0, 32.0, "Installing", false, None, ClickAct::StoreInstall(project.clone()));
            }
            ry += 58.0;
            shown += 1;
            if ry > 470.0 {
                break;
            }
        }
        if shown == 0 {
            ui.text(Face::Regular, 10.5, x, ry, TEXT_MUTED, "Search Modrinth or open Horizon Official for one-tap shaders and mods.");
            ry += 26.0;
        }
        let _ = home;
        ry += 8.0;
        ui.text(Face::SemiBold, 11.0, x, ry, TEXT, "Installed from Store");
        if ry < 640.0 {
            self.btn(ui, x + w - 150.0, ry - 4.0, 140.0, 26.0, "Check Updates", false, None, ClickAct::StoreCheckUpdates);
        }
        ry += 22.0;
        let records = self.cached_store_records.clone();
        if records.is_empty() {
            ui.text(Face::Regular, 10.0, x, ry, TEXT_MUTED, "Nothing installed from the store yet.");
        }
        for rec in records.into_iter().take(4) {
            if ry > 690.0 {
                break;
            }
            let label = format!("{}  |  {}  |  {}", rec.title, rec.kind, rec.version);
            ui.text(Face::Medium, 10.0, x, ry + 4.0, TEXT, &label);
            self.btn(ui, x + w - 104.0, ry - 2.0, 96.0, 24.0, "Uninstall", false, None, ClickAct::StoreUninstall(rec.id.clone()));
            ry += 30.0;
        }
    }

    fn draw_instances(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        ui.text(Face::SemiBold, 11.0, x, ry, TEXT, "New Instance Name");
        ry += 20.0;
        let field_w = (w - 320.0).max(180.0);
        ui.rounded(x, ry, field_w, 34.0, 8.0, BG_CARD);
        ui.border(x, ry, field_w, 34.0, 8.0, if self.focus == EditField::InstanceName { ACCENT_BORDER } else { BORDER_SUBTLE });
        let itext = if self.instance_input.is_empty() { "Type a name (Create / Clone / Rename)...".to_owned() } else { self.instance_input.clone() };
        ui.text(Face::Regular, 11.0, x + 12.0, ry + 10.0, if self.instance_input.is_empty() { TEXT_MUTED } else { TEXT }, &itext);
        self.hits.push(([x, ry, field_w, 34.0], ClickAct::FocusField(EditField::InstanceName)));
        self.btn(ui, x + field_w + 8.0, ry, 100.0, 34.0, "Create", true, Some(Icon::Plus), ClickAct::InstanceCreate);
        self.btn(ui, x + field_w + 116.0, ry, 94.0, 34.0, "Clone", false, None, ClickAct::InstanceClone);
        self.btn(ui, x + field_w + 218.0, ry, 94.0, 34.0, "Rename", false, None, ClickAct::InstanceRename);
        ry += 48.0;
        self.btn(ui, x, ry, 180.0, 32.0, "Open Folder", false, Some(Icon::Folder), ClickAct::InstanceOpenFolder);
        ry += 44.0;
        ui.text(Face::SemiBold, 11.0, x, ry, TEXT, "Instances (isolated worlds, mods, packs and shaders)");
        ry += 24.0;
        let list = self.instances.clone();
        let active_id = self.cached_active_instance_id.clone();
        for inst in list {
            if ry > 690.0 {
                break;
            }
            let active = inst.id == active_id;
            ui.rounded(x, ry, w, 46.0, 8.0, if active { BG_CARD_SEL } else { BG_CARD });
            ui.border(x, ry, w, 46.0, 8.0, if active { ACCENT_BORDER } else { BORDER_SUBTLE });
            ui.text(Face::SemiBold, 11.5, x + 12.0, ry + 8.0, TEXT, &inst.name);
            let path = if inst.id == horizon_client::instances::DEFAULT_ID { "Default root folder".to_owned() } else { format!("instances/{}", inst.id) };
            ui.text(Face::Regular, 9.5, x + 12.0, ry + 25.0, TEXT_MUTED, &format!("MC {} | {}", inst.mc_version, path));
            if active {
                self.badge(ui, x + w - 264.0, ry + 11.0, "ACTIVE", EMERALD, BG_CARD);
                self.btn(ui, x + w - 110.0, ry + 8.0, 98.0, 30.0, "Switch", false, None, ClickAct::InstanceSwitch(inst.id.clone()));
            } else {
                self.btn(ui, x + w - 200.0, ry + 8.0, 92.0, 30.0, "Switch", true, None, ClickAct::InstanceSwitch(inst.id.clone()));
            }
            if inst.id != horizon_client::instances::DEFAULT_ID {
                self.btn(ui, x + w - 102.0, ry + 8.0, 90.0, 30.0, "Delete", false, None, ClickAct::InstanceDelete(inst.id.clone()));
            }
            ry += 54.0;
        }
        ry += 8.0;
        ui.text(Face::Regular, 10.0, x, ry, TEXT_MUTED, "Each instance keeps its own mods, horizon-mods, resourcepacks, shaderpacks, saves and options.txt.");
    }

    fn draw_skins(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        self.btn(ui, x, y, 176.0, 34.0, "Import Skin (.png)", true, Some(Icon::Plus), ClickAct::ImportSkin);
        let model_label = if self.cfg.skin_model == "slim" {
            "Model: Slim (Alex)"
        } else {
            "Model: Classic (Steve)"
        };
        self.btn(ui, x + 188.0, y, 180.0, 34.0, model_label, false, None, ClickAct::ToggleSkinModel);

        let mut gx = x;
        let gy = y + 46.0;
        for (i, g) in SKIN_GROUPS.iter().enumerate() {
            let cw = (ui.measure(Face::Medium, 11.0, g) + 22.0).max(58.0);
            self.chip(ui, gx, gy, cw, 28.0, g, self.skin_group == i, ClickAct::SetSkinGroup(i));
            gx += cw + 8.0;
        }

        if self.cached_skins_group != self.skin_group {
            self.refresh_skins_cache();
        }
        let entries = self.cached_skins.clone();
        let cols = ((w / 118.0).floor() as usize).max(4);
        let card_w = (w - (cols as f32 - 1.0) * 10.0) / cols as f32;
        let mut sy = gy + 42.0;
        for row in entries.chunks(cols) {
            for (c, entry) in row.iter().enumerate() {
                let cx = x + c as f32 * (card_w + 10.0);
                let sel = self.cfg.skin_id == entry.id;
                let hov = hit_rect(ui.cursor, [cx, sy, card_w, 84.0]);
                ui.rounded(cx, sy, card_w, 84.0, 10.0, if sel { BG_CARD_SEL } else if hov { BG_CARD_HOVER } else { BG_CARD });
                ui.border(cx, sy, card_w, 84.0, 10.0, if sel { ACCENT_BORDER } else if hov { BORDER_STRONG } else { BORDER_SUBTLE });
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
        let total_gb = Self::hardware_ram_gb();
        let profile = if total_gb == 0 {
            "Auto".to_owned()
        } else if total_gb <= 3 {
            format!("~{total_gb} GB RAM: 2 GB Lite recommended")
        } else if total_gb <= 6 {
            format!("~{total_gb} GB RAM: Balanced recommended")
        } else if total_gb < 11 {
            format!("~{total_gb} GB RAM: Balanced / Ultra")
        } else {
            format!("~{total_gb} GB RAM: Ultra recommended")
        };
        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, &profile);
        ry += 20.0;
        let preset_gap = 8.0;
        let pw = ((w - preset_gap * 3.0) / 4.0).clamp(112.0, 188.0);
        let presets = [
            ("Auto (Best for PC)", ClickAct::ApplyAutoPreset),
            ("2 GB Lite + Shader", ClickAct::ApplyPotatoPreset),
            ("Balanced 8 GB", ClickAct::ApplyBalancedPreset),
            ("12 GB+ Ultra", ClickAct::ApplyUltraPreset),
        ];
        for (i, (label, act)) in presets.into_iter().enumerate() {
            self.btn(ui, x + i as f32 * (pw + preset_gap), ry, pw, 32.0, label, i == 0, None, act);
        }
        ry += 44.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Graphics Backend");
        let mut bx = x;
        let mut api_choices: Vec<(&str, &str)> = vec![("auto", "Auto"), ("vulkan", "Vulkan"), ("opengl", "OpenGL")];
        if cfg!(windows) {
            api_choices.insert(2, ("dx12", "DX12"));
        }
        if cfg!(target_os = "macos") {
            api_choices = vec![("auto", "Metal (Auto)")];
        }
        for (id, label) in api_choices {
            self.chip(ui, bx, ry + 20.0, 100.0, 30.0, label, self.cfg.graphics_api == id, ClickAct::SetApi(id.to_owned()));
            bx += 110.0;
        }
        if cfg!(target_os = "macos") {
            ui.text(Face::Regular, 10.0, bx + 4.0, ry + 28.0, TEXT_MUTED, "macOS uses Metal");
        }
        ry += 58.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Render Scale");
        let mut sx = x;
        for pct in [75, 80, 85, 90, 95, 100] {
            self.chip(ui, sx, ry + 20.0, 68.0, 30.0, &format!("{pct}%"), self.cfg.render_scale == pct, ClickAct::SetRenderScale(pct));
            sx += 76.0;
        }
        ry += 58.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "VSync / Present Mode");
        let mut vx = x;
        for (id, label) in [("fifo", "Fifo (VSync)"), ("mailbox", "Mailbox (Fast)"), ("immediate", "Immediate (Max)")] {
            self.chip(ui, vx, ry + 20.0, 134.0, 30.0, label, self.cfg.present_mode == id, ClickAct::SetPresent(id.to_owned()));
            vx += 144.0;
        }
        ry += 58.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "FPS Cap");
        let mut fx = x;
        for fps in [60, 90, 120, 144, 165, 240, 0] {
            let lbl = if fps == 0 { "Uncapped".to_owned() } else { fps.to_string() };
            self.chip(ui, fx, ry + 20.0, 74.0, 30.0, &lbl, self.cfg.max_fps == fps, ClickAct::SetMaxFps(fps));
            fx += 82.0;
        }
        ry += 58.0;

        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Render Distance (Chunks)");
        let mut dx = x;
        for rd in [4, 6, 8, 10, 12, 16] {
            self.chip(ui, dx, ry + 20.0, 68.0, 30.0, &format!("{rd}"), self.cfg.render_distance == rd, ClickAct::SetRenderDist(rd));
            dx += 76.0;
        }
        ry += 58.0;

        // Compact 2-column engine optimization & HUD toggles (fits cleanly without scrolling)
        let gap = 12.0;
        let tw = (w - gap) * 0.5;
        let rows = [
            (
                "Entity Culling",
                "Skip mobs behind walls (huge FPS win)",
                self.cfg.entity_culling,
                ClickAct::ToggleEntityCulling,
                "Shadow Map Cache",
                "Reuse shadows when sun/view idle",
                self.cfg.shadow_cache,
                ClickAct::ToggleShadowCache,
            ),
            (
                "Vulkan PipelineCache",
                "Faster shader startup on relaunch",
                self.cfg.pipeline_cache,
                ClickAct::TogglePipelineCache,
                "Floating Hub Button",
                "Clickable 'F · Hub' corner pill",
                self.cfg.show_floating_hub_btn,
                ClickAct::ToggleFloatingHubBtn,
            ),
            (
                "XYZ + Facing HUD Pill",
                "Top-left live coordinates overlay",
                self.cfg.show_xyz_hud,
                ClickAct::ToggleXyzHud,
                "FPS Pill Overlay",
                "Live FPS readout inside gameplay",
                self.cfg.show_fps_pill,
                ClickAct::ToggleFpsPill,
            ),
        ];
        for (l_t, l_d, l_on, l_act, r_t, r_d, r_on, r_act) in rows {
            self.toggle_row(ui, x, ry, tw, l_t, l_d, l_on, l_act);
            self.toggle_row(ui, x + tw + gap, ry, tw, r_t, r_d, r_on, r_act);
            ry += 52.0;
        }
        self.toggle_row(ui, x, ry, tw, "Corner Minimap", "Crisp corner terrain minimap", self.cfg.show_corner_minimap, ClickAct::ToggleCornerMap);
    }

    fn draw_voice(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let mut ry = y;
        let mic_label = if self.cfg.mic_device.is_empty() {
            "System Default Microphone".to_owned()
        } else {
            self.cfg.mic_device.clone()
        };
        ui.rounded(x, ry, w, 52.0, 10.0, BG_CARD);
        ui.border(x, ry, w, 52.0, 10.0, BORDER_SUBTLE);
        ui.text(Face::Medium, 12.0, x + 15.0, ry + 8.0, TEXT, "Input Microphone (click to cycle)");
        let mf = ui.fit_text(Face::Mono, 11.0, &mic_label, w - 180.0);
        ui.text(Face::Mono, 11.0, x + 15.0, ry + 28.0, SKY, &mf);
        self.btn(ui, x + w - 134.0, ry + 11.0, 120.0, 30.0, "Switch Mic", false, None, ClickAct::CycleMicDevice);
        ry += 64.0;

        self.toggle_row(ui, x, ry, w, "Open-Mic Mode (Off = Push-to-Talk 'V')", "Toggle between hold-to-talk (V) and always-listening voice", self.cfg.voice_open_mic, ClickAct::ToggleOpenMic);
        ry += 54.0;
        self.toggle_row(ui, x, ry, w, "Start Muted (Hotkey 'M')", "Mute outgoing microphone audio across all servers", self.cfg.voice_muted, ClickAct::ToggleMute);
        ry += 54.0;
        self.toggle_row(ui, x, ry, w, "Noise Cancellation", "Spectral noise suppression: removes fans, AC, keyboard and wind", self.cfg.voice_noise_cancel, ClickAct::ToggleNoiseCancel);
        ry += 56.0;
        ui.text(Face::Medium, 11.5, x, ry, TEXT_SEC, "Voice Clarity Profile");
        let mut nx = x;
        for (mode, lbl) in [(0u8, "Clear / Studio"), (1u8, "Aggressive NR")] {
            self.chip(
                ui,
                nx,
                ry + 20.0,
                168.0,
                30.0,
                lbl,
                self.cfg.voice_nr_mode == mode,
                ClickAct::SetVoiceNrMode(mode),
            );
            nx += 178.0;
        }
        let nr_hint = if self.cfg.voice_nr_mode == 0 {
            "Gentle studio floor (0.22) — natural, warm voice with zero metallic artifacts"
        } else {
            "Stronger suppression floor (0.20) — best for loud fans, AC, or open rooms"
        };
        let nr_fit = ui.fit_text(
            Face::Regular,
            10.0,
            nr_hint,
            (w - (nx - x) - 10.0).max(80.0),
        );
        ui.text(Face::Regular, 10.0, nx + 6.0, ry + 28.0, TEXT_MUTED, &nr_fit);
        ry += 62.0;

        for (label, val_txt, act_m, act_p) in [
            ("Mic Gain", format!("{:.0}%", self.cfg.voice_mic_gain * 100.0), ClickAct::StepMicGain(-1), ClickAct::StepMicGain(1)),
            ("Noise Gate", format!("{:.1}%", self.cfg.voice_noise_gate * 100.0), ClickAct::StepNoiseGate(-1), ClickAct::StepNoiseGate(1)),
            ("Speaker Volume", format!("{:.0}%", self.cfg.voice_speaker_vol * 100.0), ClickAct::StepSpeakerVol(-1), ClickAct::StepSpeakerVol(1)),
        ] {
            ui.rounded(x, ry, w, 44.0, 10.0, BG_CARD);
            ui.border(x, ry, w, 44.0, 10.0, BORDER_SUBTLE);
            ui.text(Face::Medium, 12.0, x + 15.0, ry + 13.0, TEXT, &format!("{label}: {val_txt}"));
            self.btn(ui, x + w - 118.0, ry + 7.0, 48.0, 30.0, "-", false, None, act_m);
            self.btn(ui, x + w - 60.0, ry + 7.0, 48.0, 30.0, "+", false, None, act_p);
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

    fn update_stage_target(&self, p: &freedom_pc::updater::UpdateProgress) -> (f32, String) {
        let elapsed = self
            .update_started_at
            .map_or(0.0, |t| t.elapsed().as_secs_f32())
            .max(0.0);
        let mb_done = p.downloaded as f32 / 1_048_576.0;
        match p.stage {
            freedom_pc::updater::UpdateStage::Connecting => {
                let frac = 0.02 + 0.04 * (1.0 - (-elapsed / 1.4).exp());
                (frac.clamp(0.02, 0.06), "Connecting to update server...".to_owned())
            }
            freedom_pc::updater::UpdateStage::Downloading if p.total > 0 => {
                let raw = (p.downloaded as f32 / p.total as f32).clamp(0.0, 1.0);
                let frac = 0.06 + raw * 0.74;
                let mb_total = p.total as f32 / 1_048_576.0;
                let speed = if elapsed > 0.15 { mb_done / elapsed } else { 0.0 };
                let detail = if speed > 0.05 && p.downloaded < p.total {
                    let eta_s = ((mb_total - mb_done) / speed).ceil().max(1.0) as u32;
                    format!("{mb_done:.1} / {mb_total:.1} MB • {speed:.1} MB/s • ~{eta_s}s left")
                } else if speed > 0.05 {
                    format!("{mb_done:.1} / {mb_total:.1} MB • {speed:.1} MB/s")
                } else {
                    format!("{mb_done:.1} / {mb_total:.1} MB")
                };
                (frac.clamp(0.06, 0.80), detail)
            }
            freedom_pc::updater::UpdateStage::Downloading => {
                // Smooth asymptotic curve when Content-Length is absent — never jumps backward.
                let frac = 0.06 + 0.69 * (1.0 - (-mb_done / 25.0).exp());
                let speed = if elapsed > 0.15 { mb_done / elapsed } else { 0.0 };
                let detail = if speed > 0.05 {
                    format!("{mb_done:.1} MB • {speed:.1} MB/s")
                } else {
                    format!("{mb_done:.1} MB downloaded")
                };
                (frac.clamp(0.06, 0.75), detail)
            }
            freedom_pc::updater::UpdateStage::Verifying => {
                let frac = 0.80 + 0.10 * (1.0 - (-elapsed / 12.0).exp());
                (frac.clamp(0.80, 0.90), "Verifying SHA-256 checksum...".to_owned())
            }
            freedom_pc::updater::UpdateStage::Extracting => {
                let frac = 0.90 + 0.07 * (1.0 - (-elapsed / 15.0).exp());
                (frac.clamp(0.90, 0.97), "Extracting launcher files...".to_owned())
            }
            freedom_pc::updater::UpdateStage::Restarting => {
                (1.0, "Ready! Restarting...".to_owned())
            }
        }
    }

    fn advance_update_visual_pct(&mut self) {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.update_last_anim_at)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        self.update_last_anim_at = now;
        let Some(p) = self.update_progress.clone() else {
            return;
        };
        let (target, _) = self.update_stage_target(&p);
        let rate = if p.stage == freedom_pc::updater::UpdateStage::Restarting {
            10.0
        } else {
            6.0
        };
        let next = self.update_visual_pct + (target - self.update_visual_pct) * (dt * rate).clamp(0.05, 0.4);
        // Strictly monotonic forward smoothing — NEVER jumps backward.
        if next > self.update_visual_pct {
            self.update_visual_pct = next.min(1.0);
        }
        if p.stage == freedom_pc::updater::UpdateStage::Restarting && self.update_visual_pct >= 0.992 {
            self.update_visual_pct = 1.0;
        }
    }

    fn draw_update_stepper(&self, ui: &mut Ui, x: f32, y: f32, w: f32, stage: freedom_pc::updater::UpdateStage) {
        let step_idx: usize = match stage {
            freedom_pc::updater::UpdateStage::Connecting
            | freedom_pc::updater::UpdateStage::Downloading => 0,
            freedom_pc::updater::UpdateStage::Verifying => 1,
            freedom_pc::updater::UpdateStage::Extracting
            | freedom_pc::updater::UpdateStage::Restarting => 2,
        };
        let is_ready = stage == freedom_pc::updater::UpdateStage::Restarting;
        let labels = ["1  Download", "2  Verify", "3  Install & Restart"];
        let gap = 10.0;
        let pw = (w - gap * 2.0) / 3.0;
        for (i, label) in labels.iter().enumerate() {
            let px = x + i as f32 * (pw + gap);
            let done = i < step_idx || (i == 2 && is_ready);
            let active = i == step_idx && !is_ready;
            let (bg, rim, ink) = if done {
                (EMERALD_SOFT, EMERALD, EMERALD)
            } else if active {
                (ACCENT_SOFT, ACCENT_BORDER, ACCENT)
            } else {
                (BG_BTN, BORDER_SUBTLE, TEXT_MUTED)
            };
            ui.rounded(px, y, pw, 26.0, 13.0, bg);
            ui.border(px, y, pw, 26.0, 13.0, rim);
            if done {
                let tw = ui.measure(Face::SemiBold, 10.0, label);
                let sx = px + (pw - (tw + 14.0)) * 0.5;
                ui.icon(Icon::Check, sx, y + 7.0, 12.0, EMERALD);
                ui.text(Face::SemiBold, 10.0, sx + 15.0, y + 6.0, ink, label);
            } else {
                ui.text_centered(Face::SemiBold, 10.0, px + pw * 0.5, y + 6.0, ink, label);
            }
        }
    }

    fn draw_update_progress_panel(&self, ui: &mut Ui, x: f32, y: f32, w: f32, show_spinner: bool) {
        let Some(p) = &self.update_progress else {
            return;
        };
        let (_, detail) = self.update_stage_target(p);
        let frac = self.update_visual_pct.clamp(0.0, 1.0);
        let pct_int = (frac * 100.0).round().clamp(0.0, 100.0) as u32;
        let phase = (self.started.elapsed().as_secs_f32() * 0.65) % 1.0;
        let is_ready = p.stage == freedom_pc::updater::UpdateStage::Restarting;
        let mut cy = y;

        if show_spinner {
            let scx = x + w * 0.5;
            let scy = cy + 38.0;
            let glow = if is_ready {
                color::hex(0x34D399, 44)
            } else {
                color::hex(0x2DD4BF, 34)
            };
            ui.rounded(scx - 42.0, scy - 42.0, 84.0, 84.0, 42.0, glow);
            ui.rounded(scx - 32.0, scy - 32.0, 64.0, 64.0, 32.0, BG_INPUT);
            ui.border(
                scx - 32.0,
                scy - 32.0,
                64.0,
                64.0,
                32.0,
                if is_ready { EMERALD } else { ACCENT_BORDER },
            );
            if is_ready {
                ui.icon(Icon::Check, scx - 14.0, scy - 14.0, 28.0, EMERALD);
            } else {
                ui.m3_wavy_circular_spinner(scx, scy, 35.0, phase);
                ui.text_centered(
                    Face::SemiBold,
                    15.5,
                    scx,
                    scy - 10.0,
                    TEXT,
                    &format!("{pct_int}%"),
                );
            }
            cy += 90.0;
        }

        self.draw_update_stepper(ui, x, cy, w, p.stage);
        cy += 38.0;

        ui.m3_wavy_progress(x, cy, w, 12.0, frac, phase, is_ready);
        cy += 19.0;

        let stage_col = if is_ready { EMERALD } else { ACCENT };
        let stage_lbl = if is_ready {
            "Ready! Restarting into new version..."
        } else {
            p.stage.label()
        };
        if !show_spinner && !is_ready {
            ui.m3_wavy_circular_spinner(x + 7.0, cy + 7.0, 6.0, phase);
            ui.text(Face::Mono, 10.0, x + 20.0, cy, stage_col, stage_lbl);
        } else {
            ui.text(Face::Mono, 10.0, x, cy, stage_col, stage_lbl);
        }
        let dw = ui.measure(Face::Mono, 10.0, &detail);
        ui.text(Face::Mono, 10.0, x + (w - dw).max(0.0), cy, TEXT_SEC, &detail);
    }

    fn draw_update_modal(&mut self, ui: &mut Ui, forced: bool) {
        let Some(rc) = self.remote_cfg.clone() else {
            return;
        };
        let (w, h) = (ui.w, ui.h);
        ui.fill(0.0, 0.0, w, h, color::hex(0x03060C, 212));

        let active = self.update_busy || self.update_progress.is_some();
        let card_w = (w - 180.0).clamp(480.0, 640.0);
        let card_h = if active { 378.0 } else { 316.0 };
        let cx = (w - card_w) * 0.5;
        let cy = (h - card_h) * 0.5;

        // Soft outer glow + deep obsidian card
        ui.rounded(cx - 4.0, cy - 4.0, card_w + 8.0, card_h + 8.0, 22.0, color::hex(0x2DD4BF, 22));
        ui.rounded(cx, cy, card_w, card_h, 18.0, BG_CARD);
        ui.border(
            cx,
            cy,
            card_w,
            card_h,
            18.0,
            if self.update_progress.as_ref().is_some_and(|p| p.stage == freedom_pc::updater::UpdateStage::Restarting) {
                EMERALD
            } else {
                ACCENT_BORDER
            },
        );

        // Header badge & title
        let title = if forced {
            format!("Required Update • PC v{}", rc.pc_version)
        } else {
            format!("New Update Available • PC v{}", rc.pc_version)
        };
        let pill_txt = format!("v{LAUNCHER_VERSION}  →  v{}", rc.pc_version);
        let pill_w = (ui.measure(Face::SemiBold, 10.5, &pill_txt) + 22.0).max(112.0);
        let pill_x = cx + (card_w - pill_w) * 0.5;
        ui.rounded(pill_x, cy + 20.0, pill_w, 22.0, 11.0, ACCENT_SOFT);
        ui.border(pill_x, cy + 20.0, pill_w, 22.0, 11.0, ACCENT_BORDER);
        ui.text_centered(Face::SemiBold, 10.5, cx + card_w * 0.5, cy + 24.0, ACCENT, &pill_txt);

        ui.text_centered(Face::SemiBold, 20.0, cx + card_w * 0.5, cy + 52.0, TEXT, &title);

        if active {
            self.draw_update_progress_panel(ui, cx + 30.0, cy + 94.0, card_w - 60.0, true);
            if let Some(status) = &self.update_msg {
                let sfit = ui.fit_text(Face::Regular, 10.5, status, card_w - 64.0);
                ui.text_centered(Face::Regular, 10.5, cx + card_w * 0.5, cy + card_h - 82.0, TEXT_SEC, &sfit);
            }
            let bar_y = cy + card_h - 52.0;
            let status_txt = if self.update_progress.as_ref().is_some_and(|p| p.stage == freedom_pc::updater::UpdateStage::Restarting) {
                format!("Ready! Restarting into v{}...", rc.pc_version)
            } else {
                "Updating safely (SHA-256 verified) — please wait...".to_owned()
            };
            ui.rounded(cx + 30.0, bar_y, card_w - 60.0, 34.0, 9.0, BG_INPUT);
            ui.border(cx + 30.0, bar_y, card_w - 60.0, 34.0, 9.0, BORDER_SUBTLE);
            ui.text_centered(Face::Medium, 11.0, cx + card_w * 0.5, bar_y + 9.0, TEXT_SEC, &status_txt);
        } else {
            let log_box_y = cy + 94.0;
            let log_box_h = 104.0;
            ui.rounded(cx + 30.0, log_box_y, card_w - 60.0, log_box_h, 11.0, BG_INPUT);
            ui.border(cx + 30.0, log_box_y, card_w - 60.0, log_box_h, 11.0, BORDER_SUBTLE);
            ui.text(Face::SemiBold, 10.5, cx + 44.0, log_box_y + 12.0, ACCENT, "WHAT'S NEW");
            let raw_notes = if rc.pc_changelog.trim().is_empty() {
                "Performance improvements, stability fixes, and updated shaders."
            } else {
                rc.pc_changelog.trim()
            };
            // Render up to 3 readable wrapped lines cleanly inside the obsidian box.
            let max_w = card_w - 88.0;
            let mut words = raw_notes.split_whitespace();
            let mut line = String::new();
            let mut lines: Vec<String> = Vec::new();
            while let Some(word) = words.next() {
                let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
                if ui.measure(Face::Regular, 11.0, &candidate) <= max_w {
                    line = candidate;
                } else {
                    lines.push(std::mem::replace(&mut line, word.to_owned()));
                    if lines.len() == 3 {
                        break;
                    }
                }
            }
            if lines.len() < 3 && !line.is_empty() {
                lines.push(line);
            }
            for (i, l) in lines.iter().enumerate() {
                let fit = ui.fit_text(Face::Regular, 11.0, l, max_w);
                ui.text(Face::Regular, 11.0, cx + 44.0, log_box_y + 34.0 + i as f32 * 20.0, TEXT_SEC, &fit);
            }

            if let Some(err) = &self.update_msg {
                let efit = ui.fit_text(Face::Mono, 10.0, err, card_w - 60.0);
                ui.text_centered(Face::Mono, 10.0, cx + card_w * 0.5, cy + 210.0, CORAL, &efit);
            } else {
                ui.text_centered(
                    Face::Regular,
                    10.5,
                    cx + card_w * 0.5,
                    cy + 212.0,
                    TEXT_MUTED,
                    "Downloads the official archive, verifies SHA-256, and restarts automatically.",
                );
            }

            let btn_y = cy + card_h - 62.0;
            if forced {
                self.btn(ui, cx + 30.0, btn_y, card_w - 220.0, 40.0, "Update Now", true, None, ClickAct::InstallUpdate);
                self.btn(ui, cx + card_w - 178.0, btn_y, 148.0, 40.0, "Release Page", false, None, ClickAct::OpenUrl(RELEASES_PAGE_URL.to_owned()));
            } else {
                self.btn(ui, cx + 30.0, btn_y, card_w - 210.0, 40.0, "Update Now", true, None, ClickAct::InstallUpdate);
                self.btn(ui, cx + card_w - 168.0, btn_y, 138.0, 40.0, "Later", false, None, ClickAct::DismissUpdateModal);
            }
        }
    }

    fn draw_updates(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let asset = self.remote_cfg.as_ref().and_then(|rc| rc.platform_update_asset());
        let update_ready = self
            .remote_cfg
            .as_ref()
            .is_some_and(|rc| rc.update_available);
        let has_progress = self.update_progress.is_some();
        let card_h = if has_progress { 256.0 } else { 182.0 };
        ui.rounded(x, y, w, card_h, 12.0, BG_CARD);
        ui.border(x, y, w, card_h, 12.0, BORDER_SUBTLE);
        ui.text(
            Face::SemiBold,
            16.0,
            x + 18.0,
            y + 16.0,
            TEXT,
            &format!(
                "Installed: Freedom SMP PC v{LAUNCHER_VERSION}  •  {}",
                RemotePcConfig::platform_tag()
            ),
        );
        let (col, msg) = match &self.remote_cfg {
            Some(rc) if rc.update_available => (EMERALD, format!("New version available: PC v{} — {}", rc.pc_version, rc.pc_changelog)),
            Some(rc) if !rc.pc_version.is_empty() => (EMERALD, format!("Up to date (latest remote: v{})", rc.pc_version)),
            Some(_) => (TEXT_SEC, "Connected to freedom-smp-config (no newer PC release listed)".to_owned()),
            None => (TEXT_MUTED, "Checking freedom-smp-config config.json...".to_owned()),
        };
        let fit = ui.fit_text(Face::Regular, 11.5, &msg, w - 36.0);
        ui.text(Face::Regular, 11.5, x + 18.0, y + 46.0, col, &fit);
        if has_progress {
            self.draw_update_progress_panel(ui, x + 18.0, y + 72.0, w - 36.0, false);
        } else if let Some(status) = &self.update_msg {
            let sfit = ui.fit_text(Face::Mono, 10.0, status, w - 36.0);
            ui.text(Face::Mono, 10.0, x + 18.0, y + 68.0, if self.update_busy { SKY } else { TEXT_SEC }, &sfit);
        } else {
            ui.text(
                Face::Regular,
                10.5,
                x + 18.0,
                y + 68.0,
                TEXT_MUTED,
                "One-click update downloads the official archive, requires a matching SHA-256, then restarts automatically.",
            );
        }
        let btn_y = if has_progress { y + 170.0 } else { y + 94.0 };
        self.btn(ui, x + 18.0, btn_y, 140.0, 34.0, "Check Again", false, None, ClickAct::CheckUpdates);
        if let Some((url, _)) = &asset {
            if update_ready {
                if self.update_busy {
                    ui.rounded(x + 170.0, btn_y, 170.0, 34.0, 8.0, BG_BTN);
                    ui.border(x + 170.0, btn_y, 170.0, 34.0, 8.0, BORDER_SUBTLE);
                    ui.text_centered(Face::SemiBold, 11.5, x + 255.0, btn_y + 9.0, TEXT_MUTED, "Updating...");
                } else {
                    self.btn(ui, x + 170.0, btn_y, 170.0, 34.0, "Update Now", true, None, ClickAct::InstallUpdate);
                }
                self.btn(ui, x + 350.0, btn_y, 138.0, 34.0, "Release Page", false, None, ClickAct::OpenUrl(RELEASES_PAGE_URL.to_owned()));
            } else {
                self.btn(ui, x + 170.0, btn_y, 170.0, 34.0, "Download Release", false, None, ClickAct::OpenUrl(url.clone()));
            }
        }
        ui.text(
            Face::Regular,
            10.0,
            x + 18.0,
            card_h + y - 40.0,
            TEXT_MUTED,
            "Remote upgrades: update checks, server endpoints, announcements and maintenance flags are pushed from config.json.",
        );

        let r2 = y + card_h + 16.0;
        ui.rounded(x, r2, w, 108.0, 11.0, BG_CARD);
        ui.border(x, r2, w, 108.0, 11.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 13.5, x + 18.0, r2 + 14.0, TEXT, "FreedomBridge.jar Plugin (for External Server Owners)");
        ui.text(Face::Regular, 11.0, x + 18.0, r2 + 38.0, TEXT_SEC, "Drop into Paper / Spigot / Purpur plugins/ — zero extra ports needed.");
        self.btn(
            ui,
            x + 18.0,
            r2 + 64.0,
            182.0,
            30.0,
            "Copy Plugin Link",
            true,
            Some(Icon::Copy),
            ClickAct::CopyText(FREEDOM_BRIDGE_URL.to_owned(), "FreedomBridge link copied!".to_owned()),
        );

        // Report a Problem / User Feedback card (sends comment + full specs + live perf + latest.log)
        let r3 = r2 + 124.0;
        ui.rounded(x, r3, w, 178.0, 12.0, BG_CARD);
        ui.border(x, r3, w, 178.0, 12.0, BORDER_SUBTLE);
        ui.text(Face::SemiBold, 14.0, x + 18.0, r3 + 14.0, TEXT, "Report a Problem / Feedback");
        ui.text(Face::Regular, 10.5, x + 18.0, r3 + 36.0, TEXT_SEC, "Attaches your PC specs (CPU/GPU/RAM), settings & latest.log tail automatically.");
        let cats = ["FPS / Lag", "Crash", "Voice", "Graphics", "Other"];
        let mut cx_cat = x + 18.0;
        for (i, lbl) in cats.iter().enumerate() {
            let cw = 96.0f32;
            let sel = self.feedback_cat == i as u8;
            self.btn(ui, cx_cat, r3 + 60.0, cw, 26.0, lbl, sel, None, ClickAct::SetFeedbackCat(i as u8));
            cx_cat += cw + 8.0;
        }
        let fbox = [x + 18.0, r3 + 96.0, w - 36.0, 32.0];
        let f_active = self.focus == EditField::FeedbackComment;
        ui.rounded(fbox[0], fbox[1], fbox[2], fbox[3], 7.0, BG_INPUT);
        ui.border(fbox[0], fbox[1], fbox[2], fbox[3], 7.0, if f_active { ACCENT_BORDER } else { BORDER_SUBTLE });
        let f_txt = if self.feedback_comment.is_empty() && !f_active {
            "Describe lag, bug, crash, or feedback (max 500 chars)...".to_owned()
        } else if f_active {
            format!("{}|", self.feedback_comment)
        } else {
            self.feedback_comment.clone()
        };
        let f_col = if self.feedback_comment.is_empty() && !f_active { TEXT_MUTED } else { TEXT };
        let f_fit = ui.fit_text(Face::Regular, 11.0, &f_txt, fbox[2] - 20.0);
        ui.text(Face::Regular, 11.0, fbox[0] + 10.0, fbox[1] + 9.0, f_col, &f_fit);
        self.hits.push((fbox, ClickAct::FocusField(EditField::FeedbackComment)));
        self.btn(ui, x + 18.0, r3 + 136.0, 150.0, 30.0, "Send Report", true, None, ClickAct::SendFeedback);
        self.btn(ui, x + 178.0, r3 + 136.0, 190.0, 30.0, "Send Game Diagnostics", false, None, ClickAct::SendDiagnostics);
        self.btn(ui, x + 378.0, r3 + 136.0, 130.0, 30.0, "Open Logs", false, None, ClickAct::OpenGameDir);
    }

    fn apply_action(&mut self, act: ClickAct, event_loop: &ActiveEventLoop) {
        self.auto_join_at = None;
        match act {
            ClickAct::Nav(p) => {
                if self.page != p {
                    self.page_changed_at = Instant::now();
                }
                self.page = p;
                self.scroll = 0.0;
                self.focus = EditField::None;
                if p == NavPage::Shaders {
                    self.refresh_shader_packs();
                } else if p == NavPage::Mods {
                    self.refresh_content_cache();
                } else if p == NavPage::Store {
                    self.refresh_store_records_cache();
                } else if p == NavPage::Instances {
                    self.cached_active_instance_id =
                        horizon_client::instances::active_id(&self.root_home);
                } else if p == NavPage::Skins {
                    self.refresh_skins_cache();
                }
            }
            ClickAct::PlaySmp => self.try_launch(true, event_loop),
            ClickAct::LaunchMenu => self.try_launch(false, event_loop),
            ClickAct::RetryInstall => self.start_install(self.pending_launch.or(Some(true))),
            ClickAct::ToggleAutoJoin => {
                self.cfg.auto_join_smp = !self.cfg.auto_join_smp;
                self.cfg.save(&self.home);
            }
            ClickAct::CancelAutoJoin => self.auto_join_at = None,
            ClickAct::FocusField(f) => self.focus = f,
            ClickAct::OpenGameDir => freedom_pc::open_folder(&self.home),
            ClickAct::BrowseResources => {
                if let Some(p) = freedom_pc::pick_folder("Select Minecraft 26.3 game files folder") {
                    let chosen = freedom_pc::resolve_resources_dir(&p, &p.display().to_string());
                    self.cfg.custom_resources_path = p.display().to_string();
                    self.resources_dir = chosen.clone();
                    self.cfg.save(&self.home);
                    if let Some(valid) = chosen {
                        self.cfg.custom_resources_path = valid.display().to_string();
                        self.cfg.save(&self.home);
                        self.install_error = None;
                        self.show_toast("Verified & linked Minecraft 26.3 files!", EMERALD);
                    } else {
                        let reason = freedom_pc::verify_resources_dir(&p)
                            .err()
                            .unwrap_or_else(|| "Folder missing required Minecraft 26.3 files".to_owned());
                        self.show_toast(reason, CORAL);
                    }
                }
            }
            ClickAct::SetShaderPack(name) => {
                self.cfg.shader_pack = name.clone();
                let _ = std::fs::remove_file(
                    self.home
                        .join("shaderpacks")
                        .join(freedom_pc::SHADER_ERROR_FILE),
                );
                self.shader_error_cached = None;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
                if name.is_empty() {
                    self.show_toast("Shaders turned OFF (Vanilla)", TEXT_SEC);
                } else {
                    self.show_toast(format!("Active shader: {name}"), EMERALD);
                }
            }
            ClickAct::SetShaderTier(_) | ClickAct::SetShaderStyle(_) => {
                self.cfg.shader_pack = if self.home.join("shaderpacks/golden_hour.hshader").is_file() {
                    "golden_hour.hshader".to_owned()
                } else {
                    String::new()
                };
                self.cfg.save(&self.home);
                self.show_toast("Legacy fake shader presets were removed; using Golden Hour / OFF.", SKY);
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
            ClickAct::OpenShaderDir => {
                freedom_pc::open_folder(&self.home.join("shaderpacks"));
                self.refresh_shader_packs();
            }
            ClickAct::ImportShader => {
                if let Some(p) = freedom_pc::pick_shader_file("Import shader pack (.zip or .hshader)") {
                    self.import_file(&p);
                }
            }
            ClickAct::RefreshShaders => {
                self.refresh_shader_packs();
                self.show_toast(format!("Found {} shader pack(s)", self.shader_packs.len()), SKY);
            }
            ClickAct::ToggleMod(id) => {
                if let Some(pos) = self.cfg.enabled_mods.iter().position(|m| m == &id) {
                    self.cfg.enabled_mods.remove(pos);
                } else {
                    self.cfg.enabled_mods.push(id);
                }
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleInstalledMod(id) => {
                let mut list = horizon_client::mod_list::ModList::load(&self.home);
                if !list.enabled.remove(&id) {
                    list.enabled.insert(id.clone());
                }
                list.save(&self.home);
                self.cached_enabled_mods = list.enabled;
                self.show_toast(format!("Mod {} toggled", id), SKY);
            }
            ClickAct::ImportMod => {
                if let Some(p) = freedom_pc::pick_file("Import Freedom Mod (.hmod)", "hmod") {
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        let dir = self.home.join("horizon-mods");
                        let _ = std::fs::create_dir_all(&dir);
                        match std::fs::copy(&p, dir.join(name)) {
                            Ok(_) => {
                                self.refresh_content_cache();
                                self.show_toast(format!("Imported mod {name}"), EMERALD);
                            }
                            Err(e) => self.show_toast(format!("Import failed: {e}"), CORAL),
                        }
                    }
                }
            }
            ClickAct::ImportPack => {
                if let Some(p) = freedom_pc::pick_file("Import resource pack (.zip)", "zip") {
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        let dir = self.home.join("resourcepacks");
                        let _ = std::fs::create_dir_all(&dir);
                        match std::fs::copy(&p, dir.join(name)) {
                            Ok(_) => {
                                self.refresh_content_cache();
                                self.show_toast(format!("Imported resource pack {name}"), EMERALD);
                            }
                            Err(e) => self.show_toast(format!("Import failed: {e}"), CORAL),
                        }
                    }
                }
            }
            ClickAct::DeleteMod(name) => {
                if !name.contains('/') && !name.contains('\\') {
                    let p = self.home.join("horizon-mods").join(&name);
                    let ok = if p.is_dir() { std::fs::remove_dir_all(&p).is_ok() } else { std::fs::remove_file(&p).is_ok() };
                    self.refresh_content_cache();
                    self.show_toast(if ok { format!("Deleted {name}") } else { format!("Could not delete {name}") }, if ok { SKY } else { CORAL });
                }
            }
            ClickAct::DeletePack(name) => {
                if !name.contains('/') && !name.contains('\\') {
                    let p = self.home.join("resourcepacks").join(&name);
                    let ok = if p.is_dir() { std::fs::remove_dir_all(&p).is_ok() } else { std::fs::remove_file(&p).is_ok() };
                    if ok {
                        let opt_path = self.home.join("options.txt");
                        let mut opts = horizon_client::settings::Settings::load(&opt_path);
                        opts.resource_packs.retain(|x| x != &format!("file/{name}"));
                        opts.save(&opt_path);
                    }
                    self.refresh_content_cache();
                    self.show_toast(if ok { format!("Deleted {name}") } else { format!("Could not delete {name}") }, if ok { SKY } else { CORAL });
                }
            }
            ClickAct::TogglePack(name) => {
                let opt_path = self.home.join("options.txt");
                let mut opts = horizon_client::settings::Settings::load(&opt_path);
                let id = format!("file/{name}");
                if let Some(pos) = opts.resource_packs.iter().position(|x| x == &id) {
                    opts.resource_packs.remove(pos);
                    opts.save(&opt_path);
                    self.show_toast(format!("Disabled {name}"), SKY);
                } else {
                    opts.resource_packs.push(id);
                    opts.save(&opt_path);
                    self.show_toast(format!("Enabled {name}"), EMERALD);
                }
                self.cached_enabled_packs = opts.resource_packs;
            }
            ClickAct::MovePack(name, dir) => {
                let opt_path = self.home.join("options.txt");
                let mut opts = horizon_client::settings::Settings::load(&opt_path);
                let id = format!("file/{name}");
                if let Some(pos) = opts.resource_packs.iter().position(|x| x == &id) {
                    let files: Vec<usize> = opts.resource_packs.iter().enumerate()
                        .filter(|(_, x)| x.starts_with("file/"))
                        .map(|(i, _)| i)
                        .collect();
                    if let Some(order) = files.iter().position(|&i| i == pos) {
                        let other = if dir < 0 { order.checked_sub(1) } else { (order + 1 < files.len()).then_some(order + 1) };
                        if let Some(other) = other {
                            opts.resource_packs.swap(pos, files[other]);
                            opts.save(&opt_path);
                            self.show_toast(format!("Moved {name}"), SKY);
                        }
                    }
                }
                self.cached_enabled_packs = opts.resource_packs;
            }
            ClickAct::StoreKind(k) => {
                self.store.kind = k;
                let q = self.store_query.clone();
                self.store.search(k, q);
            }
            ClickAct::StoreSearch => {
                let q = self.store_query.clone();
                self.store.search(self.store.kind, q);
            }
            ClickAct::StoreHorizon => {
                self.store.search_horizon(self.store.kind);
            }
            ClickAct::StoreInstall(project) => {
                let home = self.home.clone();
                self.store.install(&home, project);
            }
            ClickAct::StoreUninstall(id) => {
                match freedom_pc::store::uninstall(&self.home, &id) {
                    Ok(msg) => {
                        self.refresh_store_records_cache();
                        self.refresh_content_cache();
                        self.refresh_shader_packs();
                        self.show_toast(msg, EMERALD);
                    }
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::StoreCheckUpdates => self.store.check_updates(&self.home),
            ClickAct::InstanceCreate => {
                match horizon_client::instances::create(&self.root_home, &self.instance_input, None) {
                    Ok(inst) => {
                        self.instance_input.clear();
                        self.instances = horizon_client::instances::ensure(&self.root_home);
                        self.show_toast(format!("Created instance {}", inst.name), EMERALD);
                    }
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::InstanceClone => {
                let active = horizon_client::instances::active_id(&self.root_home);
                let name = if self.instance_input.trim().is_empty() {
                    let base = horizon_client::instances::find(&self.root_home, &active)
                        .map(|i| i.name)
                        .unwrap_or_else(|| "Instance".to_owned());
                    format!("{base} Copy")
                } else {
                    self.instance_input.clone()
                };
                match horizon_client::instances::create(&self.root_home, &name, Some(&active)) {
                    Ok(inst) => {
                        self.instance_input.clear();
                        self.instances = horizon_client::instances::ensure(&self.root_home);
                        self.show_toast(format!("Cloned into {}", inst.name), EMERALD);
                    }
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::InstanceRename => {
                let active = horizon_client::instances::active_id(&self.root_home);
                match horizon_client::instances::rename(&self.root_home, &active, &self.instance_input) {
                    Ok(()) => {
                        self.instance_input.clear();
                        self.instances = horizon_client::instances::ensure(&self.root_home);
                        self.show_toast("Instance renamed", EMERALD);
                    }
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::InstanceSwitch(id) => {
                match horizon_client::instances::switch(&self.root_home, &id) {
                    Ok(new_home) => {
                        self.cfg.save(&self.home);
                        self.home = new_home;
                        self.cfg = PcConfig::load(&self.home);
                        self.instance_input.clear();
                        self.focus = EditField::None;
                        self.instances = horizon_client::instances::ensure(&self.root_home);
                        self.cached_active_instance_id = id;
                        self.refresh_shader_packs();
                        self.refresh_content_cache();
                        self.refresh_store_records_cache();
                        self.refresh_skins_cache();
                        self.show_toast("Instance switched", EMERALD);
                    }
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::InstanceDelete(id) => {
                match horizon_client::instances::delete(&self.root_home, &id) {
                    Ok(new_active) => {
                        let active_home = horizon_client::instances::instance_home(&self.root_home, &new_active);
                        if active_home != self.home {
                            self.cfg.save(&self.home);
                            self.home = active_home;
                            self.cfg = PcConfig::load(&self.home);
                        }
                        self.instances = horizon_client::instances::ensure(&self.root_home);
                        self.cached_active_instance_id = new_active;
                        self.refresh_shader_packs();
                        self.refresh_content_cache();
                        self.refresh_store_records_cache();
                        self.refresh_skins_cache();
                        self.show_toast("Instance deleted", SKY);
                    }
                    Err(e) => self.show_toast(e, CORAL),
                }
            }
            ClickAct::InstanceOpenFolder => freedom_pc::open_folder(&self.home),
            ClickAct::OpenModsDir => freedom_pc::open_folder(&self.home.join("horizon-mods")),
            ClickAct::OpenPacksDir => freedom_pc::open_folder(&self.home.join("resourcepacks")),
            ClickAct::SetSkinGroup(i) => {
                self.skin_group = i.min(SKIN_GROUPS.len() - 1);
                self.refresh_skins_cache();
            }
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
            ClickAct::ToggleEntityCulling => {
                self.cfg.entity_culling = !self.cfg.entity_culling;
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleShadowCache => {
                self.cfg.shadow_cache = !self.cfg.shadow_cache;
                self.cfg.save(&self.home);
            }
            ClickAct::ToggleFloatingHubBtn => {
                self.cfg.show_floating_hub_btn = !self.cfg.show_floating_hub_btn;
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
            ClickAct::ApplyMaxFpsPreset => {
                let low_ram = freedom_pc::is_low_ram_pc();
                let integrated = self.active_gpu_is_integrated();
                self.cfg.graphics_api = "auto".to_owned();
                self.cfg.shader_pack = String::new();
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                // Keep 100% native scale so desktop OpenGL/iGPUs skip the offscreen world_post FBO pass.
                self.cfg.render_scale = 100;
                if low_ram || integrated {
                    self.cfg.present_mode = "fifo".to_owned();
                    self.cfg.max_fps = if low_ram { 60 } else { 120 };
                } else {
                    self.cfg.present_mode = "immediate".to_owned();
                    self.cfg.max_fps = 0;
                }
                self.cfg.render_distance = if low_ram { 5 } else { 8 };
                self.cfg.simulation_distance = if low_ram { 5 } else { 8 };
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.pipeline_cache = true;
                self.cfg.perf_profile_version = 6;
                self.cfg.save(&self.home);
                let msg = if low_ram || integrated {
                    format!("MAX FPS safe mode (Vanilla, FIFO, {} FPS cap)", self.cfg.max_fps)
                } else {
                    "MAX FPS enabled (Vanilla, 100% Native, Immediate, Uncapped)".to_owned()
                };
                self.show_toast(msg, EMERALD);
            }
            ClickAct::ApplyLowRamPreset => {
                self.cfg.graphics_api = "auto".to_owned();
                self.cfg.shader_pack = String::new();
                self.cfg.shader_tier = 0;
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                // Keep 100% native scale + FIFO 60 FPS + Vanilla (prevents stalls on 4-6 GB iGPUs).
                self.cfg.render_scale = 100;
                self.cfg.present_mode = "fifo".to_owned();
                self.cfg.max_fps = 60;
                self.cfg.render_distance = 5;
                self.cfg.simulation_distance = 5;
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.show_corner_minimap = false;
                self.cfg.pipeline_cache = true;
                self.cfg.perf_profile_version = 6;
                self.cfg.save(&self.home);
                self.show_toast("Applied 4-6 GB Safe Preset (Vanilla, 100% Native, FIFO 60 FPS, RD 5)", EMERALD);
            }
            ClickAct::ApplyAutoPreset => {
                let ram_gb = Self::hardware_ram_gb();
                self.apply_preset_profile("auto");
                self.show_toast(
                    format!("Auto preset applied for {ram_gb} GB RAM PC (you can retune below)"),
                    EMERALD,
                );
            }
            ClickAct::ApplyPotatoPreset => self.apply_preset_profile("potato"),
            ClickAct::ApplyBalancedPreset => self.apply_preset_profile("balanced"),
            ClickAct::ApplyUltraPreset => self.apply_preset_profile("ultra"),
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
                let low_ram = freedom_pc::is_low_ram_pc();
                self.cfg.graphics_api = "auto".to_owned();
                self.cfg.shader_pack = String::new();
                self.cfg.shader_tier = 0;
                self.cfg.waving_world = false;
                self.cfg.bloom = false;
                self.cfg.render_scale = 100;
                self.cfg.present_mode = "fifo".to_owned();
                self.cfg.max_fps = if low_ram { 60 } else { 120 };
                self.cfg.render_distance = if low_ram { 6 } else { 8 };
                self.cfg.simulation_distance = if low_ram { 6 } else { 8 };
                self.cfg.entity_culling = true;
                self.cfg.shadow_cache = true;
                self.cfg.pipeline_cache = true;
                self.cfg.perf_profile_version = 6;
                self.cfg.write_native_shader_options(&self.home.join("shaderpacks"));
                self.cfg.save(&self.home);
                let msg = format!(
                    "Smooth iGPU mode (Vanilla, FIFO {} FPS cap, 100% Native)",
                    self.cfg.max_fps
                );
                self.show_toast(msg, EMERALD);
            }
            ClickAct::CycleMicDevice => {
                if self.mic_devices.is_empty() {
                    let mic_tx = self.mic_tx.clone();
                    let _ = std::thread::Builder::new()
                        .name("freedom-pc-mics".into())
                        .spawn(move || {
                            let _ = mic_tx.send(voice::list_input_devices());
                        });
                    self.show_toast("Scanning microphones in background...", ACCENT);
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
            ClickAct::ToggleNoiseCancel => {
                self.cfg.voice_noise_cancel = !self.cfg.voice_noise_cancel;
                self.cfg.save(&self.home);
                self.show_toast(
                    if self.cfg.voice_noise_cancel { "Noise Cancellation ON" } else { "Noise Cancellation OFF" },
                    if self.cfg.voice_noise_cancel { EMERALD } else { TEXT_SEC },
                );
            }
            ClickAct::SetVoiceNrMode(mode) => {
                self.cfg.voice_nr_mode = mode.min(1);
                self.cfg.save(&self.home);
                let mode_enum = voice::VoiceNrMode::from_u8(self.cfg.voice_nr_mode);
                let msg = if mode_enum.is_aggressive() {
                    "Voice NR: Aggressive (strong fan/AC suppression)"
                } else {
                    "Voice NR: Clear / Studio (natural voice)"
                };
                self.show_toast(msg, EMERALD);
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
                self.update_msg = None;
                self.update_progress = None;
                self.update_started_at = None;
                self.update_visual_pct = 0.0;
                self.update_modal_dismissed = false;
                self.show_toast("Checking freedom-smp-config...", SKY);
            }
            ClickAct::DismissUpdateModal => {
                if !self.update_busy {
                    self.update_modal_dismissed = true;
                    self.dirty = true;
                }
            }
            ClickAct::InstallUpdate => {
                if self.update_busy {
                    self.show_toast("Update download is already running...", SKY);
                    return;
                }
                let Some(rc) = self.remote_cfg.clone() else {
                    self.show_toast("No remote update info yet — click Check Again", CORAL);
                    return;
                };
                let Some((url, sha)) = rc.platform_update_asset() else {
                    self.show_toast("No update archive listed for this platform", CORAL);
                    return;
                };
                self.update_busy = true;
                self.update_modal_dismissed = false;
                self.update_started_at = Some(Instant::now());
                self.update_visual_pct = 0.02;
                self.update_last_anim_at = Instant::now();
                self.update_msg = Some(format!("Connecting to download PC v{}...", rc.pc_version));
                self.update_progress = Some(freedom_pc::updater::UpdateProgress {
                    stage: freedom_pc::updater::UpdateStage::Connecting,
                    downloaded: 0,
                    total: 0,
                });
                let (tx, rx) = mpsc::channel();
                let (ptx, prx) = mpsc::channel();
                self.update_rx = Some(rx);
                self.update_prog_rx = Some(prx);
                let version = rc.pc_version.clone();
                self.show_toast("Downloading update...", SKY);
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-update".into())
                    .spawn(move || {
                        let res = freedom_pc::updater::prepare_update_with_progress(
                            &url,
                            &sha,
                            &version,
                            &mut |p| {
                                let _ = ptx.send(p);
                            },
                        );
                        let _ = tx.send(res);
                    });
            }
            ClickAct::SendDiagnostics => {
                let home = self.home.clone();
                let host = self.cfg.security_udp_host.clone();
                let port = self.cfg.security_udp_port;
                let user = self.cfg.username.clone();
                let gpu = self.renderer.as_ref().map_or_else(String::new, |r| r.info.name.clone());
                let backend = self.renderer.as_ref().map_or_else(String::new, |r| format!("{:?}", r.info.backend));
                let shader = self.cfg.shader_pack.clone();
                let rd = self.cfg.render_distance;
                let scale = self.cfg.render_scale;
                let pm = self.cfg.present_mode.clone();
                let ram_gb = Self::hardware_ram_gb();
                let profile = if ram_gb > 0 && ram_gb <= 3 {
                    "2GB-Lite"
                } else if ram_gb > 0 && ram_gb <= 6 {
                    "Balanced"
                } else if ram_gb >= 12 {
                    "12GB-Ultra"
                } else {
                    "Auto"
                };
                let shader_err = self
                    .shader_error()
                    .unwrap_or_default()
                    .replace('\\', " ")
                    .replace('"', " ")
                    .replace(['\n', '\r'], " ");
                let cpu = freedom_pc::detect_cpu_model().replace('"', "'");
                let perf = format!(
                    "{{\"source\":\"launcher-diagnostics\",\"ram_profile\":\"{profile}\",\"ram_total_gb\":{ram_gb},\"cpu\":\"{cpu}\",\"cores\":{},\"shader_error\":\"{}\",\"packs\":{},\"last_crash\":{}}}",
                    freedom_pc::detect_cpu_cores(),
                    shader_err.chars().take(300).collect::<String>(),
                    self.shader_packs.len(),
                    self.last_crash.is_some(),
                );
                self.show_toast("Sending game diagnostics (specs + logs + settings)...", EMERALD);
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-diagnostics".into())
                    .spawn(move || {
                        let _ = net_api::send_user_feedback(
                            &home, &host, port, &user, &gpu, &backend, &shader,
                            rd, scale, &pm, "Other", "Automatic game diagnostics report", &perf,
                        );
                    });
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
            ClickAct::SetFeedbackCat(i) => {
                self.feedback_cat = i.min(4);
                self.dirty = true;
            }
            ClickAct::SendFeedback => {
                let comment = self.feedback_comment.trim().to_owned();
                if comment.is_empty() {
                    self.show_toast("Please write a short comment first.", CORAL);
                    return;
                }
                let cats = ["FPS / Lag", "Crash", "Voice", "Graphics", "Other"];
                let cat = cats.get(self.feedback_cat as usize).copied().unwrap_or("Other").to_owned();
                let home = self.home.clone();
                let host = self.cfg.security_udp_host.clone();
                let port = self.cfg.security_udp_port;
                let user = self.cfg.username.clone();
                let gpu = self.renderer.as_ref().map_or_else(String::new, |r| r.info.name.clone());
                let backend = self.renderer.as_ref().map_or_else(String::new, |r| format!("{:?}", r.info.backend));
                let shader = self.cfg.shader_pack.clone();
                let rd = self.cfg.render_distance;
                let scale = self.cfg.render_scale;
                let pm = self.cfg.present_mode.clone();
                self.feedback_comment.clear();
                self.focus = EditField::None;
                self.show_toast("Sending feedback & specs...", EMERALD);
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-feedback".into())
                    .spawn(move || {
                        let _ = net_api::send_user_feedback(
                            &home, &host, port, &user, &gpu, &backend, &shader,
                            rd, scale, &pm, &cat, &comment, "",
                        );
                    });
            }
        }
    }

    fn import_file(&mut self, path: &Path) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "hshader" || ext == "zip" {
            match freedom_pc::import_shader_pack(&self.home, path) {
                Ok((fname, is_java)) => {
                    self.cfg.shader_pack = fname.clone();
                    self.cfg.save(&self.home);
                    self.refresh_shader_packs();
                    let kind = if is_java { "Java shader" } else { "Native shader" };
                    self.show_toast(format!("{kind} imported & enabled: {fname}"), EMERALD);
                }
                Err(e) => self.show_toast(e, CORAL),
            }
        } else if ext == "png" {
            match skins::import_custom_skin(&self.home, path) {
                Ok(id) => {
                    self.faces.clear();
                    self.cfg.skin_id = id.clone();
                    self.cfg.save(&self.home);
                    self.refresh_skins_cache();
                    if let Ok(bytes) = skins::apply_active_skin(&self.home, &self.cfg.username, &id, &self.cfg.skin_model) {
                        self.sync_skin_bg(bytes);
                    }
                    self.show_toast("Custom skin imported!", EMERALD);
                }
                Err(e) => self.show_toast(e, CORAL),
            }
        }
    }

    /// Message shown instead of the launcher when the remote kill switch is on,
    /// or `force_update` requires a newer PC build.
    fn block_reason(&self) -> Option<String> {
        let rc = self.remote_cfg.as_ref()?;
        if rc.kill_switch {
            return Some(rc.kill_switch_message.clone());
        }
        if rc.force_update && rc.update_available {
            return Some(format!(
                "Update required: PC v{} is available. Click Download & Install Update below.",
                rc.pc_version
            ));
        }
        None
    }

    fn try_launch(&mut self, join_smp: bool, event_loop: &ActiveEventLoop) {
        if let Some(msg) = self.block_reason() {
            self.show_toast(msg, CORAL);
            self.page = NavPage::Updates;
            return;
        }
        if let Some(res) = self.resources_dir.clone() {
            self.outcome = LaunchOutcome::Launch {
                join_smp,
                resources: res,
            };
            event_loop.exit();
        } else if self.installing {
            self.pending_launch = Some(join_smp);
            self.show_toast("Downloading game files — will launch automatically!", SKY);
        } else {
            self.start_install(Some(join_smp));
        }
    }

    fn draw(&mut self) {
        if self.update_progress.is_some() {
            self.advance_update_visual_pct();
        }
        let mut batch = Self::ui_batch(self.size());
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
        if self.renderer.is_none() {
            return;
        }
        if !self.logged_backend {
            self.logged_backend = true;
            let (gpu_name, backend_str, driver_str) = {
                let r = self.renderer.as_ref().unwrap();
                (
                    r.info.name.clone(),
                    format!("{:?}", r.info.backend),
                    r.info.driver.clone(),
                )
            };
            // Windows AMD / Intel integrated GPUs: persist detected GPU name and safe
            // FIFO pacing asynchronously (never block the render thread with disk I/O).
            let mut gpu_profile_patch: Option<serde_json::Value> = None;
            if cfg!(windows)
                && self.cfg.graphics_api == "auto"
                && freedom_pc::gpu_name_is_amd_integrated(&gpu_name)
                && freedom_pc::read_gpu_profile(&self.home)
                    .get("prefer_backend")
                    .and_then(|v| v.as_str())
                    .is_none()
            {
                gpu_profile_patch = Some(serde_json::json!({
                    "prefer_backend": "dx12",
                    "present_mode": "fifo",
                    "auto_detected": true,
                    "gpu": gpu_name,
                }));
                self.show_toast(
                    "AMD iGPU detected: DX12 + VSync (120 FPS cap) set for next launch",
                    SKY,
                );
            } else if freedom_pc::should_default_fifo(&gpu_name, &backend_str) {
                gpu_profile_patch = Some(serde_json::json!({
                    "present_mode": "fifo",
                    "auto_detected": true,
                    "gpu": gpu_name,
                }));
            } else if !gpu_name.trim().is_empty() {
                gpu_profile_patch = Some(serde_json::json!({
                    "gpu": gpu_name,
                }));
            }
            if let Some(patch) = gpu_profile_patch {
                let home = self.home.clone();
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-gpu-profile".into())
                    .spawn(move || {
                        freedom_pc::update_gpu_profile(&home, patch);
                    });
            }
            log::info!(
                "[FreedomPC] v{LAUNCHER_VERSION} backend={backend_str} gpu=\"{gpu_name}\" driver=\"{driver_str}\" shader=\"{}\" ram_mb={} total_ram_mb={}",
                self.shader_check_text,
                freedom_pc::current_ram_mb(),
                freedom_pc::system_total_ram_mb(),
            );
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
        let Some(renderer) = &mut self.renderer else {
            return;
        };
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
        let monitor = event_loop.primary_monitor().map(|m| {
            let s = m.size();
            (s.width, s.height, m.scale_factor())
        });
        let attrs = Window::default_attributes()
            .with_title("Freedom SMP Launcher — PC Edition")
            .with_window_icon(horizon_client::window::icon())
            .with_inner_size(Self::fit_window_size(monitor))
            .with_min_inner_size(winit::dpi::LogicalSize::new(720.0, 480.0));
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
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y * 30.0,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                self.scroll = (self.scroll - dy).clamp(0.0, 2000.0);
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
                let batch = Self::ui_batch(self.size());
                let cursor = (
                    self.pointer.0 as f32 / batch.scale,
                    self.pointer.1 as f32 / batch.scale,
                );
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
                        EditField::ResourcesPath => 260,
                        EditField::FeedbackComment => 500,
                        EditField::StoreQuery => 80,
                        EditField::InstanceName => 32,
                        EditField::None => unreachable!(),
                    };
                    let is_paste =
                        self.ctrl_held && event.physical_key == PhysicalKey::Code(KeyCode::KeyV);
                    let target = match self.focus {
                        EditField::Username => &mut self.cfg.username,
                        EditField::ResourcesPath => &mut self.cfg.custom_resources_path,
                        EditField::FeedbackComment => &mut self.feedback_comment,
                        EditField::StoreQuery => &mut self.store_query,
                        EditField::InstanceName => &mut self.instance_input,
                        EditField::None => unreachable!(),
                    };
                    if event.physical_key == PhysicalKey::Code(KeyCode::Backspace) {
                        target.pop();
                    } else if event.physical_key == PhysicalKey::Code(KeyCode::Enter) {
                        if self.focus == EditField::StoreQuery {
                            let q = self.store_query.clone();
                            let k = self.store.kind;
                            self.store.search(k, q);
                        }
                        if !matches!(self.focus, EditField::FeedbackComment | EditField::StoreQuery | EditField::InstanceName) {
                            self.cfg.save(&self.home);
                        }
                        if self.focus == EditField::ResourcesPath {
                            let raw = self.cfg.custom_resources_path.trim().trim_matches('"').to_owned();
                            let found = freedom_pc::resolve_resources_dir(Path::new(&raw), &raw);
                            self.resources_dir = found.clone();
                            if let Some(valid) = found {
                                self.cfg.custom_resources_path = valid.display().to_string();
                                self.cfg.save(&self.home);
                                self.install_error = None;
                                self.show_toast("Verified & linked Minecraft 26.3 files!", EMERALD);
                            } else {
                                let err = freedom_pc::verify_resources_dir(Path::new(&raw))
                                    .err()
                                    .unwrap_or_else(|| "Folder missing required Minecraft 26.3 files".to_owned());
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
        if let Some(join_smp) = self.poll_bg() {
            self.try_launch(join_smp, event_loop);
            return;
        }
        let animating_page = self.page_changed_at.elapsed() < Duration::from_millis(280);
        let animating_update = self.update_busy || self.update_progress.is_some();
        if self.installing
            || animating_page
            || animating_update
            || self.store.busy
            || self.store.loading
        {
            self.dirty = true;
        }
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
            let java_packs = self
                .shader_packs
                .iter()
                .filter(|p| p.kind == ShaderKind::Classic)
                .count();
            println!(
                "[FreedomPC][SmokeTest] PASS version={LAUNCHER_VERSION} backend={backend} gpu=\"{gpu}\" fps={:.1} frames={} ram_mb={} total_ram_mb={} shader=\"{}\" skins={} mics={} engine_data={} res_ready={} java_packs={}",
                self.fps.max(self.frames as f32 / self.started.elapsed().as_secs_f32().max(0.1)),
                self.frames,
                freedom_pc::current_ram_mb(),
                freedom_pc::system_total_ram_mb(),
                self.shader_check_text,
                skins::BUNDLED_SKINS.len(),
                self.mic_devices.len(),
                freedom_pc::has_engine_data(&self.home),
                self.resources_dir.is_some(),
                java_packs,
            );
            event_loop.exit();
            return;
        }
        if !self.smoke_test && self.last_perf_hb.elapsed() >= Duration::from_secs(5) {
            self.last_perf_hb = Instant::now();
            let host = self.cfg.security_udp_host.clone();
            let port = self.cfg.security_udp_port;
            if !host.trim().is_empty() && port > 0 {
                let user = self.cfg.username.clone();
                let gpu = self.renderer.as_ref().map_or_else(String::new, |r| r.info.name.clone());
                let backend = self.renderer.as_ref().map_or_else(String::new, |r| format!("{:?}", r.info.backend));
                let fps = self.fps;
                let rd = self.cfg.render_distance;
                let scale = self.cfg.render_scale;
                let pm = self.cfg.present_mode.clone();
                let shader = self.cfg.shader_pack.clone();
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-hb".into())
                    .spawn(move || {
                        let _ = net_api::send_launcher_perf_heartbeat(
                            &host, port, &user, "LAUNCHER", "Pre-Game Launcher",
                            &gpu, &backend, fps, rd, scale, &pm, &shader,
                        );
                    });
            }
        }
        // Apply a downloaded update: spawn the swap helper, then exit this process.
        if let Some(update) = self.pending_update_restart.take() {
            match freedom_pc::updater::launch_swap_and_restart(&update) {
                Ok(()) => {
                    log::info!("[FreedomPC] Update v{} staged; restarting via swap helper", update.version);
                    event_loop.exit();
                    return;
                }
                Err(e) => {
                    self.update_msg = Some(format!("Update staged, but restart failed: {e}"));
                    self.update_progress = None;
                    self.show_toast(format!("Update restart failed: {e}"), CORAL);
                }
            }
        }
        // Only redraw when state changed (or installing / smoke test) — zero idle burn on 4 GB PCs!
        if (self.dirty || self.smoke_test)
            && let Some(w) = &self.window
        {
            w.request_redraw();
        }
        let wait_ms = if self.smoke_test || animating_page || animating_update {
            16
        } else if self.installing {
            50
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

//! Horizon: native Rust client for Minecraft Java Edition 26.3 gameplay.
#![forbid(unsafe_code)]
#![cfg_attr(
    all(windows, not(debug_assertions), feature = "desktop-voice"),
    windows_subsystem = "windows"
)]
mod game;

use horizon_client::{crash, logging};

#[global_allocator]
static ALLOCATOR: horizon_threads::Allocator = horizon_threads::Allocator;

/// The mod API level this game serves, kept in the program for the launcher
/// to read without running it (`horizon_mods::api_level::MARK`). `main`
/// reads it, so the linker keeps it.
static MOD_API_LEVEL: [u8; 27] = horizon_mods::api_level::MARK;

fn main() {
    horizon_client::mod_api::install_runtime_hooks(Default::default());
    horizon_threads::configure_allocator();
    std::hint::black_box(&MOD_API_LEVEL);
    horizon_client::telemetry::mark_start();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let game_args = args.iter().take_while(|a| *a != "--dedicated");
    let help = game_args
        .clone()
        .any(|a| a == "--help" || a == "-h" || a == "--launch-api");
    // --home before the log opens in it.
    if let Some(dir) = game_args.clone().skip_while(|a| *a != "--home").nth(1) {
        logging::set_game_home(std::path::absolute(dir).unwrap_or_else(|_| dir.into()));
    }
    // The dedicated server logs in its own folder (--game-dir's), as vanilla's does; the game in its home.
    let (home, side, thread) = if args.iter().any(|a| a == "--dedicated") {
        let folder = game_args
            .clone()
            .skip_while(|a| *a != "--game-dir" && *a != "--gameDir")
            .nth(1)
            .and_then(|dir| std::path::absolute(dir).ok())
            .unwrap_or_else(|| ".".into());
        (folder, "server", "Server thread")
    } else {
        (logging::game_home(), "client", "Render thread")
    };
    let startup_clock = std::time::Instant::now();
    if !help {
        logging::init(&home, thread);
        // The log's first line names the build, so a bug report that carries the log says which one it was.
        log::info!("Horizon {}", crash::version());
        crash::install(home.clone(), side);
        if side == "client" {
            install_startup_panic_guard(home.clone(), startup_clock);
        }
    }
    raise_open_file_limit();
    if let Err(error) = game::run() {
        // A bad command line is the caller's mistake, not a crash: no report.
        let usage = error.is::<game::UsageError>();
        log::error!("Horizon: {error}");
        logging::flush();
        // The report's path is the last line on stderr (crash::SAVED_LINE).
        if !help && !usage {
            crash::report_error(&home, side, &*error);
            if side == "client" {
                handle_startup_failure(&home, startup_clock, &error.to_string(), false);
            }
        }
        // Started from Explorer, the console window closes with the game:
        // keep the message on screen until it is read.
        #[cfg(windows)]
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            eprintln!("Press Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        std::process::exit(if usage {
            game::exit_code::USAGE
        } else {
            game::exit_code::ERROR
        });
    }
    if !help && side == "client" && startup_clock.elapsed() >= std::time::Duration::from_secs(15) {
        clear_startup_crash_count(&home);
    }
    logging::flush();
}

static STARTUP_POPUP_SHOWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn install_startup_panic_guard(home: std::path::PathBuf, startup_clock: std::time::Instant) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        prev(info);
        if startup_clock.elapsed() < std::time::Duration::from_secs(15) {
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("Unexpected panic during startup");
            let loc = info
                .location()
                .map(|l| format!(" at {}:{}", l.file(), l.line()))
                .unwrap_or_default();
            handle_startup_failure(&home, startup_clock, &format!("panic: {msg}{loc}"), true);
        }
    }));
}

fn handle_startup_failure(
    home: &std::path::Path,
    startup_clock: std::time::Instant,
    message: &str,
    is_panic: bool,
) {
    let elapsed_s = startup_clock.elapsed().as_secs_f32();
    let early = elapsed_s < 15.0;
    let recovery = update_gpu_profile_on_startup_failure(home, message, early);
    let log_path = home.join("logs").join("startup_error.txt");
    let _ = std::fs::create_dir_all(home.join("logs"));
    let version = {
        #[cfg(not(target_os = "android"))]
        {
            horizon_client::freedom_pc::LAUNCHER_VERSION
        }
        #[cfg(target_os = "android")]
        {
            crash::version()
        }
    };
    let ts_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = format!(
        "Freedom SMP Launcher v{version} — Startup Failure\n\
         Timestamp (unix): {ts_epoch}\n\
         Kind: {}\n\
         Elapsed: {elapsed_s:.2}s\n\
         Recovery: {recovery}\n\
         Error:\n{message}\n",
        if is_panic { "PANIC" } else { "ERROR" }
    );
    let _ = std::fs::write(&log_path, &body);
    let _ = recovery;
    #[cfg(windows)]
    if !STARTUP_POPUP_SHOWN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let popup_text = format!(
            "Freedom SMP Launcher failed to start.\n\n\
             Error: {}\n\n\
             Recovery: {recovery}\n\
             Log saved to:\n{}",
            message.chars().take(600).collect::<String>(),
            log_path.display()
        );
        show_windows_error_popup("Freedom SMP Launcher — Startup Error", &popup_text);
    }
    #[cfg(not(windows))]
    let _ = STARTUP_POPUP_SHOWN.load(std::sync::atomic::Ordering::Relaxed);
}

fn update_gpu_profile_on_startup_failure(
    home: &std::path::Path,
    message: &str,
    early: bool,
) -> String {
    #[cfg(not(target_os = "android"))]
    {
        let mut cur = horizon_client::freedom_pc::read_gpu_profile(home);
        let now_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let prev_epoch = cur["last_startup_crash_epoch_s"].as_u64().unwrap_or(0);
        let prev_count = if now_epoch.saturating_sub(prev_epoch) <= 300 {
            cur["startup_crash_count"].as_u64().unwrap_or(0)
        } else {
            0
        };
        let prev_backend = cur["prefer_backend"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let new_count = if early { prev_count + 1 } else { prev_count };
        let recovery = if let Some(obj) = cur.as_object_mut() {
            obj.insert(
                "last_startup_crash_epoch_s".to_owned(),
                serde_json::json!(now_epoch),
            );
            obj.insert(
                "startup_crash_count".to_owned(),
                serde_json::json!(new_count),
            );
            obj.insert(
                "last_startup_error".to_owned(),
                serde_json::json!(message.chars().take(300).collect::<String>()),
            );
            if new_count >= 2 {
                obj.insert("prefer_backend".to_owned(), serde_json::json!("opengl"));
                obj.insert("present_mode".to_owned(), serde_json::json!("fifo"));
                obj.insert("self_healed".to_owned(), serde_json::json!(true));
                obj.insert("startup_safe_mode".to_owned(), serde_json::json!(true));
                "2+ early crashes detected — next launch will use safe OpenGL + FIFO mode."
                    .to_owned()
            } else if !prev_backend.is_empty() && prev_backend != "opengl" {
                let demoted = if prev_backend == "vulkan" && cfg!(windows) {
                    obj.insert("prefer_backend".to_owned(), serde_json::json!("dx12"));
                    "Demoted forced Vulkan backend to DX12 for next launch."
                } else {
                    obj.remove("prefer_backend");
                    "Cleared forced graphics backend for next launch."
                };
                obj.insert("present_mode".to_owned(), serde_json::json!("fifo"));
                obj.insert("self_healed".to_owned(), serde_json::json!(true));
                demoted.to_owned()
            } else {
                "No backend override changed yet; launch again to retry.".to_owned()
            }
        } else {
            "Could not update gpu_profile.json.".to_owned()
        };
        let path = home.join(horizon_client::freedom_pc::GPU_PROFILE_FILE);
        if let Ok(json) = serde_json::to_string_pretty(&cur) {
            let tmp = home.join(format!("{}.tmp", horizon_client::freedom_pc::GPU_PROFILE_FILE));
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        recovery
    }
    #[cfg(target_os = "android")]
    {
        let _ = (home, message, early);
        "Android handles graphics fallback in FreedomGraphicsProbe.".to_owned()
    }
}

fn clear_startup_crash_count(home: &std::path::Path) {
    #[cfg(not(target_os = "android"))]
    {
        let profile = horizon_client::freedom_pc::read_gpu_profile(home);
        if profile["startup_crash_count"].as_u64().unwrap_or(0) > 0 {
            horizon_client::freedom_pc::update_gpu_profile(
                home,
                serde_json::json!({ "startup_crash_count": 0 }),
            );
        }
    }
    #[cfg(target_os = "android")]
    let _ = home;
}

#[cfg(windows)]
fn show_windows_error_popup(title: &str, message: &str) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = "Add-Type -AssemblyName System.Windows.Forms; \
                  [System.Windows.Forms.MessageBox]::Show($env:FREEDOM_ERR_MSG, $env:FREEDOM_ERR_TITLE, 'OK', 'Error') | Out-Null";
    let _ = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
        .env("FREEDOM_ERR_TITLE", title)
        .env("FREEDOM_ERR_MSG", message)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// The JVM raises its open-file limit to the hard limit as it starts
/// (`-XX:+MaxFDLimit`, on by default), so a vanilla server may hold as many
/// sockets and region files as the host allows, not the soft default (often
/// 1024 in a container). The same here; macOS caps it at `OPEN_MAX`, as the
/// JVM does there.
fn raise_open_file_limit() {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let limit = getrlimit(Resource::Nofile);
        let hard = if cfg!(target_os = "macos") {
            Some(limit.maximum.map_or(10_240, |h| h.min(10_240)))
        } else {
            limit.maximum
        };
        let raised = match (limit.current, hard) {
            (Some(soft), Some(hard)) => hard > soft,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if raised {
            let to = Rlimit {
                current: hard,
                maximum: limit.maximum,
            };
            match setrlimit(Resource::Nofile, to) {
                Ok(()) => log::info!(
                    "Open file limit raised from {:?} to {hard:?}",
                    limit.current
                ),
                Err(e) => log::warn!("Open file limit stays at {:?}: {e}", limit.current),
            }
        }
    }
}

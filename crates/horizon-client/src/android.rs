//! Android native library hot-swap entry handoff, crash-recovery notice, and activity helpers.
#![cfg(target_os = "android")]

use jni::objects::JString;
use std::{
    ffi::{CString, c_char, c_int, c_void},
    os::unix::ffi::OsStringExt,
    sync::atomic::{AtomicBool, Ordering},
};

const RTLD_NOW: c_int = 2;

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn ANativeActivity_onCreate(
        activity: *mut c_void,
        saved_state: *mut c_void,
        saved_state_size: usize,
    );
}

static FIRST_FRAME_NOTIFIED: AtomicBool = AtomicBool::new(false);

/// `AndroidManifest.xml`'s `android.app.func_name`. When `HorizonActivity.loadGame`
/// chose a native-mod build before `super.onCreate`, `HORIZON_GAME_LIBRARY` names it and
/// we hand `ANativeActivity_onCreate` to its entry so `NativeActivity` and JNI share one
/// library; otherwise `android-activity`'s `ANativeActivity_onCreate` in this library runs.
pub unsafe fn on_create(activity: *mut c_void, saved: *mut c_void, saved_size: usize) {
    if let Some(raw_path) = std::env::var_os("HORIZON_GAME_LIBRARY")
        && let path_ref = std::path::Path::new(&raw_path)
        && std::fs::symlink_metadata(path_ref).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
        && path_ref.to_str().is_some_and(|s| s.contains("/files/native/") && s.ends_with("/libhorizon_android.so") && !s.contains(".."))
        && let Ok(path) = CString::new(raw_path.into_vec())
    {
        let build = unsafe { dlopen(path.as_ptr(), RTLD_NOW) };
        if !build.is_null() {
            let entry = unsafe { dlsym(build, c"ANativeActivity_onCreate".as_ptr()) };
            if !entry.is_null() && entry as usize != ANativeActivity_onCreate as *const () as usize
            {
                let f: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) =
                    unsafe { std::mem::transmute(entry) };
                unsafe { f(activity, saved, saved_size) };
                return;
            }
        }
    }
    unsafe { ANativeActivity_onCreate(activity, saved, saved_size) };
}

/// Clears the 2-strike native-mod crash counter (`files/native/starts`) and requests any
/// runtime permissions declared in the active build's `build.json`.
pub fn first_frame_shown() {
    if FIRST_FRAME_NOTIFIED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = crate::platform::with_context(|env, activity| {
        env.call_method(activity, "firstFrame", "()V", &[])?;
        Ok(())
    });
}

/// The APK's `versionName` and whether it is signed with the official release certificate.
pub fn app_version() -> Option<(String, bool)> {
    crate::platform::with_context(|env, activity| {
        let name = env
            .call_method(activity, "versionName", "()Ljava/lang/String;", &[])?
            .l()?;
        let name = String::from(env.get_string(&JString::from(name))?);
        let release = env
            .call_method(activity, "releaseBuild", "()Z", &[])?
            .z()?;
        Ok((name, release))
    })
    .filter(|(name, _)| !name.is_empty())
}

/// Relaunches `HorizonActivity` in a fresh process so a newly chosen or compiled
/// `libhorizon_android.so` takes effect on `onCreate`.
pub fn restart_app() {
    let _ = crate::platform::with_context(|env, activity| {
        env.call_method(activity, "restart", "()V", &[])?;
        Ok(())
    });
}

/// Stores the quality preset chosen in the native launcher pages in the Java
/// preferences, so the floating menu shows it and the next start keeps it.
pub fn save_graphics_preset_pref(preset_id: i32) {
    let _ = crate::platform::with_context(|env, activity| {
        env.call_method(
            activity,
            "saveGraphicsPresetFromNative",
            "(I)V",
            &[jni::objects::JValue::Int(preset_id)],
        )?;
        Ok(())
    });
}

/// Freedom SMP JNI exports called from HorizonActivity (floating orb & lifecycle shields).
#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeApplyGraphicsPreset")]
pub extern "system" fn freedom_native_apply_graphics_preset(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    preset_id: jni::sys::jint,
) {
    horizon_client::freedom_bridge::reset_frame_guard();
    horizon_client::freedom_bridge::queue_graphics_preset(preset_id);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeApplyShader")]
pub extern "system" fn freedom_native_apply_shader(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    shader_file: jni::objects::JString<'_>,
) {
    let name = env
        .get_string(&shader_file)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    horizon_client::freedom_bridge::queue_shader_pack(name);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetFpsOverlay")]
pub extern "system" fn freedom_native_set_fps_overlay(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    enabled: jni::sys::jboolean,
) {
    horizon_client::freedom_bridge::queue_fps_overlay(enabled != 0);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetShowCoordinates")]
pub extern "system" fn freedom_native_set_show_coordinates(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    enabled: jni::sys::jboolean,
) {
    horizon_client::freedom_bridge::set_show_coordinates(enabled != 0);
}

const TRIM_MEMORY_RUNNING_MODERATE: i32 = 5;
const TRIM_MEMORY_RUNNING_LOW: i32 = 10;
const TRIM_MEMORY_RUNNING_CRITICAL: i32 = 15;
const TRIM_MEMORY_COMPLETE: i32 = 80;

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeOnLowMemory")]
pub extern "system" fn freedom_native_on_low_memory(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
) {
    let _ = horizon_client::memory_governor::notify_memory_pressure(TRIM_MEMORY_COMPLETE);
    log::warn!("Android onLowMemory() received; triggering aggressive cache and chunk trim");
    horizon_client::freedom_bridge::trigger_memory_trim(TRIM_MEMORY_COMPLETE);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeTrimMemory")]
pub extern "system" fn freedom_native_trim_memory(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    level: jni::sys::jint,
) {
    if level < TRIM_MEMORY_RUNNING_MODERATE {
        return;
    }
    // Pass the raw Android level to memory_governor so arena caps step down
    // proportionally (RUNNING_LOW=10 vs RUNNING_CRITICAL=15+), and immediately
    // gate mesh-pool/audio eviction from the JNI thread.
    let aggressive = horizon_client::memory_governor::notify_memory_pressure(level);
    // Escalate TRIM_MEMORY_RUNNING_LOW (10) and higher (RUNNING_CRITICAL/UI_HIDDEN/
    // BACKGROUND/MODERATE/COMPLETE) to aggressive trimming so stale chunks beyond
    // radius+1, minimap, OIT/TAA/frame_scale targets, and upload staging buffers
    // are dropped before LMKD/RMS hits the 730-895 MB OOM zone.
    let effective = if aggressive || level >= TRIM_MEMORY_RUNNING_LOW {
        let escalated = level.max(TRIM_MEMORY_RUNNING_CRITICAL);
        log::warn!(
            "Android onTrimMemory(level={level}) escalated to aggressive trim (effective={escalated})"
        );
        escalated
    } else {
        level
    };
    horizon_client::freedom_bridge::trigger_memory_trim(effective);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetTargetFps")]
pub extern "system" fn freedom_native_set_target_fps(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    fps: jni::sys::jint,
) {
    horizon_client::freedom_bridge::queue_target_fps(fps);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetRenderScale")]
pub extern "system" fn freedom_native_set_render_scale(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    scale_pct: jni::sys::jint,
) {
    horizon_client::freedom_bridge::queue_render_scale(scale_pct);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetDisplayHz")]
pub extern "system" fn freedom_native_set_display_hz(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    hz: jni::sys::jint,
) {
    // 0 = Auto/Uncapped, otherwise 40/60/70/90/120 (clamped in the bridge).
    horizon_client::freedom_bridge::queue_display_hz(hz);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetRenderDistance")]
pub extern "system" fn freedom_native_set_render_distance(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    chunks: jni::sys::jint,
) {
    horizon_client::freedom_bridge::queue_render_distance(chunks);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetLiveDiagInfo")]
pub extern "system" fn freedom_native_get_live_diag_info<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let gpu = horizon_client::gfx::freedom_active_gpu_debug();
    let fps = horizon_client::freedom_bridge::live_fps();
    let scale = horizon_client::freedom_bridge::live_render_scale_pct();
    let phase4 = horizon_client::gfx::freedom_phase4_diag();
    let thermal = horizon_client::freedom_bridge::thermal_status();
    let stall = horizon_client::freedom_bridge::peek_ui_stall_ms();
    let summary = format!(
        "{} | Scale {}% | {:.0} FPS | {} | Thermal {} Stall {}ms",
        gpu, scale, fps, phase4, thermal, stall
    );
    env.new_string(summary)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeTakePendingPerfUpload")]
pub extern "system" fn freedom_native_take_pending_perf_upload<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::perf_telemetry::take_pending_upload().unwrap_or_default();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetLatestPerfSnapshot")]
pub extern "system" fn freedom_native_get_latest_perf_snapshot<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::perf_telemetry::latest_snapshot_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetPerfOverlaySummary")]
pub extern "system" fn freedom_native_get_perf_overlay_summary<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let text = horizon_client::perf_telemetry::overlay_summary();
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetPerfProfilerEnabled")]
pub extern "system" fn freedom_native_set_perf_profiler_enabled(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    enabled: jni::sys::jboolean,
) {
    horizon_client::perf_telemetry::set_overlay_enabled(enabled != 0);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeReadMapSnapshot")]
pub extern "system" fn freedom_native_read_map_snapshot<'local>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
    out: jni::objects::JLongArray<'local>,
) -> jni::sys::jboolean {
    match horizon_client::freedom_bridge::map_snapshot() {
        Some(snapshot) => {
            if env.set_long_array_region(&out, 0, &snapshot).is_err() {
                return 0;
            }
            1
        }
        None => 0,
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeMinimapRevision")]
pub extern "system" fn freedom_native_minimap_revision(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
) -> jni::sys::jint {
    (horizon_client::freedom_bridge::minimap_revision() & 0x7fff_ffff) as jni::sys::jint
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeOnThermalStatus")]
pub extern "system" fn freedom_native_on_thermal_status(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    status: jni::sys::jint,
) {
    horizon_client::freedom_bridge::set_thermal_status(status);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeOnUiStall")]
pub extern "system" fn freedom_native_on_ui_stall(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    elapsed_ms: jni::sys::jlong,
) {
    horizon_client::freedom_bridge::note_ui_stall_ms(elapsed_ms);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetPerformanceBoost")]
pub extern "system" fn freedom_native_set_performance_boost(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    enabled: jni::sys::jboolean,
    flags: jni::sys::jint,
) {
    horizon_client::freedom_bridge::set_performance_boost(enabled != 0, flags as u32);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetAutoFpsTuner")]
pub extern "system" fn freedom_native_set_auto_fps_tuner(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    enabled: jni::sys::jboolean,
) {
    horizon_client::freedom_bridge::set_auto_fps_tuner(enabled != 0);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetGpuDebugInfo")]
pub extern "system" fn freedom_native_get_gpu_debug_info<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let summary = horizon_client::gfx::freedom_active_gpu_debug();
    env.new_string(summary)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetInventoryJson")]
pub extern "system" fn freedom_native_get_inventory_json<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::freedom_bridge::inventory_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetSelectedHotbarSlot")]
pub extern "system" fn freedom_native_get_selected_hotbar_slot(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
) -> jni::sys::jint {
    horizon_client::freedom_bridge::selected_hotbar_slot() as jni::sys::jint
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetActiveServerJson")]
pub extern "system" fn freedom_native_get_active_server_json<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::freedom_bridge::active_server_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativePollBridgeMessages")]
pub extern "system" fn freedom_native_poll_bridge_messages<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::freedom_bridge::take_bridge_messages_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSendBridgeJson")]
pub extern "system" fn freedom_native_send_bridge_json(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    json: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&json) {
        let rust_s: String = s.into();
        horizon_client::freedom_bridge::queue_bridge_send_json(&rust_s);
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSyncPlayerBadges")]
pub extern "system" fn freedom_native_sync_player_badges(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    json: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&json) {
        let rust_s: String = s.into();
        horizon_client::freedom_bridge::set_player_badges_json(&rust_s);
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetMapWaypoint")]
pub extern "system" fn freedom_native_set_map_waypoint(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    name: jni::objects::JString<'_>,
    x: jni::sys::jdouble,
    z: jni::sys::jdouble,
    clear: jni::sys::jboolean,
) {
    let n: String = env.get_string(&name).map(Into::into).unwrap_or_default();
    horizon_client::freedom_bridge::set_map_waypoint(&n, x, z, clear != 0);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetPlayerPosJson")]
pub extern "system" fn freedom_native_get_player_pos_json<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::freedom_bridge::player_pos_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetMinimapActive")]
pub extern "system" fn freedom_native_set_minimap_active(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    active: jni::sys::jboolean,
) {
    horizon_client::freedom_bridge::set_freedom_minimap_active(active != 0);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeCopyMinimapPixels")]
pub extern "system" fn freedom_native_copy_minimap_pixels<'local>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
    out_argb: jni::objects::JIntArray<'local>,
    out_height: jni::objects::JShortArray<'local>,
) -> jni::sys::jint {
    use std::cell::RefCell;
    const LEN: usize = horizon_client::freedom_bridge::MINIMAP_TEX_LEN;
    thread_local! {
        static SCRATCH: RefCell<(Vec<i32>, Vec<i16>)> =
            RefCell::new((vec![0i32; LEN], vec![0i16; LEN]));
    }
    SCRATCH.with(|cell| {
        let mut guard = cell.borrow_mut();
        let (argb_buf, height_buf) = &mut *guard;
        let tag = horizon_client::freedom_bridge::copy_minimap_snapshot(argb_buf, height_buf);
        if tag == 0 {
            return 0;
        }
        if env.set_int_array_region(&out_argb, 0, argb_buf).is_err() {
            return 0;
        }
        if env.set_short_array_region(&out_height, 0, height_buf).is_err() {
            return 0;
        }
        tag
    })
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeCopyMinimapSnapshot")]
pub extern "system" fn freedom_native_copy_minimap_snapshot<'local>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
    out_argb: jni::objects::JIntArray<'local>,
    out_height: jni::objects::JShortArray<'local>,
    out_meta: jni::objects::JLongArray<'local>,
) -> jni::sys::jint {
    use std::cell::RefCell;
    const LEN: usize = horizon_client::freedom_bridge::MINIMAP_TEX_LEN;
    thread_local! {
        static SCRATCH: RefCell<(Vec<i32>, Vec<i16>)> =
            RefCell::new((vec![0i32; LEN], vec![0i16; LEN]));
    }
    SCRATCH.with(|cell| {
        let mut guard = cell.borrow_mut();
        let (argb_buf, height_buf) = &mut *guard;
        let mut meta = [0i64; 4];
        let tag = horizon_client::freedom_bridge::copy_minimap_snapshot_with_meta(
            argb_buf,
            height_buf,
            Some(&mut meta),
        );
        if tag == 0 {
            return 0;
        }
        if env.set_int_array_region(&out_argb, 0, argb_buf).is_err() {
            return 0;
        }
        if env.set_short_array_region(&out_height, 0, height_buf).is_err() {
            return 0;
        }
        if env.set_long_array_region(&out_meta, 0, &meta).is_err() {
            return 0;
        }
        tag
    })
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetVisualPolish")]
pub extern "system" fn freedom_native_set_visual_polish(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    flags: jni::sys::jint,
) {
    horizon_client::freedom_bridge::set_visual_polish_flags(flags as u32);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetNameplateHud")]
pub extern "system" fn freedom_native_set_nameplate_hud(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    enabled: jni::sys::jboolean,
) {
    horizon_client::freedom_bridge::set_nameplate_hud_enabled(enabled != 0);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeReloadLocalAppearance")]
pub extern "system" fn freedom_native_reload_local_appearance(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    game_home: jni::objects::JString<'_>,
) -> jni::sys::jboolean {
    let Ok(s) = env.get_string(&game_home) else {
        return 0;
    };
    let home = std::path::PathBuf::from(s.to_string_lossy().as_ref());
    match horizon_client::skins::appearance::configure(&home) {
        Ok(()) => 1,
        Err(e) => {
            log::warn!("Live local skin reload failed: {e}");
            0
        }
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeRegisterRemoteSkin")]
pub extern "system" fn freedom_native_register_remote_skin(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    username: jni::objects::JString<'_>,
    png_bytes: jni::objects::JByteArray<'_>,
    slim: jni::sys::jboolean,
) -> jni::sys::jboolean {
    let Ok(u) = env.get_string(&username) else {
        return 0;
    };
    let Ok(bytes) = env.convert_byte_array(&png_bytes) else {
        return 0;
    };
    match horizon_client::skins::appearance::set_remote_skin(
        u.to_string_lossy().as_ref(),
        &bytes,
        slim != 0,
    ) {
        Ok(()) => 1,
        Err(e) => {
            log::debug!("Remote skin rejected: {e}");
            0
        }
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSendQuickCommand")]
pub extern "system" fn freedom_native_send_quick_command(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    cmd: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&cmd) {
        horizon_client::freedom_bridge::queue_quick_command(s.to_string_lossy().as_ref());
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeInitModels3d")]
pub extern "system" fn freedom_native_init_models_3d(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    quality: jni::sys::jint,
    total_ram_mb: jni::sys::jlong,
    gpu_name: jni::objects::JString<'_>,
) {
    let gpu = env
        .get_string(&gpu_name)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let home = horizon_client::logging::game_home();
    let q = (quality.clamp(0, 4)) as u8;
    let ram = total_ram_mb.max(0) as u64;
    horizon_client::glb_avatars::init_runtime(&home, &gpu, ram, q);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetModelsQuality")]
pub extern "system" fn freedom_native_set_models_quality(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    quality: jni::sys::jint,
) {
    horizon_client::glb_avatars::set_quality(quality.clamp(0, 4) as u8);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetRemoteModels")]
pub extern "system" fn freedom_native_set_remote_models(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    json: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&json) {
        let rust_s: String = s.into();
        horizon_client::glb_models::set_remote_models_json(&rust_s);
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetLocalModel3d")]
pub extern "system" fn freedom_native_set_local_model_3d(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    model_id: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&model_id) {
        let rust_s: String = s.into();
        horizon_client::glb_avatars::set_local_model(&rust_s);
        horizon_client::glb_models::set_local_model(&rust_s);
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSetLocalUsername")]
pub extern "system" fn freedom_native_set_local_username(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    username: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&username) {
        let rust_s: String = s.into();
        horizon_client::glb_avatars::set_local_username(&rust_s);
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeUpdateTitleStatus")]
pub extern "system" fn freedom_native_update_title_status(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    online: jni::sys::jboolean,
    ping_ms: jni::sys::jint,
    players_online: jni::sys::jint,
    max_players: jni::sys::jint,
    uptime_secs: jni::sys::jlong,
    level: jni::sys::jint,
    skin_name: jni::objects::JString<'_>,
) {
    let skin = env
        .get_string(&skin_name)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    horizon_client::freedom_bridge::update_title_status(
        horizon_client::freedom_bridge::TitleStatus {
            online: online != 0,
            ping_ms,
            players_online: players_online.max(0),
            max_players: max_players.max(1),
            uptime_secs: uptime_secs.max(0) as u64,
            level: level.max(1),
            skin_name: skin,
            has_live_data: true,
        },
    );
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeApplyControllerPreset")]
pub extern "system" fn freedom_native_apply_controller_preset(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    preset_id: jni::sys::jint,
) {
    horizon_client::freedom_bridge::queue_controller_preset(preset_id);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeApplyControllerConfig")]
pub extern "system" fn freedom_native_apply_controller_config(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    json: jni::objects::JString<'_>,
) {
    if let Ok(s) = env.get_string(&json) {
        horizon_client::freedom_bridge::queue_controller_config(s.to_string_lossy().as_ref());
    }
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetControllerLayoutJson")]
pub extern "system" fn freedom_native_get_controller_layout_json<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::freedom_bridge::live_controller_layout_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeRequestVoiceCommand")]
pub extern "system" fn freedom_native_request_voice_command(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
) {
    horizon_client::freedom_bridge::queue_voice_command();
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeSubmitPin")]
pub extern "system" fn freedom_native_submit_pin(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    pin: jni::objects::JString<'_>,
) {
    if let Ok(pin_str) = env.get_string(&pin) {
        horizon_client::freedom_bridge::queue_pin_command(pin_str.to_string_lossy().as_ref());
    }
}


#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeStartIntegrityProbe")]
pub extern "system" fn freedom_native_start_integrity_probe(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JObject<'_>,
    game_home: jni::objects::JString<'_>,
    apk_path: jni::objects::JString<'_>,
    cert_sha256: jni::objects::JString<'_>,
) {
    let home = env
        .get_string(&game_home)
        .ok()
        .map(|s| std::path::PathBuf::from(s.to_string_lossy().as_ref()))
        .unwrap_or_default();
    let apk = env
        .get_string(&apk_path)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let cert = env
        .get_string(&cert_sha256)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    horizon_client::freedom_integrity::spawn_background_probe(home, apk, cert);
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeGetIntegrityJson")]
pub extern "system" fn freedom_native_get_integrity_json<'local>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
) -> jni::sys::jstring {
    let json = horizon_client::freedom_integrity::cached_integrity_json();
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(export_name = "Java_dev_horizon_android_HorizonActivity_nativeComputeHandshakeHmac")]
pub extern "system" fn freedom_native_compute_handshake_hmac<'local>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JObject<'local>,
    nonce: jni::objects::JString<'local>,
    username: jni::objects::JString<'local>,
    version_code: jni::sys::jint,
    device_hash: jni::objects::JString<'local>,
    cert_sha256: jni::objects::JString<'local>,
    dex_sha256: jni::objects::JString<'local>,
    so_sha256: jni::objects::JString<'local>,
    tamper_flags: jni::objects::JString<'local>,
) -> jni::sys::jstring {
    let get = |env: &mut jni::JNIEnv<'local>, js: &jni::objects::JString<'local>| -> String {
        env.get_string(js)
            .ok()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let n = get(&mut env, &nonce);
    let u = get(&mut env, &username);
    let d = get(&mut env, &device_hash);
    let c = get(&mut env, &cert_sha256);
    let dx = get(&mut env, &dex_sha256);
    let so = get(&mut env, &so_sha256);
    let tf = get(&mut env, &tamper_flags);
    let secret = horizon_client::freedom_integrity::handshake_secret();
    // Never sign with version_code 0: fall back to the real app version code.
    let version_code = if version_code > 0 {
        version_code as u32
    } else {
        horizon_client::freedom_bridge::app_version_code()
    };
    let mac = horizon_client::freedom_integrity::compute_handshake_hmac(
        &secret,
        &n,
        &u,
        version_code,
        &d,
        &c,
        &dx,
        &so,
        &tf,
    );
    env.new_string(mac)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Flushes Freedom SMP frame-level callbacks to Java: 10-Frame Boot-Guard,
/// auto-detect voice pairing, server-join orb activation, and shader fallback toasts.
pub fn freedom_tick_callbacks() {
    if let Some(status) = horizon_client::freedom_bridge::take_shader_runtime_status() {
        let _ = crate::platform::with_context(|env, activity| {
            let s = env.new_string(&status)?;
            env.call_method(
                activity,
                "onShaderStatusChanged",
                "(Ljava/lang/String;)V",
                &[jni::objects::JValue::Object(&s)],
            )?;
            Ok(())
        });
    }
    if horizon_client::freedom_bridge::take_shader_reverted() {
        let _ = crate::platform::with_context(|env, activity| {
            env.call_method(activity, "onShaderReverted", "()V", &[])?;
            Ok(())
        });
    }
    if let Some(frame_num) = horizon_client::freedom_bridge::record_rendered_frame() {
        let _ = crate::platform::with_context(|env, activity| {
            env.call_method(
                activity,
                "onNativeFrameRendered",
                "(I)V",
                &[jni::objects::JValue::Int(frame_num as i32)],
            )?;
            Ok(())
        });
    }
    if let Some(user) = horizon_client::freedom_bridge::take_server_joined() {
        let _ = crate::platform::with_context(|env, activity| {
            let u = env.new_string(&user)?;
            env.call_method(
                activity,
                "onFreedomServerJoined",
                "(Ljava/lang/String;)V",
                &[jni::objects::JValue::Object(&u)],
            )?;
            Ok(())
        });
    }
    if let Some(auth) = horizon_client::freedom_bridge::take_voice_auth() {
        let _ = crate::platform::with_context(|env, activity| {
            let u = env.new_string(&auth.username)?;
            let c = env.new_string(&auth.code)?;
            let h = env.new_string(&auth.host)?;
            env.call_method(
                activity,
                "onFreedomVoiceAuth",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;I)V",
                &[
                    jni::objects::JValue::Object(&u),
                    jni::objects::JValue::Object(&c),
                    jni::objects::JValue::Object(&h),
                    jni::objects::JValue::Int(auth.port as i32),
                ],
            )?;
            Ok(())
        });
    }
    if let Some((user, srv_name, srv_addr)) = horizon_client::freedom_bridge::take_server_activity() {
        let _ = crate::platform::with_context(|env, activity| {
            let ju = env.new_string(&user)?;
            let jn = env.new_string(&srv_name)?;
            let ja = env.new_string(&srv_addr)?;
            env.call_method(
                activity,
                "onFreedomServerActivity",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                &[(&ju).into(), (&jn).into(), (&ja).into()],
            )?;
            Ok(())
        });
    }
    for _ in 0..4 {
        let Some(ev) = horizon_client::freedom_bridge::take_playtime_event() else {
            break;
        };
        let _ = crate::platform::with_context(|env, activity| {
            let jk = env.new_string(ev.kind)?;
            let ju = env.new_string(&ev.username)?;
            let jm = env.new_string(ev.mode)?;
            let ja = env.new_string(&ev.server_address)?;
            let js = env.new_string(&ev.session_id)?;
            env.call_method(
                activity,
                "onFreedomPlaytimeEvent",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;I)V",
                &[
                    (&jk).into(),
                    (&ju).into(),
                    (&jm).into(),
                    (&ja).into(),
                    (&js).into(),
                    jni::objects::JValue::Int(ev.elapsed_secs as i32),
                ],
            )?;
            Ok(())
        });
    }
    if let Some(msg) = horizon_client::freedom_bridge::take_toast() {
        let _ = crate::platform::with_context(|env, activity| {
            let m = env.new_string(&msg)?;
            env.call_method(
                activity,
                "showFreedomToast",
                "(Ljava/lang/String;)V",
                &[jni::objects::JValue::Object(&m)],
            )?;
            Ok(())
        });
    }
    if let Some(on_title) = horizon_client::freedom_bridge::take_title_screen_changed() {
        let _ = crate::platform::with_context(|env, activity| {
            env.call_method(
                activity,
                "onTitleScreenChanged",
                "(Z)V",
                &[jni::objects::JValue::Bool(u8::from(on_title))],
            )?;
            Ok(())
        });
    }
    if horizon_client::freedom_bridge::take_open_controls_manager() {
        let _ = crate::platform::with_context(|env, activity| {
            env.call_method(activity, "onOpenControlsManager", "()V", &[])?;
            Ok(())
        });
    }
    if horizon_client::freedom_bridge::take_open_skin_wardrobe() {
        let _ = crate::platform::with_context(|env, activity| {
            env.call_method(activity, "onOpenSkinWardrobe", "()V", &[])?;
            Ok(())
        });
    }
}

pub fn freedom_reset_auto_graphics() {
    let _ = crate::platform::with_context(|env, activity| {
        env.call_method(activity, "resetAutoGraphics", "()V", &[])?;
        Ok(())
    });
}

pub fn freedom_set_floating_orb_enabled(enabled: bool) {
    let _ = crate::platform::with_context(|env, activity| {
        env.call_method(
            activity,
            "setFloatingOrbEnabled",
            "(Z)V",
            &[jni::objects::JValue::Bool(u8::from(enabled))],
        )?;
        Ok(())
    });
}

pub fn freedom_set_performance_boost(enabled: bool, flags: u32) {
    horizon_client::freedom_bridge::set_performance_boost(enabled, flags);
    let _ = crate::platform::with_context(|env, activity| {
        env.call_method(
            activity,
            "setPerformanceBoostFromRust",
            "(ZI)V",
            &[
                jni::objects::JValue::Bool(u8::from(enabled)),
                jni::objects::JValue::Int(flags as i32),
            ],
        )?;
        Ok(())
    });
}

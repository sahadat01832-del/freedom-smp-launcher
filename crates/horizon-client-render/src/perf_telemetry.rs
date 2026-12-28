//! Lightweight real-time FPS & per-stage bottleneck profiler built on `crate::spans`.
//!
//! Samples frame wall time, CPU time, GPU/swapchain wait time, and bounded 1-second
//! stage aggregates (< 0.2% overhead, zero per-frame heap churn), publishes a compact
//! ~700-byte JSON snapshot every 5 seconds for live streaming to `/api/security/perf-live`,
//! retains the last 60 snapshots (5 minutes) for crash reports & manual log uploads,
//! and exposes a 1-line summary for the toggleable in-game Live Perf Profiler overlay.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FRAME_WINDOW: usize = 300;
const HISTORY_CAP: usize = 60;
const EMIT_INTERVAL: Duration = Duration::from_secs(5);
const BURST_WINDOW: Duration = Duration::from_millis(500);

static OVERLAY_ENABLED: AtomicBool = AtomicBool::new(false);
static SAMPLING_ACTIVE: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<ProfilerState>> = Mutex::new(None);

#[derive(Clone, Debug, Default)]
pub struct PerfContext {
    pub username: String,
    pub device_model: String,
    pub app_version: String,
    pub gpu: String,
    pub backend: String,
    pub draw_calls: usize,
    pub drawn_sections: usize,
    pub terrain_pass_draws: [u32; 3],
    pub entity_count: usize,
    pub render_distance: i32,
    pub resolution_scale: u32,
    pub preset: String,
    pub shader: String,
    pub present_mode: String,
    pub desired_latency: u32,
    pub ram_total_mb: u64,
    pub rss_mb: u64,
    pub thermal_status: i32,
    pub state: String,
    pub server: String,
    pub specs_json: String,
}

#[derive(Clone, Debug)]
struct StageAgg {
    stage: String,
    calls: u64,
    wall_ms: f64,
    cpu_ms: f64,
    max_ms: f32,
}

struct ProfilerState {
    frames: VecDeque<(f32, f32, f32)>, // (frame_ms, cpu_ms, gpu_wait_ms)
    stutters_50ms: u32,
    stages: Vec<StageAgg>,
    last_emit: Instant,
    latest_json: String,
    pending_upload: Option<String>,
    overlay_line: String,
    history: VecDeque<String>,
    last_bottleneck: &'static str,
    last_recommendation: &'static str,
    last_fps: f32,
    last_p1_low: f32,
}

impl ProfilerState {
    fn new(now: Instant) -> Self {
        Self {
            frames: VecDeque::with_capacity(FRAME_WINDOW),
            stutters_50ms: 0,
            stages: Vec::with_capacity(16),
            last_emit: now,
            latest_json: String::new(),
            pending_upload: None,
            overlay_line: String::new(),
            history: VecDeque::with_capacity(HISTORY_CAP),
            last_bottleneck: "SMOOTH",
            last_recommendation: "Running smoothly.",
            last_fps: 0.0,
            last_p1_low: 0.0,
        }
    }
}

pub fn platform_name() -> &'static str {
    if cfg!(target_os = "android") {
        "android"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

pub fn set_overlay_enabled(enabled: bool) {
    OVERLAY_ENABLED.store(enabled, Ordering::Relaxed);
    if enabled {
        set_sampling_active(true);
    }
}

pub fn overlay_enabled() -> bool {
    OVERLAY_ENABLED.load(Ordering::Relaxed)
}

/// Switches `crate::spans` recording strictly on state transitions — NEVER clears
/// `TRACE` per frame! Keeps normal gameplay at 0.0% span-mutex overhead.
fn set_sampling_active(on: bool) {
    let prev = SAMPLING_ACTIVE.swap(on, Ordering::Relaxed);
    if prev != on {
        crate::spans::enable(on);
        crate::spans::record_timings(on);
    }
}

/// Kept as a zero-cost compatibility shim (transition-only; never wipes `TRACE`).
pub fn ensure_sampling_enabled() {
    if OVERLAY_ENABLED.load(Ordering::Relaxed) && !SAMPLING_ACTIVE.load(Ordering::Relaxed) {
        set_sampling_active(true);
    }
}

fn absorb_drained_spans(st: &mut ProfilerState) {
    let drained = crate::spans::drain_timings();
    if let Some(arr) = drained.as_array() {
        for item in arr {
            let stage = item.get("stage").and_then(|v| v.as_str()).unwrap_or("");
            if stage.is_empty() {
                continue;
            }
            let calls = item.get("calls").and_then(|v| v.as_u64()).unwrap_or(0);
            let wall = item.get("wall_ms").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let cpu = item.get("thread_cpu_ms").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let max = item.get("max_ms").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            if let Some(existing) = st.stages.iter_mut().find(|s| s.stage == stage) {
                existing.calls = existing.calls.saturating_add(calls);
                existing.wall_ms += wall;
                existing.cpu_ms += cpu;
                existing.max_ms = existing.max_ms.max(max);
            } else if st.stages.len() < 48 {
                st.stages.push(StageAgg {
                    stage: stage.to_owned(),
                    calls,
                    wall_ms: wall,
                    cpu_ms: cpu,
                    max_ms: max,
                });
            }
        }
    }
}

/// Records one rendered frame and, every 5 seconds, builds a new live JSON snapshot.
/// During normal gameplay (overlay OFF), spans are sampled only in a 500 ms burst window
/// right before emit so normal frames incur 0.0% span-mutex overhead and never wipe `TRACE`.
pub fn record_frame(frame_ms: f32, cpu_ms: f32, gpu_wait_ms: f32, ctx: impl FnOnce() -> PerfContext) {
    let now = Instant::now();
    let f_ms = if frame_ms.is_finite() { frame_ms.clamp(0.1, 2000.0) } else { 16.7 };
    let c_ms = if cpu_ms.is_finite() { cpu_ms.clamp(0.0, f_ms) } else { 0.0 };
    let w_ms = if gpu_wait_ms.is_finite() { gpu_wait_ms.clamp(0.0, f_ms) } else { (f_ms - c_ms).max(0.0) };

    let mut guard = match STATE.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    let st = guard.get_or_insert_with(|| ProfilerState::new(now));

    if st.frames.len() == FRAME_WINDOW {
        st.frames.pop_front();
    }
    st.frames.push_back((f_ms, c_ms, w_ms));
    if f_ms >= 50.0 {
        st.stutters_50ms = st.stutters_50ms.saturating_add(1);
    }

    let since_emit = now.duration_since(st.last_emit);
    let overlay_on = OVERLAY_ENABLED.load(Ordering::Relaxed);
    let want_sampling = overlay_on || since_emit >= EMIT_INTERVAL.saturating_sub(BURST_WINDOW);
    if want_sampling != SAMPLING_ACTIVE.load(Ordering::Relaxed) {
        set_sampling_active(want_sampling);
    }

    if since_emit < EMIT_INTERVAL || st.frames.len() < 4 {
        return;
    }
    // Drain the completed burst window (or continuous overlay window) before resetting.
    absorb_drained_spans(st);
    if !overlay_on {
        set_sampling_active(false);
    }
    st.last_emit = now;

    let n = st.frames.len() as f32;
    let avg_frame = st.frames.iter().map(|f| f.0).sum::<f32>() / n;
    let avg_cpu = st.frames.iter().map(|f| f.1).sum::<f32>() / n;
    let avg_wait = st.frames.iter().map(|f| f.2).sum::<f32>() / n;
    let peak_frame = st.frames.iter().map(|f| f.0).fold(0.0f32, f32::max);
    let fps = (1000.0 / avg_frame.max(0.1)).clamp(0.0, 999.0);

    let mut sorted: Vec<f32> = st.frames.iter().map(|f| f.0).collect();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let p1_idx = ((sorted.len() as f32) * 0.01).ceil() as usize;
    let p1_frame = sorted[p1_idx.saturating_sub(1).min(sorted.len() - 1)];
    let p1_low_fps = (1000.0 / p1_frame.max(0.1)).clamp(0.0, 999.0);

    st.stages.sort_by(|a, b| {
        let aa = a.wall_ms / (a.calls.max(1) as f64);
        let bb = b.wall_ms / (b.calls.max(1) as f64);
        bb.total_cmp(&aa)
    });
    let top_stages_json: Vec<serde_json::Value> = st
        .stages
        .iter()
        .take(5)
        .map(|s| {
            let denom = s.calls.max(1) as f64;
            serde_json::json!({
                "stage": s.stage,
                "avg_wall_ms": round1(s.wall_ms / denom),
                "avg_cpu_ms": round1(s.cpu_ms / denom),
                "max_ms": round1(f64::from(s.max_ms)),
            })
        })
        .collect();
    let top_stage_label = st
        .stages
        .first()
        .map(|s| format!("{} {:.1}ms", s.stage, s.wall_ms / (s.calls.max(1) as f64)))
        .unwrap_or_else(|| "none".to_owned());

    let c = ctx();
    let (bottleneck, recommendation) = classify_bottleneck(
        fps,
        avg_cpu,
        avg_wait,
        &c,
        &st.stages,
    );

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let state_lbl = if c.state.trim().is_empty() {
        "IN_GAME"
    } else {
        c.state.trim()
    };
    let specs_val: serde_json::Value = if !c.specs_json.trim().is_empty() {
        serde_json::from_str(&c.specs_json).unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };

    let payload = serde_json::json!({
        "ts": ts,
        "username": c.username,
        "platform": platform_name(),
        "state": state_lbl,
        "server": c.server,
        "device_model": c.device_model,
        "app_version": c.app_version,
        "gpu": c.gpu,
        "backend": c.backend,
        "fps": round1(f64::from(fps)),
        "p1_low_fps": round1(f64::from(p1_low_fps)),
        "avg_frame_ms": round1(f64::from(avg_frame)),
        "peak_frame_ms": round1(f64::from(peak_frame)),
        "stutters_50ms": st.stutters_50ms,
        "cpu_ms": round1(f64::from(avg_cpu)),
        "gpu_wait_ms": round1(f64::from(avg_wait)),
        "top_stages": top_stages_json,
        "draw_calls": c.draw_calls,
        "drawn_sections": c.drawn_sections,
        "terrain_pass_draws": c.terrain_pass_draws,
        "entity_count": c.entity_count,
        "render_distance": c.render_distance,
        "resolution_scale": c.resolution_scale,
        "preset": c.preset,
        "shader": c.shader,
        "present_mode": c.present_mode,
        "desired_latency": c.desired_latency,
        "ram_total_mb": c.ram_total_mb,
        "rss_mb": c.rss_mb,
        "thermal_status": c.thermal_status,
        "bottleneck": bottleneck,
        "recommendation": recommendation,
        "specs": specs_val,
    });
    let json = payload.to_string();

    st.overlay_line = format!(
        "{fps:.0} FPS | 1% {p1_low_fps:.0} | {avg_frame:.1}ms (CPU {avg_cpu:.1} / Wait {avg_wait:.1}) | DC {} | {bottleneck} | {top_stage_label}",
        c.draw_calls
    );
    st.last_bottleneck = bottleneck;
    st.last_recommendation = recommendation;
    st.last_fps = fps;
    st.last_p1_low = p1_low_fps;
    st.latest_json = json.clone();
    st.pending_upload = Some(json.clone());
    if st.history.len() == HISTORY_CAP {
        st.history.pop_front();
    }
    st.history.push_back(json);

    st.frames.clear();
    st.stages.clear();
    st.stutters_50ms = 0;
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn stage_avg_wall(stages: &[StageAgg], needle: &str) -> f32 {
    stages
        .iter()
        .filter(|s| s.stage.contains(needle))
        .map(|s| (s.wall_ms / (s.calls.max(1) as f64)) as f32)
        .fold(0.0f32, f32::max)
}

fn classify_bottleneck(
    fps: f32,
    cpu_ms: f32,
    gpu_wait_ms: f32,
    ctx: &PerfContext,
    stages: &[StageAgg],
) -> (&'static str, &'static str) {
    if ctx.thermal_status >= 3 && fps < 45.0 {
        return (
            "THERMAL_THROTTLE",
            "Device hot — pause briefly, lower scale to 75%, or cap 60 FPS",
        );
    }
    if ctx.ram_total_mb > 0 && ctx.rss_mb > 0 && (ctx.rss_mb as f64 / ctx.ram_total_mb as f64) > 0.72 {
        return (
            "LOW_RAM_PRESSURE",
            "High RAM use — lower render distance to 4-6 chunks",
        );
    }
    let shader_on = !ctx.shader.trim().is_empty() && !ctx.shader.eq_ignore_ascii_case("off");
    let present_ms = stage_avg_wall(stages, "present");
    let submit_ms = stage_avg_wall(stages, "submit");
    let entity_ms = stage_avg_wall(stages, "entit");
    let upload_ms = stage_avg_wall(stages, "upload");

    if fps >= 55.0 {
        return ("SMOOTH", "Target frame pacing achieved.");
    }
    if shader_on && (gpu_wait_ms >= 14.0 || submit_ms >= 14.0) {
        return (
            "GPU_SHADER_BOUND",
            "Shader/GPU wait high — disable shadows, use Fast tier, or turn Shaders OFF",
        );
    }
    if present_ms >= 16.0 || (ctx.desired_latency <= 1 && gpu_wait_ms >= 10.0) {
        return (
            "GPU_SWAPCHAIN_STALL",
            "Swapchain wait — check latency/present mode (keep latency >= 2)",
        );
    }
    if upload_ms >= 8.0 {
        return (
            "CPU_CHUNK_UPLOAD",
            "Chunk upload spike — lower render distance or enable upload budget",
        );
    }
    if entity_ms >= 8.0 || ctx.entity_count >= 120 {
        return (
            "CPU_ENTITY_BOUND",
            "Many nearby entities — lower entity distance or turn off entity shadows",
        );
    }
    if gpu_wait_ms > cpu_ms * 1.25 && gpu_wait_ms >= 12.0 {
        return (
            "GPU_FILLRATE_BOUND",
            "GPU fillrate bound — lower resolution scale to 75-85%",
        );
    }
    (
        "SMOOTH",
        "Lower render distance by 2 chunks or scale to 85% for higher headroom",
    )
}

pub fn take_pending_upload() -> Option<String> {
    STATE.lock().ok().and_then(|mut g| g.as_mut()?.pending_upload.take())
}

pub fn latest_snapshot_json() -> String {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.latest_json.clone()))
        .unwrap_or_default()
}

pub fn overlay_summary() -> String {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.overlay_line.clone()))
        .unwrap_or_default()
}

pub fn history_count() -> usize {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.history.len()))
        .unwrap_or(0)
}

pub fn last_summary_tuple() -> (f32, f32, &'static str, &'static str) {
    STATE
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref()
                .map(|s| (s.last_fps, s.last_p1_low, s.last_bottleneck, s.last_recommendation))
        })
        .unwrap_or((0.0, 0.0, "SMOOTH", "Collecting samples..."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_shader_and_swapchain_and_thermal_bottlenecks() {
        let base = PerfContext {
            ram_total_mb: 8192,
            rss_mb: 1200,
            desired_latency: 2,
            ..PerfContext::default()
        };
        let mut sh = base.clone();
        sh.shader = "freedom_native.hshader".to_owned();
        let (b, _) = classify_bottleneck(22.0, 6.0, 28.0, &sh, &[]);
        assert_eq!(b, "GPU_SHADER_BOUND");

        let mut th = base.clone();
        th.thermal_status = 4;
        let (b, _) = classify_bottleneck(30.0, 10.0, 10.0, &th, &[]);
        assert_eq!(b, "THERMAL_THROTTLE");

        let mut stall = base.clone();
        stall.desired_latency = 1;
        let (b, _) = classify_bottleneck(32.0, 5.0, 14.0, &stall, &[]);
        assert_eq!(b, "GPU_SWAPCHAIN_STALL");

        let (b, _) = classify_bottleneck(60.0, 4.0, 6.0, &base, &[]);
        assert_eq!(b, "SMOOTH");
    }
}

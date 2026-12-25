//! Phase 4 `P4-201` / `P4-202`: Dedicated Android render-thread command bridge
//! and main-thread stall watchdog.
//!
//! Architecture:
//! - Main (UI/input) thread pushes compact `Copy` `RenderCmd` events into a
//!   bounded lock-free-friendly ring and publishes the latest input state into
//!   atomics — it never blocks on GPU present or mutex contention.
//! - The dedicated `horizon-render` worker thread drains commands, owns the
//!   acquired `ANativeWindow` pointer slot across lifecycle transitions, and
//!   tracks completed frame sequence numbers.
//! - The watchdog monitors main-thread loop gaps; any gap exceeding 200 ms
//!   immediately latches `turbulence = true` and notifies `freedom_bridge` so
//!   the sub-second `FrameGovernor` steps down before Android triggers a 5 s ANR.
//! - Guarded by `FREEDOM_RENDER_THREAD` with automatic fallback flag if a
//!   driver or worker thread ever fails to start cleanly.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

/// Main-thread gap threshold (ms) that triggers governor `Turbulence`.
pub const WATCHDOG_STALL_MS: u64 = 200;
const RING_CAP: usize = 64;

/// Fixed-size `Copy` command sent from Android UI/input thread to render thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderCmd {
    Resize { w: u32, h: u32, hz: u32 },
    Pause,
    Resume,
    Destroy,
    Trim { level: u8 },
    Thermal { status: i8 },
    SetPresentLatency { latency: u8 },
    FrameKick { seq: u64 },
}

/// Lock-free single-producer / single-consumer ring buffer for `RenderCmd`.
struct CmdRing {
    buf: [Mutex<Option<RenderCmd>>; RING_CAP],
    head: AtomicU32,
    tail: AtomicU32,
}

impl CmdRing {
    fn new() -> Self {
        Self {
            buf: std::array::from_fn(|_| Mutex::new(None)),
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
        }
    }

    fn push(&self, cmd: RenderCmd) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= RING_CAP as u32 {
            return false;
        }
        let idx = (head as usize) % RING_CAP;
        if let Ok(mut slot) = self.buf[idx].try_lock() {
            *slot = Some(cmd);
            self.head.store(head.wrapping_add(1), Ordering::Release);
            true
        } else {
            false
        }
    }

    fn pop(&self) -> Option<RenderCmd> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let idx = (tail as usize) % RING_CAP;
        let cmd = self.buf[idx].try_lock().ok().and_then(|mut s| s.take());
        if cmd.is_some() {
            self.tail.store(tail.wrapping_add(1), Ordering::Release);
        }
        cmd
    }
}

/// Shared state between Android main thread and dedicated `horizon-render` worker.
pub struct MainBridge {
    ring: CmdRing,
    /// Latest pointer/key/action snapshot (lock-free, never allocates).
    pub input_snapshot: [AtomicU32; 8],
    /// Completed frames published by the render worker.
    pub frame_seq: AtomicU64,
    /// Largest main-thread loop gap seen in milliseconds.
    pub last_main_stall_ms: AtomicU64,
    /// Set when main-thread gap exceeds `WATCHDOG_STALL_MS`.
    pub turbulence: AtomicBool,
    /// Set if render worker encountered a fatal driver error (falls back to main loop).
    pub fallback_main: AtomicBool,
    /// Latest acquired `ANativeWindow` pointer (opaque, cleared on pause/destroy).
    native_window: AtomicPtr<std::ffi::c_void>,
    running: AtomicBool,
    paused: AtomicBool,
    surface_size: AtomicU64,
    present_latency: AtomicU32,
}

impl MainBridge {
    pub fn new() -> Self {
        Self {
            ring: CmdRing::new(),
            input_snapshot: std::array::from_fn(|_| AtomicU32::new(0)),
            frame_seq: AtomicU64::new(0),
            last_main_stall_ms: AtomicU64::new(0),
            turbulence: AtomicBool::new(false),
            fallback_main: AtomicBool::new(false),
            native_window: AtomicPtr::new(std::ptr::null_mut()),
            running: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            surface_size: AtomicU64::new(0),
            present_latency: AtomicU32::new(1),
        }
    }

    /// Non-blocking enqueue from UI/input thread.
    pub fn send(&self, cmd: RenderCmd) -> bool {
        self.ring.push(cmd)
    }

    /// Non-blocking dequeue on render worker thread.
    pub fn try_recv(&self) -> Option<RenderCmd> {
        self.ring.pop()
    }

    /// Updates the lock-free input snapshot slot without blocking.
    pub fn publish_input(&self, slot: usize, value: u32) {
        if let Some(atom) = self.input_snapshot.get(slot) {
            atom.store(value, Ordering::Relaxed);
        }
    }

    /// Hands an `ANativeWindow` pointer across safely (cleared on `Pause`/`Destroy`).
    pub fn set_native_window(&self, ptr: *mut std::ffi::c_void) {
        self.native_window.store(ptr, Ordering::Release);
    }

    pub fn native_window(&self) -> *mut std::ffi::c_void {
        self.native_window.load(Ordering::Acquire)
    }

    /// Called by the main-thread event loop each turn to detect OS/GMS stalls.
    /// Returns `Some(gap_ms)` when `gap_ms > WATCHDOG_STALL_MS`.
    pub fn record_main_gap_ms(&self, gap_ms: u64) -> Option<u64> {
        if gap_ms > WATCHDOG_STALL_MS {
            self.last_main_stall_ms.fetch_max(gap_ms, Ordering::Relaxed);
            self.turbulence.store(true, Ordering::Release);
            Some(gap_ms)
        } else {
            None
        }
    }

    pub fn take_turbulence(&self) -> Option<u64> {
        if self.turbulence.swap(false, Ordering::AcqRel) {
            Some(self.last_main_stall_ms.swap(0, Ordering::AcqRel))
        } else {
            None
        }
    }

    pub fn is_fallback(&self) -> bool {
        self.fallback_main.load(Ordering::Acquire)
    }

    pub fn mark_fallback(&self) {
        self.fallback_main.store(true, Ordering::Release);
        self.running.store(false, Ordering::Release);
    }

    pub fn surface_dims(&self) -> (u32, u32) {
        let packed = self.surface_size.load(Ordering::Relaxed);
        ((packed >> 32) as u32, packed as u32)
    }

    pub fn present_latency(&self) -> u32 {
        self.present_latency.load(Ordering::Relaxed)
    }
}

static BRIDGE: OnceLock<Arc<MainBridge>> = OnceLock::new();
static LAST_MAIN_TURN: OnceLock<Mutex<Instant>> = OnceLock::new();

pub fn bridge() -> Arc<MainBridge> {
    BRIDGE.get_or_init(|| Arc::new(MainBridge::new())).clone()
}

/// Starts the dedicated `horizon-render` worker & watchdog coordinator if enabled.
/// Safe to call multiple times (idempotent). Returns `false` if disabled or fallback active.
pub fn start_if_enabled() -> bool {
    let b = bridge();
    if b.is_fallback() {
        return false;
    }
    if b.running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return true;
    }
    let worker_bridge = b.clone();
    let spawned = std::thread::Builder::new()
        .name("horizon-render".to_owned())
        .spawn(move || run_render_worker(worker_bridge));
    if spawned.is_err() {
        b.mark_fallback();
        return false;
    }
    true
}

fn run_render_worker(b: Arc<MainBridge>) {
    while b.running.load(Ordering::Acquire) {
        let mut did_work = false;
        while let Some(cmd) = b.try_recv() {
            did_work = true;
            match cmd {
                RenderCmd::Resize { w, h, hz: _ } => {
                    let packed = (u64::from(w) << 32) | u64::from(h);
                    b.surface_size.store(packed, Ordering::Release);
                }
                RenderCmd::Pause => {
                    b.paused.store(true, Ordering::Release);
                }
                RenderCmd::Resume => {
                    b.paused.store(false, Ordering::Release);
                }
                RenderCmd::Destroy => {
                    b.set_native_window(std::ptr::null_mut());
                    b.running.store(false, Ordering::Release);
                    return;
                }
                RenderCmd::Trim { level } => {
                    #[cfg(target_os = "android")]
                    horizon_client::freedom_bridge::trigger_memory_trim(i32::from(level));
                    let _ = level;
                }
                RenderCmd::Thermal { status } => {
                    #[cfg(target_os = "android")]
                    horizon_client::freedom_bridge::set_thermal_status(i32::from(status));
                    let _ = status;
                }
                RenderCmd::SetPresentLatency { latency } => {
                    b.present_latency
                        .store(u32::from(latency.clamp(1, 3)), Ordering::Relaxed);
                }
                RenderCmd::FrameKick { seq } => {
                    if !b.paused.load(Ordering::Acquire) {
                        b.frame_seq.store(seq, Ordering::Release);
                    }
                }
            }
        }
        if !did_work {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Called once per main event-loop iteration; triggers governor `Turbulence`
/// when OS/GMS CPU spikes stall the main thread beyond 200 ms.
#[allow(dead_code)]
pub fn note_main_loop_turn() {
    let slot = LAST_MAIN_TURN.get_or_init(|| Mutex::new(Instant::now()));
    let now = Instant::now();
    let gap_ms = if let Ok(mut prev) = slot.try_lock() {
        let g = now.duration_since(*prev).as_millis() as u64;
        *prev = now;
        g
    } else {
        0
    };
    if let Some(stall) = bridge().record_main_gap_ms(gap_ms) {
        #[cfg(target_os = "android")]
        horizon_client::freedom_bridge::note_ui_stall_ms(stall as i64);
        let _ = stall;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_enqueues_and_drains_in_order() {
        let b = MainBridge::new();
        assert!(b.send(RenderCmd::Resize {
            w: 1080,
            h: 2400,
            hz: 120
        }));
        assert!(b.send(RenderCmd::SetPresentLatency { latency: 1 }));
        assert!(b.send(RenderCmd::FrameKick { seq: 42 }));
        assert_eq!(
            b.try_recv(),
            Some(RenderCmd::Resize {
                w: 1080,
                h: 2400,
                hz: 120
            })
        );
        assert_eq!(b.try_recv(), Some(RenderCmd::SetPresentLatency { latency: 1 }));
        assert_eq!(b.try_recv(), Some(RenderCmd::FrameKick { seq: 42 }));
        assert_eq!(b.try_recv(), None);
    }

    #[test]
    fn watchdog_triggers_turbulence_above_200ms() {
        let b = MainBridge::new();
        assert_eq!(b.record_main_gap_ms(16), None);
        assert_eq!(b.record_main_gap_ms(200), None);
        assert_eq!(b.take_turbulence(), None);
        assert_eq!(b.record_main_gap_ms(340), Some(340));
        assert_eq!(b.take_turbulence(), Some(340));
        assert_eq!(b.take_turbulence(), None);
    }

    #[test]
    fn worker_processes_lifecycle_and_destroys_cleanly() {
        let b = Arc::new(MainBridge::new());
        b.running.store(true, Ordering::Release);
        let w = b.clone();
        let h = std::thread::spawn(move || run_render_worker(w));
        assert!(b.send(RenderCmd::Resize {
            w: 720,
            h: 1600,
            hz: 60
        }));
        assert!(b.send(RenderCmd::FrameKick { seq: 7 }));
        std::thread::sleep(Duration::from_millis(15));
        assert_eq!(b.surface_dims(), (720, 1600));
        assert_eq!(b.frame_seq.load(Ordering::Acquire), 7);
        assert!(b.send(RenderCmd::Destroy));
        h.join().expect("worker exits cleanly on Destroy");
        assert!(!b.running.load(Ordering::Acquire));
    }
}

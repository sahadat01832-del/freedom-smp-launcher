//! Phase 4 `P4-601`: sub-second EMA + p95 frame governor.
//!
//! The governor is **non-persistent**: it only changes live overrides and
//! never writes settings files, so the next launch always starts from the
//! player's options. Its ladder cuts cheap things first and restores them in
//! reverse after a calm cooldown:
//!
//! 1. TAA off
//! 2. OIT off
//! 3. particles minimal
//! 4. LOD detail reduced (never the user's render distance)
//! 5. 5% resolution-scale steps down to the 50% floor, then a 30 fps cap
//!
//! Inputs are elapsed frame times, the Android thermal status, and the main
//! thread stall pulse from `freedom_bridge`. Slow frames step up at most once
//! every 250 ms (two steps on a severe thermal/stall signal). Fast, cool
//! frames restore one step per 1.2 s after 6 s of calm.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const PRESSURE_EMA_MS: f32 = 22.0;
const PRESSURE_P95_MS: f32 = 26.0;
const CALM_EMA_MS: f32 = 18.0;
const CALM_P95_MS: f32 = 21.0;
const STEP_INTERVAL_MS: u64 = 250;
const RESTORE_COOLDOWN_MS: u64 = 6_000;
const RESTORE_INTERVAL_MS: u64 = 1_200;
const WINDOW_SAMPLES: usize = 90;
const P95_WINDOW: usize = 45;
const MAX_FIXED_LEVEL: u8 = 4;
const SCALE_STEP: u32 = 5;
const SCALE_FLOOR: u32 = 50;
const MAX_LEVEL: u8 = 20;

/// Live overrides produced from the governor's current level and the
/// player's base options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overrides {
    pub taa: bool,
    pub oit: bool,
    pub particles: u8,
    pub reduce_lod: bool,
    pub resolution_scale: u32,
    pub fps_cap: Option<u32>,
}

impl Overrides {
    pub fn from_level(
        level: u8,
        base_taa: bool,
        base_oit: bool,
        base_particles: u8,
        base_scale: u32,
    ) -> Self {
        let level = level.min(MAX_LEVEL);
        let base_scale = base_scale.clamp(SCALE_FLOOR, 200);
        let taa = base_taa && level < 1;
        let oit = base_oit && level < 2;
        let particles = if level >= 3 {
            base_particles.max(2)
        } else {
            base_particles
        };
        let reduce_lod = level >= MAX_FIXED_LEVEL;
        let scale = if level > MAX_FIXED_LEVEL {
            base_scale.saturating_sub(u32::from(level - MAX_FIXED_LEVEL) * SCALE_STEP)
                .max(SCALE_FLOOR)
        } else {
            base_scale
        };
        let fps_cap = (scale <= SCALE_FLOOR).then_some(30);
        Self {
            taa,
            oit,
            particles,
            reduce_lod,
            resolution_scale: scale,
            fps_cap,
        }
    }
}

#[derive(Debug)]
pub struct Governor {
    ema_ms: f32,
    samples: VecDeque<f32>,
    level: u8,
    last_step_ms: u64,
    calm_since_ms: Option<u64>,
    last_restore_ms: u64,
    base_scale: u32,
}

impl Default for Governor {
    fn default() -> Self {
        Self {
            ema_ms: 0.0,
            samples: VecDeque::with_capacity(WINDOW_SAMPLES),
            level: 0,
            last_step_ms: 0,
            calm_since_ms: None,
            last_restore_ms: 0,
            base_scale: 100,
        }
    }
}

impl Governor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn level(&self) -> u8 {
        self.level
    }

    pub fn ema_ms(&self) -> f32 {
        self.ema_ms
    }

    pub fn set_base_scale(&mut self, scale: u32) {
        self.base_scale = scale.clamp(SCALE_FLOOR, 200);
    }

    /// 95th percentile of the newest frame-time samples.
    pub fn p95_ms(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let start = self.samples.len().saturating_sub(P95_WINDOW);
        let mut sorted: Vec<f32> = self.samples.iter().skip(start).copied().collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let idx = ((sorted.len() - 1) as f32 * 0.95).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    pub fn max_level_for(&self, base_scale: u32) -> u8 {
        let base = base_scale.clamp(SCALE_FLOOR, 200);
        let scale_steps = base.saturating_sub(SCALE_FLOOR).div_ceil(SCALE_STEP).max(1);
        (MAX_FIXED_LEVEL + scale_steps as u8).min(MAX_LEVEL)
    }

    /// Feed one frame. `frame_ms` is the elapsed frame time in ms, `thermal`
    /// is `PowerManager.THERMAL_STATUS_*` (0 none .. 6 shutdown), and
    /// `ui_stall_ms` is the biggest main-thread stall since the last frame.
    /// Returns true when the ladder level changed.
    pub fn tick(&mut self, now_ms: u64, frame_ms: f32, thermal: i32, ui_stall_ms: i64) -> bool {
        let frame_ms = frame_ms.clamp(1.0, 500.0);
        self.samples.push_back(frame_ms);
        while self.samples.len() > WINDOW_SAMPLES {
            self.samples.pop_front();
        }
        // Fast attack, slow release EMA (sub-second at 30+ fps).
        let alpha = if frame_ms > self.ema_ms { 0.30 } else { 0.08 };
        self.ema_ms = if self.ema_ms <= 0.0 {
            frame_ms
        } else {
            self.ema_ms + (frame_ms - self.ema_ms) * alpha
        };
        let p95 = self.p95_ms();
        let thermal_hot = thermal >= 3;
        let stall_hot = ui_stall_ms >= 200;
        let pressure = self.ema_ms > PRESSURE_EMA_MS || p95 > PRESSURE_P95_MS || thermal_hot || stall_hot;
        let max_level = self.max_level_for(self.base_scale);
        let previous = self.level;
        if pressure {
            self.calm_since_ms = None;
            let severe = thermal >= 4 || ui_stall_ms >= 300;
            let wait = if severe { 100 } else { STEP_INTERVAL_MS };
            if self.level < max_level && now_ms.saturating_sub(self.last_step_ms) >= wait {
                let step = if severe { 2 } else { 1 };
                self.level = (self.level + step).min(max_level);
                self.last_step_ms = now_ms;
            }
        } else {
            let calm = self.ema_ms < CALM_EMA_MS
                && p95 < CALM_P95_MS
                && thermal <= 1
                && ui_stall_ms == 0;
            if calm && self.level > 0 {
                let since = *self.calm_since_ms.get_or_insert(now_ms);
                if now_ms.saturating_sub(since) >= RESTORE_COOLDOWN_MS
                    && now_ms.saturating_sub(self.last_restore_ms) >= RESTORE_INTERVAL_MS
                {
                    self.level = self.level.saturating_sub(1);
                    self.last_restore_ms = now_ms;
                }
            } else if calm {
                self.calm_since_ms.get_or_insert(now_ms);
            } else {
                self.calm_since_ms = None;
            }
        }
        self.level != previous
    }

    pub fn overrides(&self, base_taa: bool, base_oit: bool, base_particles: u8, base_scale: u32) -> Overrides {
        Overrides::from_level(self.level, base_taa, base_oit, base_particles, base_scale)
    }

    pub fn reduce_lod(&self) -> bool {
        self.level >= MAX_FIXED_LEVEL
    }
}

static GLOBAL: OnceLock<Mutex<Governor>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();
static LAST_FRAME: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

pub fn enabled() -> bool {
    crate::freedom_bridge::frame_governor_enabled()
}

/// Current live governor level (0 when disabled). Cheap check for callers that
/// only need to re-apply UI overrides when the level actually changed.
pub fn current_level() -> u8 {
    if !enabled() {
        return 0;
    }
    GLOBAL
        .get()
        .and_then(|lock| lock.lock().ok().map(|g| g.level))
        .unwrap_or(0)
}

fn global() -> &'static Mutex<Governor> {
    GLOBAL.get_or_init(|| Mutex::new(Governor::new()))
}

/// Per-frame entry point called during 3D gameplay. Reads the thermal and
/// main-thread stall signals and updates the global governor when the flag
/// is on. Drains the stall pulse so a single stall counts once.
pub fn observe_frame(in_gameplay: bool) -> bool {
    if !enabled() {
        // Ensure stale stall signals or a previously elevated level never affect graphics.
        let _ = crate::freedom_bridge::take_ui_stall_ms();
        if let Some(lock) = GLOBAL.get()
            && let Ok(mut gov) = lock.lock()
            && gov.level != 0
        {
            gov.level = 0;
            gov.calm_since_ms = None;
        }
        return false;
    }
    let now = Instant::now();
    let start = START.get_or_init(|| now);
    let now_ms = now.duration_since(*start).as_millis() as u64;
    let thermal = crate::freedom_bridge::thermal_status();
    let stall = crate::freedom_bridge::take_ui_stall_ms();
    if !in_gameplay {
        return false;
    }
    let last_lock = LAST_FRAME.get_or_init(|| Mutex::new(None));
    let frame_ms = {
        let Ok(mut last) = last_lock.lock() else {
            return false;
        };
        let previous = last.replace(now);
        previous.map_or(16.7, |p| now.duration_since(p).as_secs_f32() * 1000.0)
    };
    let Ok(mut gov) = global().lock() else {
        return false;
    };
    gov.tick(now_ms, frame_ms, thermal, stall)
}

/// Live overrides for the UI/options apply path. Returns the base options
/// unchanged when the flag is off.
pub fn overrides(
    base_taa: bool,
    base_oit: bool,
    base_particles: u8,
    base_scale: u32,
) -> Overrides {
    if !enabled() {
        return Overrides {
            taa: base_taa,
            oit: base_oit,
            particles: base_particles,
            reduce_lod: false,
            resolution_scale: base_scale,
            fps_cap: None,
        };
    }
    let Ok(gov) = global().lock() else {
        return Overrides::from_level(0, base_taa, base_oit, base_particles, base_scale);
    };
    gov.overrides(base_taa, base_oit, base_particles, base_scale)
}

pub fn effective_particles(base: u8) -> u8 {
    overrides(true, true, base, 100).particles
}

pub fn reduce_lod() -> bool {
    if !enabled() {
        return false;
    }
    global().lock().map(|g| g.reduce_lod()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_cuts_taa_oit_particles_lod_then_scale_in_order() {
        let base = Overrides::from_level(0, true, true, 0, 100);
        assert_eq!(base.taa, true);
        assert_eq!(base.oit, true);
        assert_eq!(base.particles, 0);
        assert!(!base.reduce_lod);
        assert_eq!(base.resolution_scale, 100);
        assert_eq!(base.fps_cap, None);

        let l1 = Overrides::from_level(1, true, true, 0, 100);
        assert!(!l1.taa && l1.oit);
        let l2 = Overrides::from_level(2, true, true, 0, 100);
        assert!(!l2.taa && !l2.oit);
        let l3 = Overrides::from_level(3, true, true, 0, 100);
        assert_eq!(l3.particles, 2);
        let l4 = Overrides::from_level(4, true, true, 0, 100);
        assert!(l4.reduce_lod);
        let l5 = Overrides::from_level(5, true, true, 0, 100);
        assert_eq!(l5.resolution_scale, 95);
        let l14 = Overrides::from_level(14, true, true, 0, 100);
        assert_eq!(l14.resolution_scale, 50);
        assert_eq!(l14.fps_cap, Some(30));
        // Low user scale never goes below 50%.
        assert_eq!(Overrides::from_level(20, true, true, 0, 60).resolution_scale, 50);
    }

    #[test]
    fn p95_recovers_below_25ms_within_two_seconds_of_light_frames() {
        let mut g = Governor::new();
        let mut now = 0u64;
        for _ in 0..90 {
            g.tick(now, 40.0, 0, 0);
            now += 16;
        }
        assert!(g.p95_ms() > 25.0);
        assert!(g.level() > 0);
        let pressure_level = g.level();
        // Two seconds of 14 ms frames at 60 fps.
        for _ in 0..120 {
            g.tick(now, 14.0, 0, 0);
            now += 16;
        }
        assert!(g.p95_ms() < 25.0, "p95={}", g.p95_ms());
        assert!(g.ema_ms() < 18.0);
        // Level is still elevated just after pressure (restore has a cooldown).
        assert_eq!(g.level(), pressure_level);
    }

    #[test]
    fn restores_after_calm_cooldown_and_is_non_persistent() {
        let mut g = Governor::new();
        let mut now = 10_000u64;
        // Thermal stress steps up quickly, including 2-step jumps on severe.
        g.tick(now, 16.0, 4, 0);
        now += 200;
        g.tick(now, 16.0, 4, 0);
        let peak = g.level();
        assert!(peak >= 3, "severe heat should climb the ladder: {peak}");
        // Cool and fast for longer than the cooldown.
        now += 1000;
        for _ in 0..900 {
            g.tick(now, 12.0, 0, 0);
            now += 16;
        }
        assert_eq!(g.level(), 0, "settings must restore after cooldown");
        // A new launch / fresh governor has no remembered level.
        assert_eq!(Governor::new().level(), 0);
    }

    #[test]
    fn main_thread_stall_pulse_counts_as_pressure() {
        let mut g = Governor::new();
        let mut now = 0u64;
        for _ in 0..20 {
            g.tick(now, 12.0, 0, 0);
            now += 16;
        }
        assert_eq!(g.level(), 0);
        g.tick(now, 12.0, 0, 250);
        assert!(g.level() >= 1);
    }

    #[test]
    fn low_scale_does_not_cut_render_distance_or_go_below_floor() {
        let o = Overrides::from_level(20, true, true, 0, 60);
        assert_eq!(o.resolution_scale, 50);
        assert_eq!(o.fps_cap, Some(30));
        assert!(o.reduce_lod);
        // No field touches render_distance: the ladder never lowers it.
    }

    #[test]
    fn disabled_governor_never_alters_settings_under_stress() {
        // Default in v1.7.0 is OFF (100% manual control).
        assert!(!enabled());
        crate::freedom_bridge::set_thermal_status(6); // THERMAL_STATUS_SHUTDOWN
        crate::freedom_bridge::note_ui_stall_ms(500);
        for _ in 0..30 {
            assert!(!observe_frame(true));
        }
        let o = overrides(true, true, 0, 100);
        assert_eq!(
            o,
            Overrides {
                taa: true,
                oit: true,
                particles: 0,
                reduce_lod: false,
                resolution_scale: 100,
                fps_cap: None,
            }
        );
        assert_eq!(effective_particles(0), 0);
        assert_eq!(effective_particles(1), 1);
        assert!(!reduce_lod());
        crate::freedom_bridge::set_thermal_status(0);
    }
}

//! Frame-local terrain transfer scheduling. This does not change view distance,
//! simulation rate or mesh quality. One oversized section may always advance.
use std::time::Duration;

pub struct UploadBudget {
    count_limit: usize,
    byte_limit: u64,
    time_limit: Option<Duration>,
    count: usize,
    bytes: u64,
}
impl UploadBudget {
    /// Use a little of the previous frame's GPU/display wait when there is
    /// headroom, without turning a slow frame into an unlimited upload batch.
    pub fn with_wait(count_limit: usize, byte_limit: u64, mobile: bool, wait: Duration) -> Self {
        let mut budget = Self::new(count_limit, byte_limit, mobile);
        if mobile {
            budget.time_limit =
                Some((wait / 4).clamp(Duration::from_millis(2), Duration::from_millis(8)));
        }
        budget
    }
    /// Frame-state aware budget for Android: prevents a missed VSync wait or
    /// active camera/menu interaction from triggering multi-millisecond mesh upload stalls,
    /// while keeping a streaming floor so newly arrived chunks never starve while moving.
    pub fn with_frame_state(
        count_limit: usize,
        byte_limit: u64,
        mobile: bool,
        wait: Duration,
        frame_dt: Duration,
        interactive: bool,
    ) -> Self {
        let mut budget = if mobile {
            Self::new(count_limit, byte_limit, true)
        } else {
            Self::with_wait(count_limit, byte_limit, false, wait)
        };
        if mobile {
            let max_upload: u64 = 4 << 20;
            let max_time = if crate::android_runtime::gpu_batching() {
                Duration::from_millis(4)
            } else {
                Duration::from_millis(3)
            };
            let boost = budget.byte_limit >= (4 << 20);
            // Non-starving walking upload pacing (16-96 sections/frame, 4 MiB/frame cap):
            // keeps newly streamed terrain and border remeshes flowing continuously
            // on Mali-G52 / Adreno / GLES 3.0 phones while walking without spike stalls.
            let floor_bytes = (2u64 << 20).min(max_upload);
            let floor_count = 16usize;
            let max_count = 96usize;
            budget.count_limit = if budget.count_limit == 0 {
                max_count
            } else {
                budget.count_limit.clamp(floor_count, max_count)
            };
            if boost {
                budget.byte_limit = budget.byte_limit.min(max_upload);
                budget.time_limit = Some(max_time);
            } else if frame_dt > Duration::from_millis(18) || interactive {
                budget.byte_limit = budget.byte_limit.clamp(floor_bytes, max_upload);
                budget.time_limit = Some(max_time);
            } else {
                budget.byte_limit = budget.byte_limit.min(max_upload);
                budget.time_limit = Some(max_time);
            }
        }
        budget
    }
    pub fn new(count_limit: usize, byte_limit: u64, mobile: bool) -> Self {
        Self {
            count_limit,
            byte_limit: match (byte_limit, mobile) {
                (0, true) => 8 << 20,
                (bytes, true) => bytes.min(8 << 20),
                (bytes, false) => bytes,
            },
            time_limit: mobile.then_some(Duration::from_millis(2)),
            count: 0,
            bytes: 0,
        }
    }
    pub fn allows(&self, bytes: u64, elapsed: Duration) -> bool {
        self.count == 0
            || ((self.count_limit == 0 || self.count < self.count_limit)
                && (self.byte_limit == 0 || self.bytes.saturating_add(bytes) <= self.byte_limit)
                && self.time_limit.is_none_or(|limit| elapsed < limit))
    }
    pub fn record(&mut self, bytes: u64) {
        self.count += 1;
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_stops_a_backlog_without_starving_large_sections() {
        let mut budget = UploadBudget::new(0, 0, true);
        assert!(budget.allows(20 << 20, Duration::from_secs(1)));
        budget.record(20 << 20);
        assert!(!budget.allows(1, Duration::ZERO));
        let next_frame = UploadBudget::new(0, 0, true);
        assert!(next_frame.allows(20 << 20, Duration::ZERO));
    }
    #[test]
    fn elapsed_work_yields_even_with_small_meshes() {
        let mut budget = UploadBudget::new(0, 0, true);
        budget.record(32);
        assert!(budget.allows(32, Duration::from_millis(1)));
        assert!(!budget.allows(32, Duration::from_millis(2)));
    }
    #[test]
    fn gpu_wait_adds_bounded_headroom() {
        let mut budget = UploadBudget::with_wait(0, 0, true, Duration::from_millis(40));
        budget.record(32);
        assert!(budget.allows(32, Duration::from_millis(6)));
        assert!(!budget.allows(32, Duration::from_millis(8)));
    }
    #[test]
    fn interactive_mobile_keeps_a_streaming_floor() {
        // Moving with the joystick keeps `interactive` true every frame: the
        // budget must allow 16-96 sections and at least 2 MiB (capped at 4 MiB).
        let budget = UploadBudget::with_frame_state(
            2,
            512 << 10,
            true,
            Duration::from_millis(16),
            Duration::from_millis(10),
            true,
        );
        assert!(budget.allows(2 << 20, Duration::ZERO));
        let mut spent = budget;
        spent.record(2 << 20);
        assert!(!spent.allows(64, Duration::ZERO));
        assert_eq!(spent.count_limit, 16);
        let unlimited = UploadBudget::with_frame_state(
            0,
            0,
            true,
            Duration::from_millis(16),
            Duration::from_millis(16),
            true,
        );
        assert_eq!(unlimited.count_limit, 96);
        assert_eq!(unlimited.byte_limit, 4 << 20);
        // Slow frames keep the same floor instead of dropping to 1 MiB/1 ms.
        let slow = UploadBudget::with_frame_state(
            2,
            512 << 10,
            true,
            Duration::from_millis(40),
            Duration::from_millis(30),
            false,
        );
        assert!(slow.allows(1500 << 10, Duration::ZERO));
    }
    #[test]
    fn user_limits_remain_stricter_and_desktop_unlimited_is_unchanged() {
        let mut count = UploadBudget::new(1, 0, true);
        count.record(8);
        assert!(!count.allows(8, Duration::ZERO));
        let mut bytes = UploadBudget::new(0, 64, true);
        bytes.record(32);
        assert!(!bytes.allows(33, Duration::ZERO));
        let mut desktop = UploadBudget::new(0, 0, false);
        desktop.record(1 << 30);
        assert!(desktop.allows(1 << 30, Duration::from_secs(30)));
    }
}

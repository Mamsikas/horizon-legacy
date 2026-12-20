//! Efficient sleeps even in the last fraction of a millisecond. On Win7 a
//! short Sleep can cost a full system tick. Ask for finer granularity only
//! after observing a late wake, and only while the game actually needs it.
const LATE_NS: i64 = 1_500_000;
const IDLE_NS: i64 = 1_000_000_000;

#[derive(Default)]
pub struct FrameTimer {
    last_wait: Option<i64>,
    period: Option<Period>,
}

impl FrameTimer {
    /// Times use the same monotonic clock as the frame limiter. A frame that
    /// ran over budget before pacing cannot trigger or renew the request.
    pub fn observe(&mut self, before: i64, deadline: i64, after: i64) {
        if before >= deadline {
            if self.last_wait.is_some_and(|last| after - last >= IDLE_NS) {
                self.release();
            }
            return;
        }
        if self.last_wait.is_none() {
            if after - deadline < LATE_NS {
                return;
            }
            // One attempt per run of waits, including unsupported systems.
            self.period = Period::request();
        }
        self.last_wait = Some(after);
    }

    pub fn release(&mut self) {
        self.period = None;
        self.last_wait = None;
    }

    pub fn requested(&self) -> bool {
        self.period.is_some()
    }
}

// Never clone this guard. Each successful begin must have exactly one end,
// including on focus loss, an interrupted test or renderer shutdown.
struct Period;
#[cfg(all(windows, not(test)))]
impl Period {
    fn request() -> Option<Self> {
        // SAFETY: WinMM accepts a period in milliseconds, with zero for success.
        let status = unsafe { windows::Win32::Media::timeBeginPeriod(1) };
        if status == 0 { Some(Self) } else { None }
    }
}
#[cfg(all(windows, not(test)))]
impl Drop for Period {
    fn drop(&mut self) {
        // SAFETY: a guard exists only after a matching successful request.
        unsafe {
            windows::Win32::Media::timeEndPeriod(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    thread_local! { static ACTIVE: Cell<i32> = const { Cell::new(0) }; }

    impl Period {
        pub(super) fn request() -> Option<Self> {
            ACTIVE.with(|n| n.set(n.get() + 1));
            Some(Self)
        }
    }

    impl Drop for Period {
        fn drop(&mut self) {
            ACTIVE.with(|n| n.set(n.get() - 1));
        }
    }

    #[test]
    fn late_sleeps_only_and_balanced_release() {
        let mut timer = FrameTimer::default();
        timer.observe(20, 10, 20 + LATE_NS);
        timer.observe(0, 10, 10 + LATE_NS - 1);
        assert!(!timer.requested());
        for i in 1..=10 {
            let target = i * 10_000_000;
            timer.observe(target - 1, target, target + LATE_NS);
        }
        ACTIVE.with(|n| assert_eq!(n.get(), 1));
        timer.observe(900_000_000, 900_000_001, 900_000_002);
        timer.observe(IDLE_NS + 100_000_000, 1, IDLE_NS + 100_000_001);
        assert!(timer.requested());
        timer.observe(IDLE_NS + 900_000_002, 1, IDLE_NS + 900_000_002);
        assert!(!timer.requested());
        timer.observe(1, 2, LATE_NS + 2);
        timer.release();
        timer.release();
        timer.observe(1, 2, LATE_NS + 2);
        drop(timer);
        ACTIVE.with(|n| assert_eq!(n.get(), 0));
    }
}

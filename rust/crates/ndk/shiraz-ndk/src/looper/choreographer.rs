// SPDX-License-Identifier: GPL-3.0-only
//! Monotonic pacing and frame callbacks, following Shiraz's VsyncPhaseTracker.
use super::{CURRENT, Looper, Task};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// A phase-aligned clock. The epoch is the origin of the fallback period grid.
/// A presenter can supply a more accurate timestamp and measured period.
#[derive(Clone, Debug)]
pub struct VsyncPhase {
    epoch: Instant,
    anchor: Option<Instant>,
    period: Duration,
    ticks: u64,
}
impl VsyncPhase {
    pub fn new(epoch: Instant) -> Self {
        Self {
            epoch,
            anchor: None,
            period: Duration::from_nanos(16_666_667),
            ticks: 0,
        }
    }
    pub fn set_refresh_rate(&mut self, hz: f64) -> bool {
        if !(24.0..=480.0).contains(&hz) {
            return false;
        }
        self.set_period(Duration::from_nanos((1_000_000_000.0 / hz).round() as u64))
    }
    pub fn set_period(&mut self, period: Duration) -> bool {
        if !(Duration::from_millis(2)..=Duration::from_millis(50)).contains(&period) {
            return false;
        }
        self.period = period;
        true
    }
    pub fn note_vsync(&mut self, phase: Instant, period: Option<Duration>) {
        if let Some(period) = period {
            self.set_period(period);
        }
        self.anchor = Some(phase);
        self.ticks = self.ticks.saturating_add(1);
    }
    pub fn period(&self) -> Duration {
        self.period
    }
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    fn next_after(&self, phase: Instant, after: Instant) -> Option<Instant> {
        if after < phase {
            return Some(phase);
        }
        let remainder = (after - phase).as_nanos() % self.period.as_nanos();
        after.checked_add(self.period - Duration::from_nanos(remainder as u64))
    }
    /// Return the first tick strictly after the requested instant. Ignore
    /// timestamps in the future or at least 250 ms old at scheduling time.
    pub fn next_due(&self, requested: Instant, current: Instant) -> Option<Instant> {
        if let Some(anchor) = self.anchor
            && current
                .checked_duration_since(anchor)
                .is_some_and(|age| age < Duration::from_millis(250))
        {
            return self.next_after(anchor, requested.max(anchor));
        }
        self.next_after(self.epoch, requested)
    }
}

/// Clones share a frame clock and enqueue callbacks on the same looper.
#[derive(Clone)]
pub struct Choreographer {
    looper: Looper,
    phase: Arc<Mutex<VsyncPhase>>,
}
impl Choreographer {
    pub fn new(looper: Looper) -> Self {
        let mut phase = VsyncPhase::new(Instant::now());
        if let Some(hz) = std::env::var("SHIRAZ_REFRESH_HZ")
            .ok()
            .and_then(|v| v.trim().parse().ok())
        {
            phase.set_refresh_rate(hz);
        }
        Self {
            looper,
            phase: Arc::new(Mutex::new(phase)),
        }
    }
    /// The current thread has a choreographer only after Looper::prepare.
    pub fn for_thread() -> Option<Self> {
        CURRENT
            .try_with(|slot| {
                let p = slot.get()?;
                Some(p.frames.get_or_init(|| Self::new(p.looper.clone())).clone())
            })
            .ok()
            .flatten()
    }
    pub fn set_refresh_rate(&self, hz: f64) -> bool {
        self.phase.lock().unwrap().set_refresh_rate(hz)
    }
    pub fn note_vsync(&self, phase: Instant) {
        self.phase.lock().unwrap().note_vsync(phase, None);
    }
    pub fn note_vsync_period(&self, phase: Instant, period: Duration) {
        self.phase.lock().unwrap().note_vsync(phase, Some(period));
    }
    pub fn period(&self) -> Duration {
        self.phase.lock().unwrap().period()
    }
    /// Predict a frame relative to the most recently supplied phase. Scheduling
    /// through post_frame also checks freshness against the live clock.
    pub fn next_frame(&self, after: Instant) -> Option<Instant> {
        let p = self.phase.lock().unwrap();
        p.next_after(p.anchor.unwrap_or(p.epoch), after)
    }
    /// Return the target deadline. The callback receives the actual dispatch
    /// time, which can be later if the owner thread is busy.
    pub fn post_frame(
        &self,
        delay: Duration,
        callback: impl FnOnce(Instant) + Send + 'static,
    ) -> Option<Instant> {
        let now = Instant::now();
        let target = self
            .phase
            .lock()
            .unwrap()
            .next_due(now.checked_add(delay)?, now)?;
        self.looper
            .schedule(
                target,
                Task {
                    frame_clock: Some(self.phase.clone()),
                    run: Box::new(callback),
                },
            )
            .then_some(target)
    }
}

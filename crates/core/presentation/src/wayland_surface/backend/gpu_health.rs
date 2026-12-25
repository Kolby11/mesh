//! Decides what a GPU fault costs: one frame, a pause with backoff, or the
//! session's GPU path. Pure state, so the policy is tested without a device.

use std::time::{Duration, Instant};

/// How long the scene worker may hold queued work without finishing any
/// render before presentation stops waiting for it.
pub(super) const STALL_DEADLINE: Duration = Duration::from_secs(2);
const BACKOFF_BASE: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Fault-free GPU time after which earlier faults no longer count.
const HEALTHY_RESET: Duration = Duration::from_secs(60);
/// Consecutive frame or device failures tolerated before the GPU path is
/// given up for the session. Stalls never count: a slow machine recovers.
const MAX_HARD_FAULTS: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GpuFault {
    /// The worker finished nothing within [`STALL_DEADLINE`]. Its context is
    /// intact; it resumes once it answers again.
    Stall,
    /// One frame could not be queued or rendered (budget, capacity,
    /// allocation). The context still works.
    Frame,
    /// The context, export or compositor import failed. The worker is
    /// replaced before the next attempt.
    Device,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FaultResponse {
    /// Keep the GPU path; the failed frame is repainted.
    RepaintFrame,
    /// Paint on the CPU for `backoff`, then try the GPU again. `restart`
    /// asks for a fresh worker and context.
    Suspend { backoff: Duration, restart: bool },
    /// Paint on the CPU for the rest of the session.
    Disable,
}

#[derive(Debug, Default)]
pub(super) struct GpuHealth {
    /// Faults since the last healthy period; selects the backoff.
    strikes: u32,
    /// Frame and device faults among `strikes`; selects permanent fallback.
    hard_faults: u32,
    /// When the first frame since the last fault was presented.
    healthy_since: Option<Instant>,
    total_faults: u32,
    last_fault: Option<String>,
}

impl GpuHealth {
    pub(super) fn record_fault(
        &mut self,
        fault: GpuFault,
        reason: &str,
        now: Instant,
    ) -> FaultResponse {
        if self
            .healthy_since
            .is_some_and(|since| now.saturating_duration_since(since) >= HEALTHY_RESET)
        {
            self.strikes = 0;
            self.hard_faults = 0;
        }
        self.strikes = self.strikes.saturating_add(1);
        self.total_faults = self.total_faults.saturating_add(1);
        self.last_fault = Some(reason.to_owned());
        if fault == GpuFault::Frame && self.strikes == 1 {
            self.healthy_since = None;
            return FaultResponse::RepaintFrame;
        }
        self.healthy_since = None;
        if fault != GpuFault::Stall {
            self.hard_faults += 1;
            if self.hard_faults > MAX_HARD_FAULTS {
                return FaultResponse::Disable;
            }
        }
        FaultResponse::Suspend {
            backoff: self.backoff(),
            restart: fault == GpuFault::Device,
        }
    }

    /// A GPU frame was committed. The first one since the last fault starts
    /// the fault-free [`HEALTHY_RESET`] that clears the strikes. Resuming
    /// alone proves nothing: an idle desktop may not paint for minutes.
    pub(super) fn record_presented(&mut self, now: Instant) {
        self.healthy_since.get_or_insert(now);
    }

    pub(super) fn total_faults(&self) -> u32 {
        self.total_faults
    }

    pub(super) fn last_fault(&self) -> Option<&str> {
        self.last_fault.as_deref()
    }

    fn backoff(&self) -> Duration {
        let doublings = self.strikes.saturating_sub(1).min(16);
        BACKOFF_BASE
            .saturating_mul(1 << doublings)
            .min(BACKOFF_MAX)
    }
}

/// When the oldest unfinished frame counts as a stall. The clock restarts
/// whenever the worker finishes any render, so frames queued behind other
/// surfaces on a loaded machine are not mistaken for a wedged worker.
pub(super) fn stall_deadline(submitted: Instant, last_progress: Option<Instant>) -> Instant {
    last_progress.map_or(submitted, |progress| progress.max(submitted)) + STALL_DEADLINE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suspend(seconds: u64, restart: bool) -> FaultResponse {
        FaultResponse::Suspend {
            backoff: Duration::from_secs(seconds),
            restart,
        }
    }

    #[test]
    fn a_single_failed_frame_costs_only_that_frame() {
        let mut health = GpuHealth::default();
        let now = Instant::now();
        assert_eq!(
            health.record_fault(GpuFault::Frame, "budget", now),
            FaultResponse::RepaintFrame
        );
        assert_eq!(health.total_faults(), 1);
        assert_eq!(health.last_fault(), Some("budget"));
    }

    #[test]
    fn a_frame_that_keeps_failing_suspends_with_growing_backoff_then_disables() {
        let mut health = GpuHealth::default();
        let now = Instant::now();
        assert_eq!(
            health.record_fault(GpuFault::Frame, "budget", now),
            FaultResponse::RepaintFrame
        );
        let responses: Vec<_> = (0..5)
            .map(|_| health.record_fault(GpuFault::Frame, "budget", now))
            .collect();
        assert_eq!(
            responses,
            [
                suspend(2, false),
                suspend(4, false),
                suspend(8, false),
                suspend(16, false),
                FaultResponse::Disable,
            ]
        );
    }

    #[test]
    fn stalls_back_off_but_never_disable_the_gpu() {
        let mut health = GpuHealth::default();
        let now = Instant::now();
        let mut backoffs = Vec::new();
        for _ in 0..40 {
            match health.record_fault(GpuFault::Stall, "stall", now) {
                FaultResponse::Suspend {
                    backoff,
                    restart: false,
                } => backoffs.push(backoff.as_secs()),
                other => panic!("a stall must only suspend, got {other:?}"),
            }
        }
        assert_eq!(backoffs[..6], [1, 2, 4, 8, 16, 30]);
        assert!(backoffs[6..].iter().all(|backoff| *backoff == 30));
    }

    #[test]
    fn device_faults_restart_the_worker_and_disable_after_the_limit() {
        let mut health = GpuHealth::default();
        let now = Instant::now();
        let responses: Vec<_> = (0..5)
            .map(|_| health.record_fault(GpuFault::Device, "context lost", now))
            .collect();
        assert_eq!(
            responses,
            [
                suspend(1, true),
                suspend(2, true),
                suspend(4, true),
                suspend(8, true),
                FaultResponse::Disable,
            ]
        );
    }

    #[test]
    fn stalls_do_not_bring_a_later_device_fault_closer_to_disabling() {
        let mut health = GpuHealth::default();
        let now = Instant::now();
        for _ in 0..10 {
            health.record_fault(GpuFault::Stall, "stall", now);
        }
        assert_eq!(
            health.record_fault(GpuFault::Device, "export", now),
            suspend(30, true)
        );
    }

    #[test]
    fn a_healthy_period_forgives_earlier_faults() {
        let mut health = GpuHealth::default();
        let start = Instant::now();
        for _ in 0..4 {
            health.record_fault(GpuFault::Device, "export", start);
        }
        health.record_presented(start);
        let recovered = start + HEALTHY_RESET;
        assert_eq!(
            health.record_fault(GpuFault::Device, "export", recovered),
            suspend(1, true)
        );
        assert_eq!(health.total_faults(), 5);
    }

    #[test]
    fn faults_soon_after_a_presented_frame_keep_their_strikes() {
        let mut health = GpuHealth::default();
        let start = Instant::now();
        health.record_fault(GpuFault::Stall, "stall", start);
        health.record_presented(start + Duration::from_secs(1));
        assert_eq!(
            health.record_fault(GpuFault::Stall, "stall", start + Duration::from_secs(20)),
            suspend(2, false)
        );
    }

    #[test]
    fn a_worker_that_presents_nothing_after_resuming_keeps_its_strikes() {
        let mut health = GpuHealth::default();
        let mut now = Instant::now();
        let mut last = FaultResponse::RepaintFrame;
        for _ in 0..=MAX_HARD_FAULTS {
            last = health.record_fault(GpuFault::Device, "export", now);
            now += HEALTHY_RESET * 2;
        }
        assert_eq!(last, FaultResponse::Disable);
    }

    #[test]
    fn an_idle_minute_after_one_failed_frame_is_not_healthy_time() {
        let mut health = GpuHealth::default();
        let start = Instant::now();
        health.record_fault(GpuFault::Frame, "budget", start);
        assert_eq!(
            health.record_fault(GpuFault::Frame, "budget", start + HEALTHY_RESET),
            suspend(2, false)
        );
    }

    #[test]
    fn later_frames_do_not_restart_the_healthy_period() {
        let mut health = GpuHealth::default();
        let start = Instant::now();
        health.record_fault(GpuFault::Stall, "stall", start);
        health.record_presented(start);
        health.record_presented(start + HEALTHY_RESET / 2);
        assert_eq!(
            health.record_fault(GpuFault::Stall, "stall", start + HEALTHY_RESET),
            suspend(1, false)
        );
    }

    #[test]
    fn time_spent_suspended_is_not_healthy_time() {
        let mut health = GpuHealth::default();
        let start = Instant::now();
        health.record_fault(GpuFault::Stall, "stall", start);
        assert_eq!(
            health.record_fault(GpuFault::Stall, "stall", start + HEALTHY_RESET * 2),
            suspend(2, false)
        );
    }

    #[test]
    fn worker_progress_restarts_the_stall_clock() {
        let submitted = Instant::now();
        assert_eq!(stall_deadline(submitted, None), submitted + STALL_DEADLINE);
        let earlier = submitted - Duration::from_secs(5);
        assert_eq!(
            stall_deadline(submitted, Some(earlier)),
            submitted + STALL_DEADLINE
        );
        let progress = submitted + Duration::from_millis(1900);
        assert_eq!(
            stall_deadline(submitted, Some(progress)),
            progress + STALL_DEADLINE
        );
    }
}

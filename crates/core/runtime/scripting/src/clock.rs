//! The time frontend task deadlines and the component frames that drive
//! transitions, keyframes and layout animations count from.
//!
//! It is wall time. With the `manual-clock` feature a test can hold its
//! thread's clock with a [`ManualClock`] and advance it explicitly, so a
//! multi-frame animation is sampled at exact times however slowly the test
//! runs.

use std::time::{Instant, SystemTime};

/// Let `by` pass on this thread's clock: a held one advances at once, a
/// running one sleeps.
#[cfg(feature = "manual-clock")]
pub fn sleep(by: std::time::Duration) {
    if let Some(held) = HELD.get() {
        HELD.set(Some(held + by));
    } else {
        std::thread::sleep(by);
    }
}

#[cfg(feature = "manual-clock")]
thread_local! {
    static HELD: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    /// The instant and wall time at which the clock was held.
    static HELD_ORIGIN: std::cell::Cell<Option<(Instant, SystemTime)>> =
        const { std::cell::Cell::new(None) };
}

/// The current time on this thread.
pub fn now() -> Instant {
    #[cfg(feature = "manual-clock")]
    if let Some(now) = HELD.get() {
        return now;
    }
    Instant::now()
}

/// The wall-clock time matching [`now`]. While a [`ManualClock`] is held it
/// advances with that clock, so wall-aligned deadlines are deterministic.
pub fn wall_now() -> SystemTime {
    #[cfg(feature = "manual-clock")]
    if let (Some(now), Some((origin, wall))) = (HELD.get(), HELD_ORIGIN.get()) {
        return wall + now.saturating_duration_since(origin);
    }
    SystemTime::now()
}

/// Holds this thread's [`now`] until dropped; it moves only by
/// [`ManualClock::advance`]. Task deadlines set while it is held count from
/// the held time.
#[cfg(feature = "manual-clock")]
#[derive(Debug)]
pub struct ManualClock {
    _thread_bound: std::marker::PhantomData<*const ()>,
}

#[cfg(feature = "manual-clock")]
impl ManualClock {
    /// Hold this thread's clock at the current wall time.
    ///
    /// # Panics
    /// If the clock is already held on this thread.
    pub fn hold() -> Self {
        Self::hold_at(SystemTime::now())
    }

    /// Hold this thread's clock at the current instant, with [`wall_now`]
    /// reading `wall`.
    ///
    /// # Panics
    /// If the clock is already held on this thread.
    pub fn hold_at(wall: SystemTime) -> Self {
        assert!(HELD.get().is_none(), "this thread's clock is already held");
        let origin = Instant::now();
        HELD.set(Some(origin));
        HELD_ORIGIN.set(Some((origin, wall)));
        Self {
            _thread_bound: std::marker::PhantomData,
        }
    }

    pub fn advance(&self, by: std::time::Duration) {
        sleep(by);
    }
}

#[cfg(feature = "manual-clock")]
impl Drop for ManualClock {
    fn drop(&mut self) {
        HELD.set(None);
        HELD_ORIGIN.set(None);
    }
}

#[cfg(all(test, feature = "manual-clock"))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_held_clock_moves_only_when_advanced() {
        let clock = ManualClock::hold();
        let held = now();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(now(), held);
        clock.advance(Duration::from_millis(16));
        assert_eq!(now(), held + Duration::from_millis(16));
        sleep(Duration::from_secs(60));
        assert_eq!(now(), held + Duration::from_millis(60_016));
        drop(clock);
        assert!(now() >= held);
    }
}

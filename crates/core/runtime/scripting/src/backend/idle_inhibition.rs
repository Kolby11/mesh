use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// One provider generation's idle-inhibition request. The script context
/// owns the strong reference. The shell reads it through a weak reference
/// and applies it only while that generation is active.
pub struct IdleInhibition {
    requested: AtomicBool,
    resume_enabled: AtomicBool,
    previous: bool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl IdleInhibition {
    /// Wake the presentation owner on changes, including cancellation.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Self::with_previous(false, wake)
    }

    /// The initial request stays off until the provider opts in to resuming
    /// its own previous choice in the same compositor session.
    pub fn with_previous(previous: bool, wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            requested: AtomicBool::new(false),
            resume_enabled: AtomicBool::new(false),
            previous,
            wake: Box::new(wake),
        })
    }

    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    /// Only the active generation may publish this optional session choice.
    pub fn session_request(&self) -> Option<bool> {
        self.resume_enabled
            .load(Ordering::Acquire)
            .then(|| self.requested())
    }

    pub(super) fn resume(&self) -> bool {
        if !self.resume_enabled.load(Ordering::Acquire) {
            let changed = self.requested.swap(self.previous, Ordering::AcqRel) != self.previous;
            self.resume_enabled.store(true, Ordering::Release);
            if changed {
                (self.wake)();
            }
        }
        self.requested()
    }

    pub(super) fn set(&self, enabled: bool) {
        if self.requested.swap(enabled, Ordering::AcqRel) != enabled {
            (self.wake)();
        }
    }
}

impl Drop for IdleInhibition {
    fn drop(&mut self) {
        self.set(false);
    }
}

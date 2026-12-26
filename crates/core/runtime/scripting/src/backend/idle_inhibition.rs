use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// One provider generation's idle-inhibition request. The script context
/// owns the strong reference. The shell reads it through a weak reference
/// and applies it only while that generation is active.
pub struct IdleInhibition {
    requested: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl IdleInhibition {
    /// Wake the presentation owner on changes, including cancellation.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            requested: AtomicBool::new(false),
            wake: Box::new(wake),
        })
    }

    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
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

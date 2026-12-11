//! Frees retired frame data off the UI thread.
//!
//! A structural frame replaces the retained widget tree and the published
//! frame; freeing the previous ones is pure deallocation, about a quarter of
//! a launcher keystroke that narrows 300 results to 111. A bounded worker
//! takes it over. When its queue is full, or the worker cannot be started,
//! the value is dropped in place.

use std::sync::OnceLock;
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};

type Retired = Box<dyn Send>;

const QUEUE: usize = 32;

fn worker() -> Option<&'static SyncSender<Retired>> {
    static WORKER: OnceLock<Option<SyncSender<Retired>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (sender, receiver) = sync_channel::<Retired>(QUEUE);
            std::thread::Builder::new()
                .name("mesh-frame-drop".into())
                .spawn(move || {
                    for retired in receiver {
                        drop(retired);
                    }
                })
                .ok()
                .map(|_| sender)
        })
        .as_ref()
}

/// Drop `value` on the frame-drop worker, or here when it is saturated.
pub(crate) fn defer_drop<T: Send + 'static>(value: T) {
    let Some(sender) = worker() else {
        return;
    };
    if let Err(TrySendError::Full(retired) | TrySendError::Disconnected(retired)) =
        sender.try_send(Box::new(value))
    {
        drop(retired);
    }
}

//! Publication of surface accessibility trees on the AT-SPI bus.
//!
//! [`AtSpiAccessibility`] wraps `accesskit_unix`. That crate owns one thread
//! that holds the session-bus and accessibility-bus connections and does all
//! D-Bus work; the calls made here only take a lock or queue a message. A
//! missing session bus, a missing `org.a11y.Bus` or a bus that goes away ends
//! that thread's work and nothing more: no event ever arrives.
//!
//! Wayland gives a client no global position, so a window has no screen
//! origin: node bounds are relative to their surface, and AT-SPI's screen
//! coordinates equal its window coordinates.

use accesskit::{
    Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler,
    TreeUpdate,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Names one published window; the shell maps it to a surface.
pub type AccessibilityWindowId = u64;

/// What assistive technology asked a node to do, reduced to the actions the
/// element contract can carry out.
#[derive(Debug, Clone, PartialEq)]
pub enum AccessibilityAction {
    Click,
    Focus,
    Blur,
    Expand,
    Collapse,
    Increment,
    Decrement,
    SetText(String),
    SetNumber(f64),
    /// Place the caret at `focus` and the other end of the selection at
    /// `anchor`, in characters of the input's text.
    SetSelection {
        anchor: usize,
        focus: usize,
    },
    /// Type `0` over the input's selection, or at its caret.
    ReplaceSelection(String),
    ScrollIntoView,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AccessibilityEvent {
    /// Assistive technology is listening: windows may be opened.
    Activated,
    /// Nothing is listening any more: every window can be dropped.
    Deactivated,
    /// The window's adapter holds no tree and takes a complete one.
    TreeRequested(AccessibilityWindowId),
    /// The window's adapter dropped its tree.
    TreeDropped(AccessibilityWindowId),
    Action {
        window: AccessibilityWindowId,
        node: u64,
        action: AccessibilityAction,
    },
}

/// The platform side of accessibility publication.
pub trait AccessibilityPlatform: Send {
    /// Whether [`Self::take_events`] would return anything.
    fn has_events(&self) -> bool;
    fn take_events(&mut self) -> Vec<AccessibilityEvent>;
    /// Publish a window. It holds no tree until one is requested.
    fn open_window(&mut self, window: AccessibilityWindowId) -> Box<dyn AccessibilityWindow>;
}

/// One published window. Dropping it removes the window from the platform tree.
pub trait AccessibilityWindow: Send {
    /// Apply the update `build` returns if the platform holds or awaits a
    /// tree for this window. `build` is not called otherwise. Returns whether
    /// the update was applied.
    fn update(&mut self, build: &mut dyn FnMut() -> TreeUpdate) -> bool;
    /// Whether this window has keyboard focus.
    fn set_focused(&mut self, focused: bool);
}

struct EventQueue {
    events: Mutex<Vec<AccessibilityEvent>>,
    pending: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl EventQueue {
    fn push(&self, event: AccessibilityEvent) {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(event);
        self.pending.store(true, Ordering::Release);
        (self.wake)();
    }
}

struct Activation {
    queue: Arc<EventQueue>,
    event: AccessibilityEvent,
}

impl ActivationHandler for Activation {
    // The tree lives on the shell thread; it is sent once that thread has
    // seen the request.
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.queue.push(self.event.clone());
        None
    }
}

struct Deactivation {
    queue: Arc<EventQueue>,
    event: AccessibilityEvent,
}

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {
        self.queue.push(self.event.clone());
    }
}

struct Actions {
    queue: Arc<EventQueue>,
    window: Option<AccessibilityWindowId>,
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let Some(window) = self.window else {
            return;
        };
        let Some(action) = normalize_action(&request) else {
            tracing::debug!(action = ?request.action, "unsupported accessibility action");
            return;
        };
        self.queue.push(AccessibilityEvent::Action {
            window,
            node: request.target_node.0,
            action,
        });
    }
}

fn normalize_action(request: &ActionRequest) -> Option<AccessibilityAction> {
    Some(match request.action {
        Action::Click => AccessibilityAction::Click,
        Action::Focus => AccessibilityAction::Focus,
        Action::Blur => AccessibilityAction::Blur,
        Action::Expand => AccessibilityAction::Expand,
        Action::Collapse => AccessibilityAction::Collapse,
        Action::Increment => AccessibilityAction::Increment,
        Action::Decrement => AccessibilityAction::Decrement,
        Action::ScrollIntoView => AccessibilityAction::ScrollIntoView,
        Action::SetValue => match request.data.as_ref()? {
            ActionData::Value(text) => AccessibilityAction::SetText(text.to_string()),
            ActionData::NumericValue(number) if number.is_finite() => {
                AccessibilityAction::SetNumber(*number)
            }
            _ => return None,
        },
        Action::SetTextSelection => match request.data.as_ref()? {
            ActionData::SetTextSelection(selection) => AccessibilityAction::SetSelection {
                anchor: selection.anchor.character_index,
                focus: selection.focus.character_index,
            },
            _ => return None,
        },
        Action::ReplaceSelectedText => match request.data.as_ref()? {
            ActionData::Value(text) => AccessibilityAction::ReplaceSelection(text.to_string()),
            _ => return None,
        },
        _ => return None,
    })
}

/// AT-SPI publication through `accesskit_unix`.
pub struct AtSpiAccessibility {
    queue: Arc<EventQueue>,
    /// Never given a tree, so it publishes nothing; its handlers report when
    /// assistive technology starts and stops listening, so that no window
    /// exists while nothing listens.
    _listener: accesskit_unix::Adapter,
}

impl AtSpiAccessibility {
    /// Start listening for assistive technology on the session bus named by
    /// the process environment. `wake` is called from another thread whenever
    /// an event is queued. Never blocks and never fails: without a bus no
    /// event arrives.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let queue = Arc::new(EventQueue {
            events: Mutex::new(Vec::new()),
            pending: AtomicBool::new(false),
            wake: Box::new(wake),
        });
        let listener = accesskit_unix::Adapter::new(
            Activation {
                queue: Arc::clone(&queue),
                event: AccessibilityEvent::Activated,
            },
            Actions {
                queue: Arc::clone(&queue),
                window: None,
            },
            Deactivation {
                queue: Arc::clone(&queue),
                event: AccessibilityEvent::Deactivated,
            },
        );
        Self {
            queue,
            _listener: listener,
        }
    }
}

impl AccessibilityPlatform for AtSpiAccessibility {
    fn has_events(&self) -> bool {
        self.queue.pending.load(Ordering::Acquire)
    }

    fn take_events(&mut self) -> Vec<AccessibilityEvent> {
        if !self.queue.pending.swap(false, Ordering::AcqRel) {
            return Vec::new();
        }
        std::mem::take(
            &mut *self
                .queue
                .events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    fn open_window(&mut self, window: AccessibilityWindowId) -> Box<dyn AccessibilityWindow> {
        Box::new(AtSpiWindow {
            window,
            adapter: Some(accesskit_unix::Adapter::new(
                Activation {
                    queue: Arc::clone(&self.queue),
                    event: AccessibilityEvent::TreeRequested(window),
                },
                Actions {
                    queue: Arc::clone(&self.queue),
                    window: Some(window),
                },
                Deactivation {
                    queue: Arc::clone(&self.queue),
                    event: AccessibilityEvent::TreeDropped(window),
                },
            )),
        })
    }
}

struct AtSpiWindow {
    window: AccessibilityWindowId,
    /// `None` after the adapter rejected an update.
    adapter: Option<accesskit_unix::Adapter>,
}

impl AtSpiWindow {
    /// AccessKit panics on an update that does not fit the tree it holds, and
    /// that poisons the adapter. The window is withdrawn instead of taking the
    /// shell thread down with it.
    fn guarded(&mut self, call: impl FnOnce(&mut accesskit_unix::Adapter)) {
        let Some(adapter) = self.adapter.as_mut() else {
            return;
        };
        if catch_unwind(AssertUnwindSafe(|| call(adapter))).is_err() {
            tracing::error!(
                window = self.window,
                "accessibility adapter rejected an update; the window is withdrawn"
            );
            self.adapter = None;
        }
    }
}

impl AccessibilityWindow for AtSpiWindow {
    fn update(&mut self, build: &mut dyn FnMut() -> TreeUpdate) -> bool {
        let mut applied = false;
        self.guarded(|adapter| {
            adapter.update_if_active(|| {
                applied = true;
                build()
            });
        });
        applied && self.adapter.is_some()
    }

    fn set_focused(&mut self, focused: bool) {
        self.guarded(|adapter| adapter.update_window_focus_state(focused));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{NodeId, TreeId};

    fn request(action: Action, data: Option<ActionData>) -> ActionRequest {
        ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: NodeId(7),
            data,
        }
    }

    #[test]
    fn requests_are_reduced_to_contract_actions() {
        assert_eq!(
            normalize_action(&request(Action::Click, None)),
            Some(AccessibilityAction::Click)
        );
        assert_eq!(
            normalize_action(&request(
                Action::SetValue,
                Some(ActionData::NumericValue(0.5))
            )),
            Some(AccessibilityAction::SetNumber(0.5))
        );
        assert_eq!(
            normalize_action(&request(
                Action::SetValue,
                Some(ActionData::Value("abc".into()))
            )),
            Some(AccessibilityAction::SetText("abc".into()))
        );
        assert_eq!(
            normalize_action(&request(
                Action::SetValue,
                Some(ActionData::NumericValue(f64::NAN))
            )),
            None
        );
        assert_eq!(normalize_action(&request(Action::SetValue, None)), None);
        assert_eq!(normalize_action(&request(Action::ShowContextMenu, None)), None);
    }

    #[test]
    fn queued_events_wake_the_shell_and_drain_once() {
        let woken = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&woken);
        let queue = Arc::new(EventQueue {
            events: Mutex::new(Vec::new()),
            pending: AtomicBool::new(false),
            wake: Box::new(move || flag.store(true, Ordering::Release)),
        });
        let mut actions = Actions {
            queue: Arc::clone(&queue),
            window: Some(3),
        };
        actions.do_action(request(Action::Focus, None));
        actions.do_action(request(Action::ShowContextMenu, None));

        assert!(woken.load(Ordering::Acquire));
        assert!(queue.pending.load(Ordering::Acquire));
        assert_eq!(
            *queue.events.lock().unwrap(),
            vec![AccessibilityEvent::Action {
                window: 3,
                node: 7,
                action: AccessibilityAction::Focus,
            }]
        );
    }
}

//! Service state and events of other interfaces, delivered to a provider that
//! observes them (`on_service_event`, docs/spec/01-module-system.md §5).

use mesh_core_scripting::ServiceObservation;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// Events kept for a provider that is not reading them. The oldest go first:
/// an observer reacts to what happens now.
const MAX_QUEUED_EVENTS: usize = 64;

/// A queue from the shell to one observing provider. State is latest-wins per
/// interface, so a slow observer never holds back or replays snapshots.
#[derive(Debug, Clone, Default)]
pub struct ServiceInbox(Arc<InboxShared>);

#[derive(Debug, Default)]
struct InboxShared {
    queue: Mutex<VecDeque<ServiceObservation>>,
    ready: Notify,
}

impl ServiceInbox {
    pub fn push(&self, mut observation: ServiceObservation) {
        let mut queue = self
            .0
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match &mut observation {
            ServiceObservation::State {
                interface,
                baseline,
                ..
            } => queue.retain(|queued| match queued {
                ServiceObservation::State {
                    interface: known,
                    baseline: skipped,
                    ..
                } if known == interface => {
                    // The observer never saw the baseline this one replaces.
                    *baseline |= *skipped;
                    false
                }
                _ => true,
            }),
            ServiceObservation::Event { .. } => {
                let is_event = |queued: &ServiceObservation| {
                    matches!(queued, ServiceObservation::Event { .. })
                };
                if queue.iter().filter(|queued| is_event(queued)).count() >= MAX_QUEUED_EVENTS
                    && let Some(oldest) = queue.iter().position(is_event)
                {
                    queue.remove(oldest);
                }
            }
        }
        queue.push_back(observation);
        drop(queue);
        self.0.ready.notify_one();
    }

    pub fn try_next(&self) -> Option<ServiceObservation> {
        self.0
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
    }

    /// The next observation, in arrival order. Cancel safe: nothing is taken
    /// from the queue until the future completes.
    pub(crate) async fn next(&self) -> ServiceObservation {
        loop {
            if let Some(observation) = self.try_next() {
                return observation;
            }
            self.0.ready.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(interface: &str, value: i64, baseline: bool) -> ServiceObservation {
        ServiceObservation::State {
            interface: interface.into(),
            state: Arc::new(json!(value)),
            baseline,
        }
    }

    fn event(value: usize) -> ServiceObservation {
        ServiceObservation::Event {
            interface: "mesh.notifications".into(),
            name: "PopupShown".into(),
            payload: json!(value),
        }
    }

    #[test]
    fn state_is_latest_wins_and_keeps_an_unseen_baseline() {
        let inbox = ServiceInbox::default();
        inbox.push(state("mesh.audio", 1, true));
        inbox.push(event(0));
        inbox.push(state("mesh.power", 5, false));
        inbox.push(state("mesh.audio", 2, false));
        assert_eq!(inbox.try_next(), Some(event(0)));
        assert_eq!(inbox.try_next(), Some(state("mesh.power", 5, false)));
        assert_eq!(inbox.try_next(), Some(state("mesh.audio", 2, true)));
        assert_eq!(inbox.try_next(), None);
    }

    #[test]
    fn a_full_queue_drops_the_oldest_events_only() {
        let inbox = ServiceInbox::default();
        inbox.push(state("mesh.audio", 1, false));
        for value in 0..MAX_QUEUED_EVENTS + 3 {
            inbox.push(event(value));
        }
        assert_eq!(inbox.try_next(), Some(state("mesh.audio", 1, false)));
        assert_eq!(inbox.try_next(), Some(event(3)));
    }
}

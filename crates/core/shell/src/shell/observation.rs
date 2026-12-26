//! Forwards service state and events to backend providers that observe them
//! (docs/spec/01-module-system.md, "Observing other services").

use super::*;
use mesh_core_backend::{ServiceInbox, ServiceObservation};
use mesh_core_capability::CapabilitySet;
use mesh_core_scripting::host_api::InterfaceProxy;
use mesh_core_service::InterfaceContract;

/// What a provider may see of one interface it uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::shell) struct ObservedInterface {
    pub(in crate::shell) interface: String,
    reads_state: bool,
    events: Vec<String>,
}

impl ObservedInterface {
    /// `None` when the capabilities allow neither the state nor any event.
    pub(in crate::shell) fn for_contract(
        contract: &InterfaceContract,
        capabilities: &CapabilitySet,
    ) -> Option<Self> {
        let reads_state = InterfaceProxy::can_read_contract(capabilities, contract);
        let events = contract
            .events
            .iter()
            .filter(|event| {
                InterfaceProxy::can_subscribe_contract_event(capabilities, contract, &event.name)
            })
            .map(|event| event.name.clone())
            .collect::<Vec<_>>();
        (reads_state || !events.is_empty()).then(|| Self {
            interface: canonical_interface_name_cow(&contract.interface).into_owned(),
            reads_state,
            events,
        })
    }
}

/// The publisher behind a state: its module, its restart count and how often
/// its demand resumed. A state from a new source is a baseline.
type StateSource = (String, u64, u64);

/// The shell's end of one provider's observations.
#[derive(Debug, Clone)]
pub(in crate::shell) struct ServiceObserver {
    inbox: ServiceInbox,
    interfaces: Arc<[ObservedInterface]>,
    sources: Arc<Mutex<HashMap<String, StateSource>>>,
}

impl ServiceObserver {
    pub(in crate::shell) fn new(interfaces: Vec<ObservedInterface>) -> Self {
        Self {
            inbox: ServiceInbox::default(),
            interfaces: interfaces.into(),
            sources: Arc::default(),
        }
    }

    pub(in crate::shell) fn inbox(&self) -> ServiceInbox {
        self.inbox.clone()
    }

    fn observes_state(&self, interface: &str) -> bool {
        self.interfaces
            .iter()
            .any(|observed| observed.reads_state && observed.interface == interface)
    }

    fn observes_event(&self, interface: &str, name: &str) -> bool {
        self.interfaces.iter().any(|observed| {
            observed.interface == interface && observed.events.iter().any(|event| event == name)
        })
    }

    fn push_state(&self, interface: &str, state: Arc<serde_json::Value>, source: StateSource) {
        let previous = self
            .sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(interface.to_owned(), source.clone());
        self.inbox.push(ServiceObservation::State {
            interface: interface.into(),
            state,
            baseline: previous != Some(source),
        });
    }
}

impl Shell {
    fn observed_state_source(&self, interface: &str) -> Option<StateSource> {
        let latest = self.latest_service_state.get(interface)?;
        let service = service::service_name_from_interface_cow(interface);
        Some((
            latest.provider_id.clone(),
            latest.identity.provider_epoch,
            self.service_delivery_index
                .demand
                .resumptions(service.as_ref()),
        ))
    }

    /// Give a starting provider the states published before it existed.
    pub(in crate::shell) fn seed_service_observer(&self, observer: &ServiceObserver) {
        for observed in observer
            .interfaces
            .iter()
            .filter(|observed| observed.reads_state)
        {
            let interface = observed.interface.as_str();
            if let Some(latest) = self.latest_service_state.get(interface)
                && let Some(source) = self.observed_state_source(interface)
            {
                observer.push_state(interface, Arc::clone(&latest.state), source);
            }
        }
    }

    /// Queue `event` for the providers observing its interface. Events reach
    /// only providers in service: a candidate would react to them twice.
    pub(in crate::shell) fn forward_to_service_observers(
        &self,
        event: &ServiceEvent,
        stored: Option<&Arc<serde_json::Value>>,
    ) {
        let active = self
            .backend_runtimes
            .values()
            .filter_map(|slot| slot.observer.as_ref());
        match event {
            ServiceEvent::Updated {
                service, payload, ..
            } => {
                let interface = canonical_interface_name_cow(service);
                let Some(source) = self.observed_state_source(&interface) else {
                    return;
                };
                let pending = self
                    .pending_backend_runtimes
                    .values()
                    .filter_map(|pending| pending.slot.observer.as_ref());
                let mut shared = stored.cloned();
                for observer in active
                    .chain(pending)
                    .filter(|observer| observer.observes_state(&interface))
                {
                    let state = shared.get_or_insert_with(|| Arc::new(payload.clone()));
                    observer.push_state(&interface, Arc::clone(state), source.clone());
                }
            }
            ServiceEvent::InterfaceEvent {
                service,
                name,
                payload,
                ..
            } => {
                let interface = canonical_interface_name_cow(service);
                for observer in active.filter(|observer| observer.observes_event(&interface, name))
                {
                    observer.inbox.push(ServiceObservation::Event {
                        interface: interface.as_ref().into(),
                        name: name.clone(),
                        payload: payload.clone(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_observer_gets_what_it_may_read_and_learns_of_a_new_publisher() {
        let observer = ServiceObserver::new(vec![ObservedInterface {
            interface: "mesh.power".into(),
            reads_state: true,
            events: vec!["Changed".into()],
        }]);
        assert!(observer.observes_state("mesh.power") && !observer.observes_state("mesh.audio"));
        assert!(observer.observes_event("mesh.power", "Changed"));
        assert!(!observer.observes_event("mesh.power", "Other"));

        let mut baseline = |source: StateSource| {
            observer.push_state("mesh.power", Arc::new(serde_json::json!({})), source);
            match observer.inbox().try_next() {
                Some(ServiceObservation::State { baseline, .. }) => baseline,
                other => panic!("unexpected {other:?}"),
            }
        };
        let source = |epoch, resumptions| ("@test/power".to_owned(), epoch, resumptions);
        assert!(baseline(source(1, 0)));
        assert!(!baseline(source(1, 0)));
        assert!(baseline(source(2, 0)), "the provider restarted");
        assert!(baseline(source(2, 1)), "polling resumed after a pause");
    }
}

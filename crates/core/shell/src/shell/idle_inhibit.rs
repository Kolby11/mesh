use super::{Shell, WakeHandle};
use mesh_core_scripting::backend::IdleInhibition;
use std::sync::{Arc, Weak};

struct Provider {
    interface: String,
    generation: u64,
    request: Weak<IdleInhibition>,
}

#[derive(Default)]
pub(super) struct IdleInhibitors(Vec<Provider>);

impl IdleInhibitors {
    pub(super) fn register(
        &mut self,
        interface: &str,
        generation: u64,
        wake: WakeHandle,
    ) -> Arc<IdleInhibition> {
        let request = IdleInhibition::new(move || wake.wake());
        self.0.push(Provider {
            interface: interface.to_string(),
            generation,
            request: Arc::downgrade(&request),
        });
        request
    }

    fn requested(&mut self, current: impl Fn(&str, u64) -> bool) -> bool {
        let mut requested = false;
        self.0.retain(|provider| {
            let Some(request) = provider.request.upgrade() else {
                return false;
            };
            requested |= request.requested() && current(&provider.interface, provider.generation);
            true
        });
        requested
    }
}

impl Shell {
    pub(super) fn sync_idle_inhibition(&mut self) {
        // A staged provider can already be running, and a retired one can
        // still be in its stop hook. Neither owns the active desktop.
        let enabled = self.idle_inhibitors.requested(|interface, generation| {
            self.backend_runtimes
                .get(interface)
                .is_some_and(|slot| slot.generation == generation && !slot.task.is_finished())
        });
        self.presentation_engine.set_idle_inhibited(enabled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_capability::CapabilitySet;
    use mesh_core_scripting::BackendScriptContext;

    fn provider(request: Arc<IdleInhibition>) -> BackendScriptContext {
        let mut context = BackendScriptContext::new_with_settings_and_capabilities(
            "@test/inhibit",
            serde_json::json!({}),
            CapabilitySet::from_ids(["wayland.inhibit_idle".to_string()]),
        );
        context.set_idle_inhibition(request);
        context
            .load_script("function start(self) assert(mesh.wayland_inhibit_idle(true)) end")
            .unwrap();
        context.call_init().unwrap();
        context
    }

    #[test]
    fn idle_inhibition_follows_active_generations_and_releases_on_drop() {
        let mut inhibitors = IdleInhibitors::default();
        let wake = WakeHandle::testing();
        let first = provider(inhibitors.register("test.one", 1, wake.clone()));
        assert!(inhibitors.requested(|_, generation| generation == 1));
        assert!(!inhibitors.requested(|_, generation| generation == 2));
        let staged = provider(inhibitors.register("test.one", 2, wake.clone()));
        drop(first);
        assert!(!inhibitors.requested(|_, generation| generation == 1));
        assert!(inhibitors.requested(|_, generation| generation == 2));
        let second = provider(inhibitors.register("test.two", 3, wake));
        drop(staged);
        assert!(!inhibitors.requested(|interface, _| interface == "test.one"));
        assert!(inhibitors.requested(|interface, _| interface == "test.two"));
        drop(second);
        assert!(!inhibitors.requested(|_, _| true));
        assert!(inhibitors.0.is_empty());
    }
}

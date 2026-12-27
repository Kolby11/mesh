use super::{Shell, WakeHandle};
use mesh_core_scripting::backend::IdleInhibition;
use std::sync::{Arc, Weak};

mod session;
use session::SessionMarker;

struct Provider {
    interface: String,
    generation: u64,
    request: Weak<IdleInhibition>,
    marker: Option<SessionMarker>,
}

#[derive(Default)]
pub(super) struct IdleInhibitors(Vec<Provider>);

impl IdleInhibitors {
    pub(super) fn register(
        &mut self,
        interface: &str,
        provider_id: &str,
        generation: u64,
        wake: WakeHandle,
    ) -> Arc<IdleInhibition> {
        self.register_with_marker(
            interface,
            generation,
            wake,
            SessionMarker::current(interface, provider_id),
        )
    }

    fn register_with_marker(
        &mut self,
        interface: &str,
        generation: u64,
        wake: WakeHandle,
        marker: Option<SessionMarker>,
    ) -> Arc<IdleInhibition> {
        let previous = marker.as_ref().is_some_and(SessionMarker::enabled);
        let request = IdleInhibition::with_previous(previous, move || wake.wake());
        self.0.push(Provider {
            interface: interface.to_string(),
            generation,
            request: Arc::downgrade(&request),
            marker,
        });
        request
    }

    fn requested(&mut self, current: impl Fn(&str, u64) -> bool) -> bool {
        let mut requested = false;
        self.0.retain_mut(|provider| {
            let Some(request) = provider.request.upgrade() else {
                return false;
            };
            if current(&provider.interface, provider.generation) {
                requested |= request.requested();
                if let (Some(marker), Some(enabled)) =
                    (provider.marker.as_mut(), request.session_request())
                {
                    marker.remember(enabled);
                }
            }
            true
        });
        requested
    }
}

impl Shell {
    pub(super) fn clear_denied_idle_request(&self, interface: &str, provider: &str) {
        const IDLE: &str = "wayland.inhibit_idle";
        // Only a committed change can cancel a session choice. A candidate
        // that fails validation leaves the current provider in control.
        if self.modules.get(provider).is_some_and(|module| {
            let capabilities = &module.manifest.capabilities;
            capabilities
                .optional
                .iter()
                .chain(&capabilities.required)
                .any(|id| id == IDLE)
        }) && !self
            .effective_capabilities
            .get(provider)
            .is_some_and(|grants| grants.granted_ids().any(|id| id == IDLE))
            && let Some(mut marker) = SessionMarker::current(interface, provider)
        {
            marker.remember(false);
        }
    }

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
    fn staged_and_retired_providers_do_not_edit_the_session_choice() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        let temp = tempfile::tempdir().unwrap();
        let runtime = temp.path();
        std::fs::set_permissions(runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = runtime.join("wayland-0");
        let _listener = UnixListener::bind(&socket).unwrap();
        let marker = || {
            SessionMarker::for_socket(runtime, &socket, runtime, "idle", "@test/inhibit").unwrap()
        };
        let mut inhibitors = IdleInhibitors::default();
        let mut launch = |generation| {
            let request = inhibitors.register_with_marker(
                "idle",
                generation,
                WakeHandle::testing(),
                Some(marker()),
            );
            let mut context = BackendScriptContext::new_with_settings_and_capabilities(
                "@test/inhibit",
                serde_json::json!({}),
                CapabilitySet::from_ids(["wayland.inhibit_idle".to_string()]),
            );
            context.set_idle_inhibition(request);
            context
                .load_script(
                    r#"state = {}
                function start(self)
                    state.enabled = mesh.wayland_resume_idle_inhibition()
                end
                function on_command_toggle(self)
                    state.enabled = not state.enabled
                    assert(mesh.wayland_inhibit_idle(state.enabled))
                end"#,
                )
                .unwrap();
            let state = context.call_init().unwrap().unwrap();
            (context, state)
        };
        let (mut current, state) = launch(1);
        let (mut staged, _) = launch(2);
        assert_eq!(state["enabled"], false);
        let toggle = |ctx: &mut BackendScriptContext| {
            ctx.run_command_with_result("toggle", &serde_json::json!({}))
                .unwrap();
        };
        toggle(&mut staged);
        assert!(!inhibitors.requested(|_, generation| generation == 1));
        assert!(!marker().enabled());
        assert!(inhibitors.requested(|_, generation| generation == 2));
        assert!(marker().enabled());
        toggle(&mut current);
        toggle(&mut current);
        drop(current);
        assert!(inhibitors.requested(|_, generation| generation == 2));
        assert!(marker().enabled());
        toggle(&mut staged);
        assert!(!inhibitors.requested(|_, generation| generation == 2));
        assert!(!marker().enabled());
    }

    #[test]
    fn idle_inhibition_follows_active_generations_and_releases_on_drop() {
        let mut inhibitors = IdleInhibitors::default();
        let wake = WakeHandle::testing();
        let first = provider(inhibitors.register_with_marker("test.one", 1, wake.clone(), None));
        assert!(inhibitors.requested(|_, generation| generation == 1));
        assert!(!inhibitors.requested(|_, generation| generation == 2));
        let staged = provider(inhibitors.register_with_marker("test.one", 2, wake.clone(), None));
        drop(first);
        assert!(!inhibitors.requested(|_, generation| generation == 1));
        assert!(inhibitors.requested(|_, generation| generation == 2));
        let second = provider(inhibitors.register_with_marker("test.two", 3, wake, None));
        drop(staged);
        assert!(!inhibitors.requested(|interface, _| interface == "test.one"));
        assert!(inhibitors.requested(|interface, _| interface == "test.two"));
        drop(second);
        assert!(!inhibitors.requested(|_, _| true));
        assert!(inhibitors.0.is_empty());
    }
}

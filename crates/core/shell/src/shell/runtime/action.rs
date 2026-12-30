use super::super::types::{IpcActionResponse, ModuleActionOutcome};
use super::super::*;
use super::{UserActivation, UserActivationSource};

impl Shell {
    /// Run a declared module action for an IPC client
    /// (docs/spec/11-automation-ipc.md §4.4).
    pub(in crate::shell) fn apply_ipc_action(
        &mut self,
        surface: &str,
        action: &str,
    ) -> Result<(IpcActionResponse, VecDeque<SourcedRequest>), ShellRunError> {
        let refused = |reason: String| Ok((IpcActionResponse::Refused { reason }, VecDeque::new()));
        if self.session_lock.phase().is_held() {
            return refused("the session is locked".into());
        }
        let index = match self.resolve_action_target(surface, action) {
            Ok(index) => index,
            Err(reason) => return refused(reason),
        };
        let surface_id = self.components[index].surface_id.clone();
        if self.components[index].component.is_auth_prompt() {
            return refused("the authentication dialog accepts no automation".into());
        }
        if self.component_is_quarantined(index) {
            return refused(format!("{surface_id} is stopped after repeated failures"));
        }

        // Even a handler that declines focus can enqueue effects from this
        // runtime. Those effects must not inherit an earlier physical press.
        self.clear_surface_activation(&surface_id);
        self.schedule_heap_reclaim_after_input();
        let runtime = &mut self.components[index];
        let (requests, focus) = match runtime.component.invoke_module_action(action) {
            Some(Ok(ModuleActionOutcome::Ran { requests, focus })) => (requests, focus),
            Some(Err(error)) => {
                self.contain_component_failure(index, "callback", &error);
                return refused(format!("action '{action}' failed: {error}"));
            }
            Some(Ok(ModuleActionOutcome::Failed)) | None => {
                return refused(format!(
                    "the handler of action '{action}' failed; see the shell log"
                ));
            }
        };
        // The keyboard goes to the action's own surface when it asked for it,
        // otherwise to a surface the handler opened. Only a request made here
        // counts: an OSD that a service raises a moment later must not take it.
        let opens_surface = requests.iter().any(|request| {
            matches!(
                request,
                CoreRequest::ShowSurface { .. } | CoreRequest::ToggleSurface { .. }
            )
        });
        if focus || opens_surface {
            self.user_activation = Some(UserActivation {
                source: UserActivationSource::Ipc,
                at: std::time::Instant::now(),
            });
        }
        let mut pending: VecDeque<SourcedRequest> = self.components[index]
            .effect_origin()
            .attribute(requests)
            .collect();
        if focus {
            let shown = self
                .core
                .surfaces
                .get(&surface_id)
                .is_some_and(|state| state.visible && state.closing_until.is_none());
            if shown {
                self.user_activation = None;
                self.give_user_opened_surface_the_keyboard(&surface_id, None);
            } else {
                pending.extend(self.apply_request(CoreRequest::ShowSurface {
                    surface_id: surface_id.clone(),
                })?);
            }
        }
        Ok((
            IpcActionResponse::Invoked {
                surface: surface_id,
                action: action.to_string(),
            },
            pending,
        ))
    }

    /// The one active surface `name` identifies that declares `action`. An
    /// alias may name several surfaces, but an action never runs twice for
    /// one command, so more than one match is refused.
    fn resolve_action_target(&self, name: &str, action: &str) -> Result<usize, String> {
        let targets = self.resolve_surface_targets(name.to_string());
        let candidates: Vec<usize> = (0..self.components.len())
            .filter(|index| {
                let surface_id = &self.components[*index].surface_id;
                targets.iter().any(|target| target == surface_id)
            })
            .collect();
        if candidates.is_empty() {
            return Err(format!("no active surface is named '{name}'"));
        }
        self.action_among(&candidates, name, action)
    }

    pub(in crate::shell) fn action_among(
        &self,
        candidates: &[usize],
        name: &str,
        action: &str,
    ) -> Result<usize, String> {
        let mut declared = Vec::new();
        let mut matching = Vec::new();
        for &index in candidates {
            let actions = self.components[index].component.module_actions();
            if actions.iter().any(|declared| declared == action) {
                matching.push(index);
            }
            declared.extend(actions);
        }
        match matching.as_slice() {
            [index] => Ok(*index),
            [] if declared.is_empty() => Err(format!("'{name}' declares no actions")),
            [] => {
                declared.sort();
                declared.dedup();
                Err(format!(
                    "'{name}' declares no action '{action}'; it declares {}",
                    declared.join(", ")
                ))
            }
            several => Err(format!(
                "action '{action}' is ambiguous for '{name}'; name one of {}",
                several
                    .iter()
                    .map(|index| self.components[*index].surface_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

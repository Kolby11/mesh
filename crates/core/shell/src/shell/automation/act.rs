//! The act methods (docs/spec/11-automation-ipc.md §4).

use super::protocol::{self, RpcError};
use super::{Reply, applied, tree};
use crate::shell::Shell;
use crate::shell::runtime::{UserActivation, UserActivationSource};
use crate::shell::types::{CoreRequest, IpcActionResponse, SourcedRequest};
use mesh_core_frontend_shell_adapter::AUTOMATION_INTERFACE;
use serde_json::{Value, json};
use std::collections::VecDeque;

impl Shell {
    pub(super) fn run_automation_act(
        &mut self,
        client: &str,
        method: &str,
        params: &Value,
        requests: &mut VecDeque<SourcedRequest>,
    ) -> Result<Reply, RpcError> {
        self.refuse_while_user_is_deciding()?;
        self.automation.client_drives = true;
        match method.split_once('.') {
            Some(("element", action)) => self.act_on_element(action, params, requests),
            Some(("surface", action)) => self.act_on_surface(action, params, requests),
            Some(("settings", action)) => {
                self.automation_settings_write(client, action == "set", params)
            }
            _ => self.run_automation_action(params, requests),
        }
    }

    /// A client must not take the keyboard, raise a surface or change a theme
    /// while the user answers a protected prompt or types a password.
    fn refuse_while_user_is_deciding(&self) -> Result<(), RpcError> {
        let protected_open = (0..self.components.len())
            .any(|index| self.accessibility_publishes(index) && self.is_protected_surface(index));
        if protected_open {
            return Err(RpcError::refused(
                "prompt_open",
                "a prompt only the user may answer is open; nothing can be done until it closes",
            ));
        }
        let typing_secret = self
            .keyboard_focus_surface
            .as_deref()
            .and_then(|focus| {
                self.components.iter().find(|runtime| {
                    runtime
                        .targets()
                        .any(|target| target.surface_id.as_str() == focus)
                })
            })
            .and_then(|runtime| runtime.component.text_input_state())
            .is_some_and(|input| input.masked);
        if typing_secret {
            return Err(RpcError::refused(
                "prompt_open",
                "the user is typing in a password field; nothing can be done until they finish",
            ));
        }
        Ok(())
    }

    fn act_on_element(
        &mut self,
        action: &str,
        params: &Value,
        requests: &mut VecDeque<SourcedRequest>,
    ) -> Result<Reply, RpcError> {
        let known: &[&str] = match action {
            "set_value" => &["node_ref", "value"],
            "scroll_to" => &["node_ref", "top", "left"],
            _ => &["node_ref"],
        };
        protocol::only(params, known)?;
        let node_ref = protocol::text(params, "node_ref")?;
        let (surface, key) = tree::split_node_ref(node_ref)
            .ok_or_else(|| RpcError::params("\"node_ref\" is not one this shell handed out"))?;
        let stale = || {
            RpcError::refused(
                "stale_node",
                format!("\"{node_ref}\" is not on screen any more; take a new snapshot"),
            )
        };
        let index = self
            .components
            .iter()
            .position(|runtime| runtime.surface_id == surface)
            .ok_or_else(stale)?;
        if self.is_protected_surface(index) {
            return Err(RpcError::refused(
                "protected_surface",
                format!("\"{surface}\" is reserved for the user"),
            ));
        }
        if !self.automation_sees(index) {
            return Err(stale());
        }
        self.remember_masked_fields();
        let tree = self.surface_tree(index).ok_or_else(stale)?;
        let node = tree.node(key).ok_or_else(stale)?;

        let (name, args) = match action {
            "click" if !node.offers_click() => {
                return Err(RpcError::refused(
                    "refused",
                    "this node does nothing when clicked, or is disabled",
                ));
            }
            "click" => ("click", json!([])),
            "focus" if !node.info.focusable || node.info.state.disabled => {
                return Err(RpcError::refused("refused", "this node cannot take focus"));
            }
            "focus" => ("focus", json!([])),
            "blur" => ("blur", json!([])),
            "scroll_into_view" => ("scroll_into_view", json!([])),
            "scroll_to" => {
                let offset = |name: &str| match params.get(name) {
                    None | Some(Value::Null) => Ok(Value::Null),
                    Some(Value::Number(number)) => Ok(Value::Number(number.clone())),
                    Some(_) => Err(RpcError::params(format!("\"{name}\" must be a number"))),
                };
                let (top, left) = (offset("top")?, offset("left")?);
                if top.is_null() && left.is_null() {
                    return Err(RpcError::params("give \"top\", \"left\" or both"));
                }
                ("scroll_to", json!([top, left]))
            }
            _ => {
                if node.masked {
                    return Err(RpcError::refused(
                        "masked_input",
                        "a password field cannot be read or filled by automation",
                    ));
                }
                if !node.editable || node.info.state.disabled {
                    return Err(RpcError::refused(
                        "refused",
                        "this node has no value to set, or is disabled",
                    ));
                }
                let value = params
                    .get("value")
                    .filter(|value| value.is_string() || value.is_number())
                    .ok_or_else(|| RpcError::params("\"value\" must be a string or a number"))?;
                ("commit_value", json!([value]))
            }
        };

        let runtime = &mut self.components[index];
        let origin = runtime.effect_origin();
        match runtime.component.apply_element_action(key, name, args) {
            Some(Ok(produced)) => {
                requests.extend(origin.attribute(produced));
                Ok(Reply::AfterRender(applied()))
            }
            Some(Err(error)) => {
                self.contain_component_failure(index, "callback", &error);
                Err(RpcError::refused(
                    "refused",
                    format!("the element's handler failed: {error}"),
                ))
            }
            None => Err(stale()),
        }
    }

    fn act_on_surface(
        &mut self,
        action: &str,
        params: &Value,
        requests: &mut VecDeque<SourcedRequest>,
    ) -> Result<Reply, RpcError> {
        protocol::only(params, &["surface"])?;
        let name = protocol::text(params, "surface")?;
        self.automation_surface_indices(name)?;
        let surface_id = name.to_string();
        let request = match action {
            "show" => CoreRequest::ShowSurface { surface_id },
            "hide" => CoreRequest::HideSurface { surface_id },
            _ => CoreRequest::ToggleSurface { surface_id },
        };
        if action != "hide" {
            self.user_activation = Some(UserActivation {
                source: UserActivationSource::Ipc,
                at: std::time::Instant::now(),
            });
        }
        requests.push_back(request.into());
        Ok(Reply::AfterRender(applied()))
    }

    fn run_automation_action(
        &mut self,
        params: &Value,
        requests: &mut VecDeque<SourcedRequest>,
    ) -> Result<Reply, RpcError> {
        protocol::only(params, &["surface", "action"])?;
        let surface = protocol::text(params, "surface")?;
        let action = protocol::text(params, "action")?;
        self.automation_surface_indices(surface)?;
        let (outcome, produced) = self
            .apply_ipc_action(surface, action)
            .map_err(|error| RpcError::refused("refused", error.to_string()))?;
        requests.extend(produced);
        match outcome {
            IpcActionResponse::Invoked { surface, action } => Ok(Reply::AfterRender(
                json!({ "ok": true, "surface": surface, "action": action }),
            )),
            IpcActionResponse::Refused { reason } => Err(RpcError::refused("refused", reason)),
        }
    }

    /// Make "what did this client do" answerable from the log and the debug
    /// inspector. Values are left out: they may be private text.
    pub(super) fn record_automation_act(
        &mut self,
        client: &str,
        method: &str,
        params: &Value,
        error: Option<&RpcError>,
    ) {
        let target: String = ["node_ref", "surface", "namespace"]
            .iter()
            .filter_map(|name| params.get(name).and_then(Value::as_str))
            .chain(
                ["action", "key"]
                    .iter()
                    .filter_map(|name| params.get(name).and_then(Value::as_str)),
            )
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|character| !character.is_control())
            .take(256)
            .collect();
        match error {
            None => tracing::info!(client, method, target, "automation action"),
            Some(error) => {
                tracing::info!(
                    client,
                    method,
                    target,
                    kind = error.kind,
                    "automation action refused"
                );
            }
        }
        self.record_method_call(mesh_core_debug::MethodCallEntry {
            call_id: mesh_core_backend::CallId::next().raw(),
            interface: AUTOMATION_INTERFACE.to_string(),
            provider_id: Some("@mesh/shell".to_string()),
            source_module_id: automation_source(client),
            command: method.to_string(),
            status: match error {
                None => "accepted".to_string(),
                Some(error) => error.kind.to_string(),
            },
            queued: false,
            error: error.map(|error| error.message.clone()),
        });
    }
}

/// How an automation client is named where a module id is expected.
pub(super) fn automation_source(client: &str) -> String {
    format!("automation:{client}")
}

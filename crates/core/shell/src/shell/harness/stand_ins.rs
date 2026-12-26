use std::collections::HashMap;

/// One service call a component made while its services were stood in.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RecordedServiceCall {
    pub interface: String,
    pub method: String,
    pub payload: serde_json::Value,
    pub source_module_id: String,
    /// `completed`, `queued` for a shell-provided call still in flight, or
    /// the rejection status the provider path returned
    /// (`capability_denied`, `unsupported_service_command`,
    /// `invalid_service_command_payload`, `invalid_arguments`).
    pub status: String,
}

/// A `show_surface` or `hide_surface` request the shell applied while a
/// component was under test.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RecordedSurfaceRequest {
    /// `show` or `hide`.
    pub action: &'static str,
    /// The surface id exactly as the request named it.
    pub surface: String,
}

/// Answers service calls for every interface the shell does not provide
/// itself, so a component can be exercised without its backend providers.
#[derive(Debug, Default)]
pub struct ServiceStandIns {
    calls: Vec<RecordedServiceCall>,
    replies: HashMap<(String, String), serde_json::Value>,
    surface_requests: Vec<RecordedSurfaceRequest>,
}

impl ServiceStandIns {
    /// Every call answered so far, in order.
    pub fn calls(&self) -> &[RecordedServiceCall] {
        &self.calls
    }

    /// Every show, hide or toggle request applied so far, in order.
    pub fn surface_requests(&self) -> &[RecordedSurfaceRequest] {
        &self.surface_requests
    }

    pub(in crate::shell) fn record_surface_request(&mut self, action: &'static str, surface: &str) {
        self.surface_requests.push(RecordedSurfaceRequest {
            action,
            surface: surface.to_string(),
        });
    }

    /// Answer later calls of `interface.method` with `result` instead of
    /// `{ ok = true }`.
    pub fn set_reply(&mut self, interface: &str, method: &str, result: serde_json::Value) {
        self.replies.insert(
            (
                mesh_core_service::canonical_interface_name(interface),
                method.to_string(),
            ),
            result,
        );
    }

    /// Record a call and return its terminal status and result. `rejected`
    /// is the error result of the shell's own authorization and contract
    /// checks, which a stand-in never overrides.
    pub(in crate::shell) fn answer(
        &mut self,
        interface: &str,
        method: &str,
        payload: serde_json::Value,
        source_module_id: String,
        rejected: Option<serde_json::Value>,
    ) -> (String, serde_json::Value) {
        let (status, result) = match rejected {
            Some(rejected) => (
                rejected
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("failed")
                    .to_string(),
                rejected,
            ),
            None => (
                "completed".to_string(),
                self.replies
                    .get(&(interface.to_string(), method.to_string()))
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({ "ok": true })),
            ),
        };
        self.calls.push(RecordedServiceCall {
            interface: interface.to_string(),
            method: method.to_string(),
            payload,
            source_module_id,
            status: status.clone(),
        });
        (status, result)
    }

    /// Record a call the shell's own provider of `interface` answered.
    pub(in crate::shell) fn record_core_call(
        &mut self,
        interface: &str,
        method: &str,
        payload: serde_json::Value,
        source_module_id: String,
        status: &str,
    ) {
        self.calls.push(RecordedServiceCall {
            interface: interface.to_string(),
            method: method.to_string(),
            payload,
            source_module_id,
            status: status.to_string(),
        });
    }
}

impl crate::shell::Shell {
    /// Whether a call to `interface` goes to the installed stand-ins: only in
    /// a harness, and never for an interface the shell provides itself. The
    /// exceptions are the authentication agent, which no request can reach here,
    /// and automation, whose state comes from other programs: only a stand-in
    /// can give their dialogs something to draw.
    pub(in crate::shell) fn stands_in_for(&self, interface: &str) -> bool {
        use mesh_core_frontend_shell_adapter::{AUTH_AGENT_INTERFACE, AUTOMATION_INTERFACE};
        self.service_stand_ins.is_some()
            && (matches!(interface, AUTH_AGENT_INTERFACE | AUTOMATION_INTERFACE)
                || self
                    .builtin_interface_catalog
                    .resolve(interface, None)
                    .contract
                    .is_none())
    }
}

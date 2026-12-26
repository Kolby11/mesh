//! Wiring between the authentication agent, the system bus, presentation and
//! the dialog module.

use super::super::*;
use super::bus::{AgentBus, BusAddress, BusEvent, Wanted};
use super::{AgentReply, AgentStatus, Refusal};
use mesh_core_frontend_shell_adapter::{AUTH_AGENT_INTERFACE, AUTH_AGENT_RESPOND_CAPABILITY};
use std::time::Instant;

const UNAVAILABLE_ISSUE: &str = "auth_agent_unavailable";
/// How long a found or missing helper program is believed.
const HELPER_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// What the shell does with a keyboard event while a request is on screen.
pub(in crate::shell) enum PromptRoute {
    /// No request is on screen; route normally.
    Normal,
    /// Deliver to the dialog.
    Prompt(SurfaceId),
    /// Arrived too early or somewhere else: drop it.
    Drop,
}

/// Facts about the agent the shell keeps between turns.
#[derive(Default)]
pub(in crate::shell) struct AuthAgentHost {
    bus: Option<AgentBus>,
    helper: Option<(Instant, Result<(), String>)>,
    /// `(revision, timed state)` last broadcast to components.
    published: Option<(u64, (bool, bool))>,
    diagnosed: Option<AgentStatus>,
}

impl Shell {
    /// Join the system bus. Registration itself follows once a dialog is
    /// ready, see [`Self::sync_auth_agent`].
    pub(in crate::shell) fn start_auth_agent(
        &mut self,
        handle: &tokio::runtime::Handle,
        address: BusAddress,
        wake: WakeHandle,
    ) {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake.wake());
        self.auth_agent.set_wake(Arc::clone(&wake));
        self.auth_agent_host.bus = Some(AgentBus::start(handle, address, wake));
    }

    /// Whether the auth agent alone shows and hides this surface.
    pub(in crate::shell) fn is_auth_prompt_surface(&self, surface_id: &str) -> bool {
        self.components
            .iter()
            .any(|runtime| runtime.surface_id == surface_id && runtime.component.is_auth_prompt())
    }

    /// The root that draws requests: healthy, granted, and staying after a
    /// profile switch.
    pub(in crate::shell) fn auth_prompt_index(&self) -> Option<usize> {
        let retiring = self
            .profile_handoff
            .as_ref()
            .map(|handoff| handoff.retiring());
        self.components.iter().position(|runtime| {
            runtime.component.is_auth_prompt()
                && !runtime.quarantined
                && runtime.failure_count == 0
                && !retiring.is_some_and(|retiring| {
                    retiring
                        .iter()
                        .any(|surface_id| surface_id.as_str() == runtime.surface_id)
                })
                && self
                    .effective_capabilities
                    .get(runtime.component.id())
                    .is_some_and(|granted| {
                        granted
                            .granted_ids()
                            .any(|id| id == AUTH_AGENT_RESPOND_CAPABILITY)
                    })
        })
    }

    /// Reconcile the agent with the bus, the helper, the session lock and the
    /// dialog. Runs every turn; cheap when nothing is asked.
    pub(in crate::shell) fn sync_auth_agent(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let now = Instant::now();
        let prompt = self.auth_prompt_index();
        self.want_registration(prompt.is_some(), now);
        while let Some(event) = self
            .auth_agent_host
            .bus
            .as_mut()
            .and_then(AgentBus::next_event)
        {
            match event {
                BusEvent::Status(status, reason) => {
                    // A status from before the shell withdrew says nothing
                    // about why it withdrew.
                    if self.registration_obstacle(prompt.is_some(), now).is_none() {
                        self.auth_agent.set_status(status, reason);
                    }
                }
                BusEvent::Begin(request) => self.auth_agent.begin(request, now),
                BusEvent::Withdraw(cookie) => self.auth_agent.withdraw(&cookie, now),
                BusEvent::AuthorityLost => {
                    self.auth_agent
                        .dismiss_all(|| AgentReply::Failed("polkit restarted".into()), now);
                }
            }
        }
        if self.auth_agent.is_open() {
            if self.session_lock.phase() != super::super::session_lock::LockPhase::Unlocked {
                self.auth_agent.dismiss_all(|| AgentReply::Cancelled, now);
            } else if prompt.is_none() {
                tracing::warn!("the authentication dialog is unavailable; refusing the request");
                self.auth_agent.dismiss_all(
                    || AgentReply::Failed("the authentication dialog is unavailable".into()),
                    now,
                );
            }
        }
        self.auth_agent.poll(now);
        if self.auth_agent.is_open() {
            self.auth_agent.set_keyboard(
                self.presentation_engine.caps_lock_active(),
                self.presentation_engine
                    .keyboard_layout()
                    .unwrap_or_default(),
            );
        }
        let mut requests = self.show_auth_prompt(prompt)?;
        self.diagnose_auth_agent();
        requests.extend(self.publish_auth_agent_state(now)?);
        Ok(requests)
    }

    /// Why the shell must not register at all, whatever polkit says.
    fn registration_obstacle(
        &mut self,
        has_prompt: bool,
        now: Instant,
    ) -> Option<(AgentStatus, Option<String>)> {
        if !self.settings.auth_agent.enabled {
            return Some((AgentStatus::Disabled, None));
        }
        if !has_prompt {
            return Some((
                AgentStatus::NoPrompt,
                Some("the active profile has no working authentication dialog".into()),
            ));
        }
        let stale = self
            .auth_agent_host
            .helper
            .as_ref()
            .is_none_or(|(checked, _)| now.duration_since(*checked) >= HELPER_CHECK_INTERVAL);
        if stale {
            self.auth_agent_host.helper = Some((now, self.auth_agent.helper_availability()));
        }
        match &self.auth_agent_host.helper {
            Some((_, Err(reason))) => Some((AgentStatus::NoHelper, Some(reason.clone()))),
            _ => None,
        }
    }

    fn want_registration(&mut self, has_prompt: bool, now: Instant) {
        if self.auth_agent_host.bus.is_none() {
            return;
        }
        let obstacle = self.registration_obstacle(has_prompt, now);
        let registered = obstacle.is_none();
        if let Some((status, reason)) = obstacle {
            self.auth_agent.set_status(status, reason);
        } else if matches!(
            self.auth_agent.status(),
            AgentStatus::Disabled | AgentStatus::NoPrompt | AgentStatus::NoHelper
        ) {
            self.auth_agent.set_status(AgentStatus::Registering, None);
        }
        let locale = format!("{}.UTF-8", self.locale.current().replace('-', "_"));
        if let Some(bus) = &self.auth_agent_host.bus {
            bus.want(Wanted { registered, locale });
        }
    }

    fn show_auth_prompt(
        &mut self,
        prompt: Option<usize>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let mut requests = VecDeque::new();
        // The component harness shows the surface itself, without a request.
        if self.service_stand_ins.is_some() {
            return Ok(requests);
        }
        let shown = prompt
            .filter(|_| self.auth_agent.is_open())
            .map(|index| self.components[index].surface_id.clone());
        for index in 0..self.components.len() {
            if !self.components[index].component.is_auth_prompt() {
                continue;
            }
            let surface_id = self.components[index].surface_id.clone();
            let visible = shown.as_ref() == Some(&surface_id);
            if self.surface_is_effectively_visible(&surface_id) == visible {
                continue;
            }
            requests.extend(self.set_surface_visibility_now(surface_id, visible)?);
            if visible {
                self.components[index].component.receive_keyboard_entry();
            }
        }
        if let Some(surface_id) = shown
            && self.keyboard_focus_surface.as_deref() != Some(surface_id.as_str())
        {
            self.claim_keyboard_focus_for_surface(&surface_id);
        }
        Ok(requests)
    }

    /// Say once why programs will not ask through this shell. Another agent
    /// doing the job, or the user having turned this one off, is no problem.
    fn diagnose_auth_agent(&mut self) {
        let status = self.auth_agent.status();
        if self.auth_agent_host.bus.is_none()
            || self.auth_agent_host.diagnosed == Some(status)
            || status == AgentStatus::Registering
        {
            return;
        }
        self.auth_agent_host.diagnosed = Some(status);
        let message = match status {
            AgentStatus::NoHelper => {
                "MESH cannot ask for administrator passwords: polkit's authentication helper is missing"
            }
            AgentStatus::NoSession => {
                "MESH cannot ask for administrator passwords: it does not belong to a login session"
            }
            AgentStatus::OtherAgent => {
                tracing::info!("another polkit agent serves this session; MESH stays unregistered");
                ""
            }
            _ => "",
        };
        if message.is_empty() {
            self.diagnostics
                .resolve_instance_issue("@mesh/shell", "", UNAVAILABLE_ISSUE);
        } else {
            self.diagnostics.record_instance_issue_with_source(
                "@mesh/shell",
                "",
                UNAVAILABLE_ISSUE,
                mesh_core_diagnostics::DiagnosticCategory::Runtime,
                mesh_core_diagnostics::IssueSeverity::Warning,
                message.to_owned(),
                None,
                None,
            );
        }
    }

    fn publish_auth_agent_state(
        &mut self,
        now: Instant,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let key = (self.auth_agent.revision(), self.auth_agent.timed_state(now));
        if self.auth_agent_host.published == Some(key) {
            return Ok(VecDeque::new());
        }
        self.auth_agent_host.published = Some(key);
        let payload = self.auth_agent.state_payload(now);
        self.broadcast_service_event(ServiceEvent::Updated {
            service: AUTH_AGENT_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload,
        })
    }

    pub(in crate::shell) fn auth_agent_deadline(&self) -> Option<Instant> {
        self.auth_agent.next_deadline(Instant::now())
    }

    /// Decide where an event goes while a request is on screen. The keyboard
    /// belongs to the dialog; a key that lands on another surface was typed
    /// before the dialog took it, and is dropped.
    pub(in crate::shell) fn route_auth_prompt_input(
        &mut self,
        surface_id: &str,
        keyboard: bool,
        acts: bool,
    ) -> PromptRoute {
        if !self.auth_agent.is_open() || self.service_stand_ins.is_some() {
            return PromptRoute::Normal;
        }
        let prompt = self
            .auth_prompt_index()
            .map(|index| self.components[index].surface_id.clone());
        let on_prompt = prompt.as_deref() == Some(surface_id);
        // A release belongs to whichever surface saw the press.
        if !acts || (!keyboard && !on_prompt) {
            return PromptRoute::Normal;
        }
        let admitted = self.auth_agent.admit_input(Instant::now());
        match prompt {
            Some(prompt) if on_prompt && admitted => PromptRoute::Prompt(prompt),
            _ => PromptRoute::Drop,
        }
    }

    /// Run a `mesh.auth-agent` method. Only the module whose dialog is on
    /// screen may answer it.
    pub(in crate::shell) fn apply_auth_agent_command(
        &mut self,
        command: &str,
        payload: &serde_json::Value,
        source_module_id: &str,
    ) -> serde_json::Value {
        let now = Instant::now();
        let owns_prompt = self
            .auth_prompt_index()
            .is_some_and(|index| self.components[index].component.id() == source_module_id);
        let result = if !owns_prompt {
            return serde_json::json!({
                "ok": false,
                "error": "only the module that draws the authentication dialog may answer it",
                "status": "not_the_dialog",
            });
        } else {
            match command {
                "submit" => self.auth_agent.submit(now),
                "respond" => match payload.get("text").and_then(serde_json::Value::as_str) {
                    Some(text) => self.auth_agent.respond(text, now),
                    None => Err(Refusal::Empty),
                },
                "choose_identity" => payload
                    .get("uid")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|uid| u32::try_from(uid).ok())
                    .ok_or(Refusal::UnknownIdentity)
                    .and_then(|uid| self.auth_agent.choose_identity(uid, now)),
                "cancel" => self.auth_agent.cancel(now),
                _ => Err(Refusal::NotAsked),
            }
        };
        match result {
            Ok(()) => serde_json::json!({ "ok": true, "status": "applied" }),
            Err(refusal) => serde_json::json!({
                "ok": false,
                "error": refusal.as_str(),
                "status": refusal.as_str(),
            }),
        }
    }
}

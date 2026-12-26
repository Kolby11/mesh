//! The authentication agent: the core-owned authority behind
//! `mesh.auth-agent` (spec 01 §5.4).
//!
//! polkitd asks the session's agent to authenticate someone before it lets a
//! program act as administrator. This module queues those requests, runs
//! polkit's helper for the one on screen and answers polkitd; the module that
//! owns the `auth-prompt` surface only draws it.
//!
//! Invariants:
//! - Every request is answered exactly once. Dropping a request answers it
//!   with a failure, and a dialog nobody uses is cancelled after
//!   [`IDLE_TIMEOUT`].
//! - The core never decides that a password is right: polkitd accepts only
//!   the helper's own report, which reaches it without passing here.
//! - A typed password is held by [`SessionSecret`] and written only to the
//!   helper. It is never published, logged or handed to a script. polkit's
//!   cookie is treated the same way, so no request can be answered from
//!   outside with what this module publishes.
//! - What the dialog shows about a request comes from polkitd, never from a
//!   module.

mod bus;
mod helper;
mod integration;
mod text;

use super::secret_input::MAX_SECRET_BYTES;
use super::session_lock::backoff_after;
use helper::{HelperEvent, HelperLauncher, HelperOutcome, HelperSession};
use mesh_core_frontend_shell_adapter::SessionSecret;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub(super) use bus::BusAddress;
pub(super) use integration::{AuthAgentHost, PromptRoute};

/// Input is dropped this long after a dialog appears, so a key or click meant
/// for what it covered cannot answer it.
const GRACE: Duration = Duration::from_millis(500);
/// Typing that runs into the dialog keeps it closed to input this much
/// longer after each dropped event, up to [`GRACE_LIMIT`].
const GRACE_EXTENSION: Duration = Duration::from_millis(250);
const GRACE_LIMIT: Duration = Duration::from_millis(1500);
/// A command that answers a request counts only this soon after the user
/// touched the dialog.
const USER_INPUT_WINDOW: Duration = Duration::from_secs(2);
/// A helper silent for this long while it owes a message has failed.
const HELPER_TIMEOUT: Duration = Duration::from_secs(60);
/// A request nobody touches is cancelled, so its program does not wait
/// forever.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_ATTEMPTS: u32 = 5;
const MAX_QUEUED: usize = 16;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AgentReply {
    /// The helper finished; polkitd has its verdict already.
    Completed,
    /// The user, or something acting for them, dismissed the request.
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) uid: u32,
    pub(super) name: String,
    pub(super) real_name: String,
}

/// The program polkitd names as asking, read from `/proc`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Requester {
    pub(super) pid: Option<u32>,
    pub(super) name: String,
    pub(super) path: String,
}

/// One `BeginAuthentication` call. Its strings are already cleaned for
/// display by [`text::clean`].
pub(super) struct AuthRequest {
    pub(super) action_id: String,
    pub(super) message: String,
    pub(super) icon: String,
    pub(super) details: BTreeMap<String, String>,
    pub(super) requester: Requester,
    pub(super) identities: Vec<Identity>,
    pub(super) cookie: SessionSecret,
    pub(super) reply: oneshot::Sender<AgentReply>,
}

/// Why the shell is or is not the session's agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AgentStatus {
    /// `shell.auth_agent.enabled` is false.
    Disabled,
    /// The active profile has no working `auth-prompt` surface.
    NoPrompt,
    NoHelper,
    /// The system bus or polkit cannot be reached.
    NoPolkit,
    NoSession,
    /// Another agent holds this session.
    OtherAgent,
    Registering,
    Registered,
}

impl AgentStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::NoPrompt => "no_prompt",
            Self::NoHelper => "no_helper",
            Self::NoPolkit => "no_polkit",
            Self::NoSession => "no_session",
            Self::OtherAgent => "other_agent",
            Self::Registering => "registering",
            Self::Registered => "registered",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The helper runs but has not asked anything yet.
    Starting,
    Prompt,
    Checking,
}

impl Phase {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Prompt => "prompt",
            Self::Checking => "checking",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    NoRequest,
    /// The dialog appeared too recently.
    NotReady,
    /// The call did not follow input on the dialog.
    NoUserInput,
    Backoff,
    Empty,
    TooLong,
    /// The helper is not waiting for this kind of answer.
    NotAsked,
    UnknownIdentity,
}

impl Refusal {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::NoRequest => "no_request",
            Self::NotReady => "not_ready",
            Self::NoUserInput => "no_user_input",
            Self::Backoff => "backoff",
            Self::Empty => "empty",
            Self::TooLong => "too_long",
            Self::NotAsked => "not_asked",
            Self::UnknownIdentity => "unknown_identity",
        }
    }
}

struct Active {
    /// Distinguishes requests for the dialog; polkit's cookie never leaves
    /// the core.
    id: u64,
    request: AuthRequest,
    identity: usize,
    session: HelperSession,
    phase: Phase,
    prompt: String,
    echo: bool,
    info: String,
    pam_error: String,
    wrong_password: bool,
    /// The running helper has been given at least one answer.
    answered: bool,
    failures: u32,
    retry_at: Option<Instant>,
    shown_at: Instant,
    ready_at: Instant,
    helper_deadline: Instant,
    idle_deadline: Instant,
}

pub(super) struct AuthAgent {
    launcher: Arc<dyn HelperLauncher>,
    wake: Arc<dyn Fn() + Send + Sync>,
    status: AgentStatus,
    reason: Option<String>,
    queue: VecDeque<AuthRequest>,
    active: Option<Active>,
    typed: SessionSecret,
    last_user_input: Option<Instant>,
    caps_lock: bool,
    keyboard_layout: String,
    next_id: u64,
    revision: u64,
}

impl AuthAgent {
    fn new(launcher: Arc<dyn HelperLauncher>) -> Self {
        Self {
            launcher,
            wake: Arc::new(|| {}),
            status: AgentStatus::NoPrompt,
            reason: None,
            queue: VecDeque::new(),
            active: None,
            typed: SessionSecret::default(),
            last_user_input: None,
            caps_lock: false,
            keyboard_layout: String::new(),
            next_id: 0,
            revision: 0,
        }
    }

    /// polkit's own helper, for a running shell.
    pub(super) fn system() -> Self {
        Self::new(Arc::new(helper::PolkitHelper))
    }

    pub(super) fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.wake = wake;
    }

    pub(super) fn helper_availability(&self) -> Result<(), String> {
        self.launcher.availability()
    }

    pub(super) fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn status(&self) -> AgentStatus {
        self.status
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn set_status(&mut self, status: AgentStatus, reason: Option<String>) {
        if (self.status, &self.reason) != (status, &reason) {
            self.status = status;
            self.reason = reason;
            self.changed();
        }
    }

    pub(super) fn set_keyboard(&mut self, caps_lock: bool, layout: &str) {
        if self.caps_lock != caps_lock || self.keyboard_layout != layout {
            self.caps_lock = caps_lock;
            self.keyboard_layout = layout.to_owned();
            self.changed();
        }
    }

    pub(super) fn begin(&mut self, request: AuthRequest, now: Instant) {
        let duplicate = self
            .active
            .iter()
            .map(|active| &active.request)
            .chain(&self.queue)
            .any(|other| other.cookie.as_bytes() == request.cookie.as_bytes());
        let refusal = if request.identities.is_empty() {
            Some("polkit named no user who could authenticate")
        } else if duplicate {
            Some("this request is already waiting")
        } else if self.queue.len() >= MAX_QUEUED {
            Some("too many requests are waiting")
        } else {
            None
        };
        if let Some(reason) = refusal {
            let _ = request.reply.send(AgentReply::Failed(reason.into()));
            return;
        }
        tracing::info!(
            action_id = request.action_id,
            requester = request.requester.name,
            "administrator access requested"
        );
        self.queue.push_back(request);
        self.changed();
        self.activate_next(now);
    }

    fn activate_next(&mut self, now: Instant) {
        while self.active.is_none()
            && let Some(request) = self.queue.pop_front()
        {
            let identity = default_identity(&request.identities);
            let session = match self.start_helper(&request, identity) {
                Ok(session) => session,
                Err(error) => {
                    let _ = request.reply.send(AgentReply::Failed(error.to_string()));
                    continue;
                }
            };
            self.next_id = self.next_id.wrapping_add(1);
            self.typed.wipe();
            self.last_user_input = None;
            self.active = Some(Active {
                id: self.next_id,
                request,
                identity,
                session,
                phase: Phase::Starting,
                prompt: String::new(),
                echo: false,
                info: String::new(),
                pam_error: String::new(),
                wrong_password: false,
                answered: false,
                failures: 0,
                retry_at: None,
                shown_at: now,
                ready_at: now + GRACE,
                helper_deadline: now + HELPER_TIMEOUT,
                idle_deadline: now + IDLE_TIMEOUT,
            });
            self.changed();
        }
    }

    fn start_helper(
        &self,
        request: &AuthRequest,
        identity: usize,
    ) -> std::io::Result<HelperSession> {
        HelperSession::start(
            Arc::clone(&self.launcher),
            request.identities[identity].name.clone(),
            request.cookie.clone(),
            Arc::clone(&self.wake),
        )
    }

    /// Replace the helper with a fresh one for the same request, which polkit
    /// accepts until the request is answered.
    fn restart_helper(&mut self, now: Instant) {
        self.typed.wipe();
        let Some(active) = &self.active else {
            return;
        };
        match self.start_helper(&active.request, active.identity) {
            Ok(session) => {
                if let Some(active) = &mut self.active {
                    active.session = session;
                    active.phase = Phase::Starting;
                    active.prompt.clear();
                    active.echo = false;
                    active.info.clear();
                    active.answered = false;
                    active.helper_deadline = now + HELPER_TIMEOUT;
                }
                self.changed();
            }
            Err(error) => self.finish(AgentReply::Failed(error.to_string()), now),
        }
    }

    /// Answer the request on screen and move on to the next one.
    fn finish(&mut self, reply: AgentReply, now: Instant) {
        self.typed.wipe();
        self.last_user_input = None;
        if let Some(active) = self.active.take() {
            tracing::info!(
                action_id = active.request.action_id,
                outcome = match &reply {
                    AgentReply::Completed => "authenticated",
                    AgentReply::Cancelled => "cancelled",
                    AgentReply::Failed(_) => "failed",
                },
                "administrator access answered"
            );
            let _ = active.request.reply.send(reply);
            self.changed();
        }
        self.activate_next(now);
    }

    /// polkitd withdrew a request, or its program went away.
    pub(super) fn withdraw(&mut self, cookie: &SessionSecret, now: Instant) {
        let same = |request: &AuthRequest| request.cookie.as_bytes() == cookie.as_bytes();
        if self
            .active
            .as_ref()
            .is_some_and(|active| same(&active.request))
        {
            self.finish(AgentReply::Cancelled, now);
            return;
        }
        if let Some(index) = self.queue.iter().position(same)
            && let Some(request) = self.queue.remove(index)
        {
            let _ = request.reply.send(AgentReply::Cancelled);
            self.changed();
        }
    }

    /// Answer everything at once: the session locks, the dialog broke, or
    /// polkitd is gone.
    pub(super) fn dismiss_all(&mut self, reply: impl Fn() -> AgentReply, now: Instant) {
        for request in std::mem::take(&mut self.queue) {
            let _ = request.reply.send(reply());
        }
        self.finish(reply(), now);
    }

    /// Take in what the helper said and what timed out.
    pub(super) fn poll(&mut self, now: Instant) {
        while let Some(event) = self
            .active
            .as_ref()
            .and_then(|active| active.session.next_event())
        {
            self.apply_helper_event(event, now);
        }
        let Some(active) = &self.active else {
            return;
        };
        if active.phase != Phase::Prompt && now >= active.helper_deadline {
            tracing::warn!("polkit's helper did not answer in time");
            self.finish(AgentReply::Failed("authentication timed out".into()), now);
        } else if now >= active.idle_deadline {
            self.finish(AgentReply::Cancelled, now);
        }
    }

    fn apply_helper_event(&mut self, event: HelperEvent, now: Instant) {
        let Some(active) = &mut self.active else {
            return;
        };
        active.helper_deadline = now + HELPER_TIMEOUT;
        match event {
            HelperEvent::Prompt { echo, text } => {
                active.phase = Phase::Prompt;
                active.prompt = text::clean(&text, text::PROMPT_CHARS);
                active.echo = echo;
                self.typed.wipe();
                self.changed();
            }
            HelperEvent::Info(text) => {
                active.info = text::clean(&text, text::MESSAGE_CHARS);
                self.changed();
            }
            HelperEvent::Error(text) => {
                active.pam_error = text::clean(&text, text::MESSAGE_CHARS);
                self.changed();
            }
            HelperEvent::Finished(HelperOutcome::Success) => {
                self.finish(AgentReply::Completed, now);
            }
            HelperEvent::Finished(HelperOutcome::Broken(reason)) => {
                tracing::warn!(%reason, "polkit's helper failed");
                self.finish(AgentReply::Failed(reason), now);
            }
            HelperEvent::Finished(HelperOutcome::Failure) => {
                // A refusal nobody typed anything for would repeat at once.
                if !active.answered {
                    let reason = "authentication was refused without a prompt".to_owned();
                    self.finish(AgentReply::Failed(reason), now);
                    return;
                }
                active.failures += 1;
                if active.failures >= MAX_ATTEMPTS {
                    self.finish(AgentReply::Failed("too many failed attempts".into()), now);
                    return;
                }
                let wait = backoff_after(active.failures);
                active.retry_at = (!wait.is_zero()).then(|| now + wait);
                active.wrong_password = true;
                self.restart_helper(now);
            }
        }
    }

    /// Whether input may act on the dialog now. A refused event restarts the
    /// quiet time the dialog waits for.
    pub(super) fn admit_input(&mut self, now: Instant) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        if now >= active.ready_at {
            active.idle_deadline = now + IDLE_TIMEOUT;
            self.last_user_input = Some(now);
            return true;
        }
        active.ready_at = active
            .ready_at
            .max(now + GRACE_EXTENSION)
            .min(active.shown_at + GRACE_LIMIT);
        false
    }

    /// End the grace period, as waiting for it would.
    #[cfg(test)]
    pub(super) fn open_to_input(&mut self) {
        if let Some(active) = &mut self.active {
            active.ready_at = active.shown_at;
        }
    }

    pub(super) fn typed(&self) -> &SessionSecret {
        &self.typed
    }

    /// The buffer typing edits. `None` unless the helper waits for a hidden
    /// answer; with no request at all nothing can submit it.
    pub(super) fn typed_mut(&mut self) -> Option<&mut SessionSecret> {
        self.active
            .as_ref()
            .is_none_or(|active| active.phase == Phase::Prompt && !active.echo)
            .then_some(&mut self.typed)
    }

    /// Give the typed password to the helper.
    pub(super) fn submit(&mut self, now: Instant) -> Result<(), Refusal> {
        self.check_answer(false, now)?;
        if self.typed.is_empty() {
            return Err(Refusal::Empty);
        }
        let answer = self.typed.take();
        self.send_answer(&answer, now);
        Ok(())
    }

    /// Answer a prompt whose answer is not secret, such as a user name.
    pub(super) fn respond(&mut self, text: &str, now: Instant) -> Result<(), Refusal> {
        self.check_answer(true, now)?;
        if text.len() > MAX_SECRET_BYTES || text.contains(['\n', '\0']) {
            return Err(Refusal::TooLong);
        }
        self.send_answer(&SessionSecret::new(text), now);
        Ok(())
    }

    fn check_answer(&self, echo: bool, now: Instant) -> Result<(), Refusal> {
        let active = self.check_user_input(now)?;
        if active.phase != Phase::Prompt || active.echo != echo {
            return Err(Refusal::NotAsked);
        }
        if active.retry_at.is_some_and(|retry_at| retry_at > now) {
            return Err(Refusal::Backoff);
        }
        Ok(())
    }

    fn check_user_input(&self, now: Instant) -> Result<&Active, Refusal> {
        let active = self.active.as_ref().ok_or(Refusal::NoRequest)?;
        if now < active.ready_at {
            return Err(Refusal::NotReady);
        }
        self.last_user_input
            .is_some_and(|at| now.saturating_duration_since(at) < USER_INPUT_WINDOW)
            .then_some(active)
            .ok_or(Refusal::NoUserInput)
    }

    fn send_answer(&mut self, answer: &SessionSecret, now: Instant) {
        let Some(active) = &mut self.active else {
            return;
        };
        if let Err(error) = active.session.respond(answer) {
            // Its reader reports the end of the helper as the next event.
            tracing::warn!(%error, "polkit's helper took no answer");
        }
        active.phase = Phase::Checking;
        active.answered = true;
        active.wrong_password = false;
        active.pam_error.clear();
        active.info.clear();
        active.helper_deadline = now + HELPER_TIMEOUT;
        self.changed();
    }

    pub(super) fn choose_identity(&mut self, uid: u32, now: Instant) -> Result<(), Refusal> {
        let active = self.check_user_input(now)?;
        let index = active
            .request
            .identities
            .iter()
            .position(|identity| identity.uid == uid)
            .ok_or(Refusal::UnknownIdentity)?;
        if index == active.identity {
            return Ok(());
        }
        if let Some(active) = &mut self.active {
            active.identity = index;
            active.wrong_password = false;
            active.pam_error.clear();
        }
        self.restart_helper(now);
        Ok(())
    }

    /// Refusing access needs no proof of a user: it can only deny.
    pub(super) fn cancel(&mut self, now: Instant) -> Result<(), Refusal> {
        if self.active.is_none() {
            return Err(Refusal::NoRequest);
        }
        self.finish(AgentReply::Cancelled, now);
        Ok(())
    }

    fn retry_after(&self, now: Instant) -> Duration {
        self.active
            .as_ref()
            .and_then(|active| active.retry_at)
            .map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
    }

    /// Parts of the published state that move with time alone.
    pub(super) fn timed_state(&self, now: Instant) -> (bool, bool) {
        let ready = self
            .active
            .as_ref()
            .is_some_and(|active| now >= active.ready_at);
        (ready, !self.retry_after(now).is_zero())
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let active = self.active.as_ref()?;
        [
            Some(active.idle_deadline),
            (active.phase != Phase::Prompt).then_some(active.helper_deadline),
            Some(active.ready_at).filter(|at| *at > now),
            active.retry_at.filter(|at| *at > now),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub(super) fn state_payload(&self, now: Instant) -> serde_json::Value {
        let active = self.active.as_ref();
        let error = active.and_then(|active| {
            if active.wrong_password {
                Some("wrong_password")
            } else if !active.pam_error.is_empty() {
                Some("message")
            } else {
                None
            }
        });
        serde_json::json!({
            "available": self.status == AgentStatus::Registered,
            "status": self.status.as_str(),
            "reason": self.reason,
            "active": active.is_some(),
            "request": active.map_or(serde_json::json!({}), request_payload),
            "phase": active.map_or("idle", |active| active.phase.as_str()),
            "ready": self.timed_state(now).0,
            "prompt": active.map_or("", |active| active.prompt.as_str()),
            "echo": active.is_some_and(|active| active.echo),
            "info": active.map_or("", |active| active.info.as_str()),
            "error": error,
            "error_message": active.map_or("", |active| active.pam_error.as_str()),
            "failures": active.map_or(0, |active| active.failures),
            "attempts_left": active.map_or(MAX_ATTEMPTS, |active| MAX_ATTEMPTS - active.failures),
            "retry_after_ms": u64::try_from(self.retry_after(now).as_millis()).unwrap_or(u64::MAX),
            "queued": self.queue.len(),
            "caps_lock": self.caps_lock,
            "keyboard_layout": self.keyboard_layout,
        })
    }
}

fn request_payload(active: &Active) -> serde_json::Value {
    let request = &active.request;
    serde_json::json!({
        "id": active.id,
        "action_id": request.action_id,
        "message": request.message,
        "icon": request.icon,
        "program": {
            "name": request.requester.name,
            "path": request.requester.path,
            "pid": request.requester.pid,
        },
        "details": request.details,
        "identities": request
            .identities
            .iter()
            .map(|identity| serde_json::json!({
                "uid": identity.uid,
                "name": identity.name,
                "real_name": identity.real_name,
            }))
            .collect::<Vec<_>>(),
        "identity": request.identities[active.identity].uid,
    })
}

/// The user running the session if they may authenticate, else root, else
/// the first one polkit named.
fn default_identity(identities: &[Identity]) -> usize {
    // SAFETY: getuid has no preconditions and cannot fail.
    let current = unsafe { libc::getuid() };
    [current, 0]
        .into_iter()
        .find_map(|uid| identities.iter().position(|identity| identity.uid == uid))
        .unwrap_or(0)
}

#[cfg(test)]
pub(in crate::shell) mod tests;

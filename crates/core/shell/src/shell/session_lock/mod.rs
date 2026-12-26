//! The session-lock authority: the core-owned state machine behind
//! `mesh.session-lock` (spec 01 §5.4).
//!
//! Invariants:
//! - The session unlocks only after the authenticator reports success for a
//!   submitted secret. Errors, panics, timeouts, a crashed lock UI and a
//!   missing authenticator all leave it locked.
//! - A lock is refused up front when no authenticator is available or the
//!   session's user is unknown, so the shell never locks a session it could
//!   not unlock.
//! - Secrets are owned by [`SessionSecret`], which zeroes its bytes on drop,
//!   and are never logged or persisted. The typed password never leaves the
//!   core: the lock UI learns only how long it is.

mod integration;
mod pam;

use mesh_core_frontend_shell_adapter::SessionSecret;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(super) use integration::LockInputRoute;
pub(super) use pam::PamAuthenticator;

/// Failures that cost nothing beyond PAM's own delay.
const FREE_ATTEMPTS: u32 = 3;
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// An authenticator that has not answered by then is abandoned and the
/// attempt counts as failed; the session stays locked.
const AUTHENTICATION_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LockPhase {
    Unlocked,
    /// Requested; waiting for the compositor to cover every output.
    Locking,
    Locked,
    Authenticating,
}

impl LockPhase {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::Locking => "locking",
            Self::Locked => "locked",
            Self::Authenticating => "authenticating",
        }
    }

    pub(super) const fn is_held(self) -> bool {
        matches!(self, Self::Locked | Self::Authenticating)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LockError {
    WrongPassword,
    /// A secret arrived before the backoff expired.
    Backoff,
    /// The authenticator could not run (PAM error, timeout, worker failure).
    AuthenticationError,
    /// The compositor refused or ended the lock.
    CompositorEnded,
    /// Locking was refused because unlocking would be impossible.
    Unavailable,
}

impl LockError {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::WrongPassword => "wrong_password",
            Self::Backoff => "backoff",
            Self::AuthenticationError => "authentication_error",
            Self::CompositorEnded => "compositor_ended",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AuthOutcome {
    Success,
    Failure,
    Error(String),
}

/// Checks a secret for the session's user. Runs on a worker thread.
pub(super) trait Authenticator: Send + Sync {
    /// `Err` with a user-facing reason when authentication cannot work, in
    /// which case the authority refuses to lock.
    fn availability(&self) -> Result<(), String>;
    fn authenticate(&self, user: &str, secret: &SessionSecret) -> AuthOutcome;
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct LockUser {
    pub(super) name: String,
    pub(super) real_name: String,
    pub(super) avatar: Option<String>,
}

impl LockUser {
    /// The user running the shell, from the password database.
    pub(super) fn current() -> Self {
        // SAFETY: getpwuid returns a pointer into static storage or null; the
        // fields are copied out before any other passwd call can reuse it.
        let entry = unsafe { libc::getpwuid(libc::getuid()) };
        if entry.is_null() {
            return Self::default();
        }
        let read = |field: *const libc::c_char| {
            if field.is_null() {
                return String::new();
            }
            // SAFETY: non-null passwd fields are NUL-terminated C strings.
            unsafe { std::ffi::CStr::from_ptr(field) }
                .to_string_lossy()
                .into_owned()
        };
        // SAFETY: `entry` was checked for null above.
        let (name, gecos, home) = unsafe {
            (
                read((*entry).pw_name),
                read((*entry).pw_gecos),
                read((*entry).pw_dir),
            )
        };
        let real_name = gecos
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let avatar = [
            format!("/var/lib/AccountsService/icons/{name}"),
            format!("{home}/.face"),
        ]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file());
        Self {
            name,
            real_name,
            avatar,
        }
    }
}

/// Seconds to wait after the `failures`-th consecutive failure.
pub(super) fn backoff_after(failures: u32) -> Duration {
    if failures <= FREE_ATTEMPTS {
        return Duration::ZERO;
    }
    let exponent = (failures - FREE_ATTEMPTS - 1).min(16);
    Duration::from_secs(1u64 << exponent).min(MAX_BACKOFF)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LockRequest {
    /// Ask the compositor for the lock.
    Engage,
    /// Already locking or locked.
    Unchanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SubmitResult {
    Started,
    Rejected(LockError),
    /// Not locked, or an attempt is already running.
    Ignored,
}

/// What a finished authentication asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Resolution {
    Unlock,
    StayLocked,
}

pub(super) struct SessionLockAuthority {
    phase: LockPhase,
    failures: u32,
    retry_at: Option<Instant>,
    last_error: Option<LockError>,
    authenticator: Arc<dyn Authenticator>,
    pending: Option<PendingAuthentication>,
    user: LockUser,
    lookup_user: fn() -> LockUser,
    /// The lock UI crashed or is missing; the core fallback takes input.
    ui_failed: bool,
    /// Typed into the lock UI or a core fallback surface.
    typed: SessionSecret,
    caps_lock: bool,
    keyboard_layout: String,
    revision: u64,
}

struct PendingAuthentication {
    outcome: Receiver<AuthOutcome>,
    started: Instant,
}

impl SessionLockAuthority {
    pub(super) fn new(authenticator: Arc<dyn Authenticator>, user: LockUser) -> Self {
        Self {
            phase: LockPhase::Unlocked,
            failures: 0,
            retry_at: None,
            last_error: None,
            authenticator,
            pending: None,
            user,
            lookup_user: LockUser::current,
            ui_failed: false,
            typed: SessionSecret::default(),
            caps_lock: false,
            keyboard_layout: String::new(),
            revision: 0,
        }
    }

    pub(super) fn phase(&self) -> LockPhase {
        self.phase
    }

    #[cfg(test)]
    pub(super) fn failures(&self) -> u32 {
        self.failures
    }

    pub(super) fn last_error(&self) -> Option<LockError> {
        self.last_error
    }

    pub(super) fn ui_failed(&self) -> bool {
        self.ui_failed
    }

    /// Bumped on every observable change, so the shell republishes state only
    /// when something moved.
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn availability(&self, protocol_supported: bool) -> Result<(), String> {
        if !protocol_supported {
            return Err("the compositor does not offer ext-session-lock-v1".into());
        }
        if self.user.name.is_empty() {
            return Err("the password database has no name for the current user".into());
        }
        self.authenticator.availability()
    }

    pub(super) fn request_lock(&mut self, protocol_supported: bool) -> Result<LockRequest, String> {
        if self.phase != LockPhase::Unlocked {
            return Ok(LockRequest::Unchanged);
        }
        // The lookup can fail while the session starts, for example before a
        // network account service answers.
        if self.user.name.is_empty() {
            self.user = (self.lookup_user)();
        }
        if let Err(reason) = self.availability(protocol_supported) {
            self.last_error = Some(LockError::Unavailable);
            self.changed();
            return Err(reason);
        }
        self.phase = LockPhase::Locking;
        self.last_error = None;
        self.ui_failed = false;
        self.typed.wipe();
        self.changed();
        Ok(LockRequest::Engage)
    }

    /// The compositor could not take the lock request at all.
    pub(super) fn engage_failed(&mut self) {
        self.phase = LockPhase::Unlocked;
        self.last_error = Some(LockError::Unavailable);
        self.changed();
    }

    pub(super) fn compositor_locked(&mut self) {
        if self.phase == LockPhase::Locking {
            self.phase = LockPhase::Locked;
            self.changed();
        }
    }

    pub(super) fn compositor_finished(&mut self) {
        if self.phase == LockPhase::Unlocked {
            return;
        }
        self.reset_unlocked();
        self.last_error = Some(LockError::CompositorEnded);
        self.changed();
    }

    /// Start checking what was typed. The worker drops (and so zeroes) it when
    /// done. During a backoff the text is kept, to submit again afterwards.
    pub(super) fn submit(
        &mut self,
        now: Instant,
        wake: impl Fn() + Send + 'static,
    ) -> SubmitResult {
        if self.phase != LockPhase::Locked || self.typed.is_empty() {
            return SubmitResult::Ignored;
        }
        if self.retry_at.is_some_and(|retry_at| retry_at > now) {
            self.last_error = Some(LockError::Backoff);
            self.changed();
            return SubmitResult::Rejected(LockError::Backoff);
        }
        let secret = self.typed.take();
        let (sender, outcome) = mpsc::channel();
        let authenticator = Arc::clone(&self.authenticator);
        let user = self.user.name.clone();
        let spawned = std::thread::Builder::new()
            .name("mesh-session-auth".into())
            .spawn(move || {
                let result = authenticator.authenticate(&user, &secret);
                drop(secret);
                let _ = sender.send(result);
                wake();
            });
        if spawned.is_err() {
            self.last_error = Some(LockError::AuthenticationError);
            self.changed();
            return SubmitResult::Rejected(LockError::AuthenticationError);
        }
        self.pending = Some(PendingAuthentication {
            outcome,
            started: now,
        });
        self.phase = LockPhase::Authenticating;
        self.last_error = None;
        self.changed();
        SubmitResult::Started
    }

    /// Collect a finished authentication, or abandon one past its timeout.
    pub(super) fn poll(&mut self, now: Instant) -> Option<Resolution> {
        let pending = self.pending.as_ref()?;
        let outcome = match pending.outcome.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty)
                if now.duration_since(pending.started) < AUTHENTICATION_TIMEOUT =>
            {
                return None;
            }
            Err(TryRecvError::Empty) => AuthOutcome::Error("authentication timed out".into()),
            Err(TryRecvError::Disconnected) => {
                AuthOutcome::Error("authentication worker stopped".into())
            }
        };
        self.pending = None;
        Some(self.resolve(outcome, now))
    }

    fn resolve(&mut self, outcome: AuthOutcome, now: Instant) -> Resolution {
        if self.phase != LockPhase::Authenticating {
            return Resolution::StayLocked;
        }
        match outcome {
            AuthOutcome::Success => {
                self.reset_unlocked();
                self.changed();
                Resolution::Unlock
            }
            AuthOutcome::Failure => {
                self.failures = self.failures.saturating_add(1);
                let wait = backoff_after(self.failures);
                self.retry_at = (!wait.is_zero()).then(|| now + wait);
                self.last_error = Some(LockError::WrongPassword);
                self.phase = LockPhase::Locked;
                self.changed();
                Resolution::StayLocked
            }
            AuthOutcome::Error(reason) => {
                tracing::warn!(%reason, "session authentication could not run");
                self.last_error = Some(LockError::AuthenticationError);
                self.phase = LockPhase::Locked;
                self.changed();
                Resolution::StayLocked
            }
        }
    }

    fn reset_unlocked(&mut self) {
        self.phase = LockPhase::Unlocked;
        self.failures = 0;
        self.retry_at = None;
        self.last_error = None;
        self.pending = None;
        self.ui_failed = false;
        self.typed.wipe();
    }

    /// Time left before another secret is accepted.
    pub(super) fn retry_after(&self, now: Instant) -> Duration {
        self.retry_at.map_or(Duration::ZERO, |retry_at| {
            retry_at.saturating_duration_since(now)
        })
    }

    /// When the published state next changes on its own: a backoff expiring
    /// or an authentication timing out.
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let retry = self.retry_at.filter(|retry_at| *retry_at > now);
        let timeout = self
            .pending
            .as_ref()
            .map(|pending| pending.started + AUTHENTICATION_TIMEOUT);
        match (retry, timeout) {
            (Some(retry), Some(timeout)) => Some(retry.min(timeout)),
            (deadline, None) | (None, deadline) => deadline,
        }
    }

    /// Record that the lock UI crashed or went missing. Never unlocks.
    pub(super) fn set_ui_failed(&mut self, failed: bool) {
        if self.ui_failed != failed {
            self.ui_failed = failed;
            self.changed();
        }
    }

    pub(super) fn set_caps_lock(&mut self, active: bool) {
        if self.caps_lock != active {
            self.caps_lock = active;
            self.changed();
        }
    }

    pub(super) fn set_keyboard_layout(&mut self, layout: &str) {
        if self.keyboard_layout != layout {
            self.keyboard_layout = layout.to_owned();
            self.changed();
        }
    }

    pub(super) fn typed(&self) -> &SessionSecret {
        &self.typed
    }

    /// The buffer typing edits, or `None` while an attempt is being checked.
    pub(super) fn typed_mut(&mut self) -> Option<&mut SessionSecret> {
        (self.phase != LockPhase::Authenticating).then_some(&mut self.typed)
    }

    pub(super) fn state_payload(
        &self,
        protocol_supported: bool,
        now: Instant,
    ) -> serde_json::Value {
        let availability = self.availability(protocol_supported);
        serde_json::json!({
            "available": availability.is_ok(),
            "unavailable_reason": availability.err(),
            "phase": self.phase.as_str(),
            "failures": self.failures,
            "retry_after_ms": u64::try_from(self.retry_after(now).as_millis()).unwrap_or(u64::MAX),
            "last_error": self.last_error.map(LockError::as_str),
            "caps_lock": self.caps_lock,
            "keyboard_layout": self.keyboard_layout,
            "fallback": self.phase != LockPhase::Unlocked && self.ui_failed,
            "user": {
                "name": self.user.name,
                "real_name": self.user.real_name,
                "avatar": self.user.avatar,
            },
        })
    }
}

/// Accepts one password, for shell tests that must not reach PAM.
#[cfg(test)]
pub(in crate::shell) struct TestAuthenticator {
    password: Option<&'static str>,
}

#[cfg(test)]
impl TestAuthenticator {
    pub(in crate::shell) fn accepting(password: &'static str) -> Self {
        Self {
            password: Some(password),
        }
    }

    pub(in crate::shell) fn unavailable() -> Self {
        Self { password: None }
    }
}

#[cfg(test)]
impl Authenticator for TestAuthenticator {
    fn availability(&self) -> Result<(), String> {
        self.password
            .map(|_| ())
            .ok_or_else(|| "no authenticator in this test".to_string())
    }

    fn authenticate(&self, _user: &str, secret: &SessionSecret) -> AuthOutcome {
        match self.password {
            Some(password) if secret.as_bytes() == password.as_bytes() => AuthOutcome::Success,
            Some(_) => AuthOutcome::Failure,
            None => AuthOutcome::Error("unavailable".into()),
        }
    }
}

#[cfg(test)]
mod tests;

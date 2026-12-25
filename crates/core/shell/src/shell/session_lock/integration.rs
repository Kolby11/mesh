//! Wiring between the session-lock authority, presentation and the lock UI.

use super::super::*;
use super::{LockError, LockPhase, LockRequest, Resolution, SubmitResult};
use mesh_core_frontend_shell_adapter::{SESSION_LOCK_INTERFACE, SessionSecret};
use mesh_core_presentation::{
    LockIndicator, LockIndicatorState, SessionLockEvent, is_lock_fallback_surface,
};
use std::time::Instant;

/// Upper bound on what the core fallback buffers; longer input is dropped.
pub(in crate::shell) const LOCK_FALLBACK_MAX_SECRET_BYTES: usize = 512;

/// What the shell does with an input event while the session is locked.
pub(in crate::shell) enum LockInputRoute {
    /// Not locked; route normally.
    Normal,
    /// Deliver to this surface instead of the one the event arrived on.
    Redirect(SurfaceId),
    /// Consumed by the core (fallback typing) or dropped.
    Consumed,
}

impl Shell {
    /// All non-popup components declared `mesh.surface.role: "lock"`, with the
    /// root/home instance first so primary focus stays deterministic.
    pub(in crate::shell) fn lock_ui_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .components
            .iter()
            .enumerate()
            .filter_map(|(index, runtime)| {
                (runtime.component.surface_role() == mesh_core_wayland::SurfaceRole::Lock
                    && runtime.parent.popup_parent_surface.is_none())
                .then_some(index)
            })
            .collect();
        indices.sort_by_key(|&index| self.components[index].output_root.is_some());
        indices
    }

    fn lock_ui_healthy(&self, index: usize) -> bool {
        let runtime = &self.components[index];
        !runtime.quarantined && runtime.failure_count == 0
    }

    pub(in crate::shell) fn apply_lock_session(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let _ = self.engage_session_lock();
        self.sync_session_lock()
    }

    /// Lock for an IPC client that waits for the outcome: `response` is
    /// answered once the compositor confirms the lock, or when it is refused.
    pub(in crate::shell) fn apply_ipc_lock(
        &mut self,
        response: IpcLockResponseSender,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let refusal = self.engage_session_lock().err();
        let requests = self.sync_session_lock()?;
        match refusal {
            Some(reason) => {
                let _ = response.send(IpcLockResponse::Refused { reason });
            }
            None => {
                self.pending_lock_acks.push(response);
                self.resolve_lock_acks();
            }
        }
        Ok(requests)
    }

    fn engage_session_lock(&mut self) -> Result<(), String> {
        let supported = self.presentation_engine.session_lock_supported();
        match self.session_lock.request_lock(supported) {
            Ok(LockRequest::Unchanged) => Ok(()),
            Ok(LockRequest::Engage) => self.presentation_engine.lock_session().map_err(|error| {
                tracing::error!(%error, "the compositor refused the session lock");
                self.session_lock.engage_failed();
                format!("the compositor refused the session lock: {error}")
            }),
            Err(reason) => {
                tracing::error!(%reason, "refusing to lock the session: it could not be unlocked");
                self.diagnostics.record_lifecycle_error(
                    "@mesh/shell",
                    "session_lock_unavailable",
                    reason.clone(),
                );
                Err(reason)
            }
        }
    }

    /// Answer waiting `shell:lock` clients once the lock left `Locking`.
    fn resolve_lock_acks(&mut self) {
        if self.pending_lock_acks.is_empty() {
            return;
        }
        let outcome = match self.session_lock.phase() {
            LockPhase::Locking => return,
            LockPhase::Locked | LockPhase::Authenticating => IpcLockResponse::Locked,
            LockPhase::Unlocked => IpcLockResponse::Refused {
                reason: match self.session_lock.last_error() {
                    Some(LockError::CompositorEnded) => {
                        "the compositor ended the lock before confirming it".into()
                    }
                    Some(error) => error.as_str().into(),
                    None => "the session unlocked before the lock was confirmed".into(),
                },
            },
        };
        for ack in self.pending_lock_acks.drain(..) {
            let _ = ack.send(outcome.clone());
        }
    }

    pub(in crate::shell) fn apply_authenticate_session(
        &mut self,
        secret: SessionSecret,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.submit_session_secret(secret);
        self.sync_session_lock()
    }

    fn submit_session_secret(&mut self, secret: SessionSecret) {
        let wake = self.wake_handle.clone();
        let result = self.session_lock.submit(secret, Instant::now(), move || {
            if let Some(wake) = wake.as_ref() {
                wake.wake();
            }
        });
        if let SubmitResult::Rejected(error) = result {
            tracing::info!(error = error.as_str(), "session authentication not started");
        }
    }

    /// Reconcile the lock with the compositor, the authenticator and the lock
    /// UI. Runs every turn; cheap when unlocked.
    pub(in crate::shell) fn sync_session_lock(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let now = Instant::now();
        let mut requests = VecDeque::new();
        for event in self.presentation_engine.take_session_lock_events() {
            match event {
                SessionLockEvent::Locked => self.session_lock.compositor_locked(),
                SessionLockEvent::Finished => self.session_lock.compositor_finished(),
            }
        }
        if self.session_lock.poll(now) == Some(Resolution::Unlock) {
            // Only reached after the authenticator reported success. Release
            // the lock before unmapping the UI, so no fallback is recreated
            // on the output it held.
            self.presentation_engine.unlock_session();
        }

        let phase = self.session_lock.phase();
        if phase != LockPhase::Unlocked {
            self.session_lock
                .set_caps_lock(self.presentation_engine.caps_lock_active());
            self.session_lock
                .set_keyboard_layout(self.presentation_engine.keyboard_layout().unwrap_or_default());
        }
        let ui_indices = self.lock_ui_indices();
        if phase.is_held() {
            let healthy = !ui_indices.is_empty()
                && ui_indices.iter().all(|&index| self.lock_ui_healthy(index));
            if !healthy {
                if !self.session_lock.ui_failed() {
                    tracing::warn!(
                        "lock UI unavailable; the core fallback keeps the session locked"
                    );
                }
                self.session_lock.set_ui_failed(true);
            }
        }
        let want_visible = phase.is_held() && !self.session_lock.ui_failed();
        let mut visible_lock_surfaces = Vec::with_capacity(ui_indices.len());
        for &index in &ui_indices {
            let surface_id = self.components[index].surface_id.clone();
            if self.surface_is_effectively_visible(&surface_id) != want_visible {
                requests.extend(self.set_surface_visibility_now(surface_id.clone(), want_visible)?);
                if want_visible {
                    // Focus the first Tab stop, the password field, so every
                    // output's lock screen is usable without a pointer.
                    self.components[index].component.receive_keyboard_entry();
                }
            }
            if want_visible {
                visible_lock_surfaces.push(surface_id);
            }
        }
        if want_visible && !visible_lock_surfaces.is_empty() {
            let focus_on_visible_lock_ui = self
                .keyboard_focus_surface
                .as_ref()
                .is_some_and(|focused| visible_lock_surfaces.iter().any(|id| id == focused));
            if !focus_on_visible_lock_ui {
                let primary_id = visible_lock_surfaces[0].clone();
                self.claim_keyboard_focus_for_surface(&primary_id);
                self.keyboard_focus_surface = Some(primary_id);
            }
        }
        self.resolve_lock_acks();
        self.presentation_engine
            .set_lock_indicator(self.lock_indicator());
        requests.extend(self.publish_session_lock_state(now)?);
        Ok(requests)
    }

    fn lock_indicator(&self) -> LockIndicator {
        let typed = self.session_lock.fallback_secret_chars();
        let state = match (self.session_lock.phase(), self.session_lock.last_error()) {
            (LockPhase::Authenticating, _) => LockIndicatorState::Busy,
            (
                _,
                Some(
                    LockError::WrongPassword | LockError::Backoff | LockError::AuthenticationError,
                ),
            ) if typed == 0 => LockIndicatorState::Failed,
            _ => LockIndicatorState::Idle,
        };
        LockIndicator {
            typed: u8::try_from(typed).unwrap_or(u8::MAX),
            state,
        }
    }

    fn publish_session_lock_state(
        &mut self,
        now: Instant,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let waiting = !self.session_lock.retry_after(now).is_zero();
        let key = (self.session_lock.revision(), waiting);
        if self.session_lock_published == Some(key) {
            return Ok(VecDeque::new());
        }
        self.session_lock_published = Some(key);
        let payload = self
            .session_lock
            .state_payload(self.presentation_engine.session_lock_supported(), now);
        self.broadcast_service_event(ServiceEvent::Updated {
            service: SESSION_LOCK_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload,
        })
    }

    pub(in crate::shell) fn session_lock_deadline(&self) -> Option<Instant> {
        self.session_lock.next_deadline(Instant::now())
    }

    /// Decide where an input event goes while the session is locked. Keyboard
    /// input reaches only the lock UI or the core fallback, whatever surface
    /// the shell last focused.
    pub(in crate::shell) fn route_locked_input(
        &mut self,
        physical_surface_id: &str,
        keyboard: bool,
    ) -> LockInputRoute {
        let phase = self.session_lock.phase();
        if phase == LockPhase::Unlocked {
            return LockInputRoute::Normal;
        }
        let visible_ui_surfaces: Vec<SurfaceId> = if self.session_lock.ui_failed() {
            Vec::new()
        } else {
            self.lock_ui_indices()
                .into_iter()
                .map(|index| self.components[index].surface_id.clone())
                .filter(|surface_id| self.surface_is_effectively_visible(surface_id))
                .collect()
        };
        let preferred_ui = self
            .keyboard_focus_surface
            .as_ref()
            .filter(|focused| visible_ui_surfaces.iter().any(|id| id == *focused))
            .cloned()
            .or_else(|| visible_ui_surfaces.first().cloned());
        if is_lock_fallback_surface(physical_surface_id) {
            return match preferred_ui {
                Some(surface_id) if keyboard => {
                    self.keyboard_focus_surface = Some(surface_id.clone());
                    LockInputRoute::Redirect(surface_id)
                }
                _ => LockInputRoute::Consumed,
            };
        }
        if visible_ui_surfaces.iter().any(|id| id == physical_surface_id) {
            if keyboard {
                self.keyboard_focus_surface = Some(physical_surface_id.to_string());
            }
            return LockInputRoute::Redirect(physical_surface_id.to_string());
        }
        if keyboard && phase.is_held() {
            return LockInputRoute::Consumed;
        }
        LockInputRoute::Normal
    }

    /// Whether the core fallback, rather than a lock UI, takes typing now.
    pub(in crate::shell) fn lock_fallback_takes_input(&self) -> bool {
        self.session_lock.phase().is_held()
            && (self.session_lock.ui_failed() || self.lock_ui_indices().is_empty())
    }

    /// Typing on a core fallback lock surface.
    pub(in crate::shell) fn lock_fallback_key(&mut self, key: &str) {
        match key {
            "Enter" => {
                let secret = self.session_lock.take_fallback_secret();
                if !secret.is_empty() {
                    self.submit_session_secret(secret);
                }
            }
            "Backspace" => self.session_lock.fallback_secret_mut().pop_char(),
            "Escape" => self.session_lock.fallback_secret_mut().wipe(),
            _ => {}
        }
    }

    pub(in crate::shell) fn lock_fallback_text(&mut self, text: &str) {
        if self.session_lock.phase() != LockPhase::Locked {
            return;
        }
        self.session_lock
            .fallback_secret_mut()
            .push_str(text, LOCK_FALLBACK_MAX_SECRET_BYTES);
    }
}

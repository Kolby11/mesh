//! Typing on the two surfaces that collect a password: the lock screen and
//! the authentication dialog.
//!
//! The shell keeps the typed text and the component sees only its length, so
//! a password never enters a script, the retained tree or a debug snapshot.

use super::super::*;
use super::wayland::RoutedWindowEvent;
use mesh_core_frontend_shell_adapter::SessionSecret;
use mesh_core_wayland::SurfaceRole;
use std::time::Instant;

/// PAM reads at most 512 bytes of an answer, its newline and NUL included.
pub(in crate::shell) const MAX_SECRET_BYTES: usize = 510;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecretOwner {
    SessionLock,
    AuthAgent,
}

/// What has keyboard focus on a protected surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Password,
    PlainText,
    /// A button, or nothing.
    Other,
}

impl Shell {
    /// Take a keyboard event aimed at a protected surface. Returns the event
    /// when the component may have it.
    pub(super) fn intercept_secret_input(
        &mut self,
        index: usize,
        event: RoutedWindowEvent,
    ) -> Option<RoutedWindowEvent> {
        let component = &self.components[index].component;
        let owner = if component.surface_role() == SurfaceRole::Lock {
            SecretOwner::SessionLock
        } else if component.is_auth_prompt() {
            SecretOwner::AuthAgent
        } else {
            return Some(event);
        };
        let focus = match component.text_input_state() {
            Some(state) if state.masked => Focus::Password,
            Some(_) => Focus::PlainText,
            None => Focus::Other,
        };
        match event {
            RoutedWindowEvent::KeyPressed { ref key, .. }
                if key == "Escape"
                    && owner == SecretOwner::AuthAgent
                    && self.auth_agent.is_open() =>
            {
                let _ = self.auth_agent.cancel(Instant::now());
                None
            }
            // A key held since before the dialog appeared approves nothing.
            RoutedWindowEvent::KeyPressed {
                ref key,
                repeat: true,
                ..
            } if owner == SecretOwner::AuthAgent && matches!(key.as_str(), "Enter" | "Space") => {
                None
            }
            _ if focus == Focus::PlainText => Some(event),
            RoutedWindowEvent::KeyPressed {
                ref key,
                ref mods,
                repeat,
                ..
            } => {
                match key.as_str() {
                    "Enter" if focus == Focus::Password => {
                        if !repeat {
                            self.submit_secret(owner);
                        }
                    }
                    "Backspace" => self.edit_secret(owner, |secret| {
                        if mods.ctrl {
                            secret.wipe();
                        } else {
                            secret.pop_char();
                        }
                    }),
                    "Escape" => self.edit_secret(owner, SessionSecret::wipe),
                    "Space" | "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home"
                    | "End"
                        if focus == Focus::Password => {}
                    key if names_no_text(key) => return Some(event),
                    _ => {}
                }
                self.show_secret_lengths();
                None
            }
            RoutedWindowEvent::KeyReleased { ref key } => names_no_text(key).then_some(event),
            RoutedWindowEvent::Char { ch } => {
                self.type_secret(owner, focus, ch.encode_utf8(&mut [0; 4]));
                None
            }
            RoutedWindowEvent::TextInput { text } => {
                let text = SessionSecret::from_string(text);
                self.type_secret_bytes(owner, focus, &text);
                None
            }
            RoutedWindowEvent::TextInputEdit {
                commit, preedit, ..
            } => {
                drop(preedit.map(SessionSecret::from_string));
                if let Some(commit) = commit.map(SessionSecret::from_string) {
                    self.type_secret_bytes(owner, focus, &commit);
                }
                None
            }
            RoutedWindowEvent::TextDelete { .. } => None,
            other => Some(other),
        }
    }

    fn type_secret_bytes(&mut self, owner: SecretOwner, focus: Focus, text: &SessionSecret) {
        if let Ok(text) = std::str::from_utf8(text.as_bytes()) {
            self.type_secret(owner, focus, text);
        }
    }

    fn type_secret(&mut self, owner: SecretOwner, focus: Focus, text: &str) {
        // A focused button takes Space as a press; its text is not typing.
        if (focus == Focus::Other && text == " ") || text.chars().any(char::is_control) {
            return;
        }
        self.edit_secret(owner, |secret| secret.push_str(text, MAX_SECRET_BYTES));
        self.show_secret_lengths();
    }

    /// `edit` runs only while its authority waits for a password.
    fn edit_secret(&mut self, owner: SecretOwner, edit: impl FnOnce(&mut SessionSecret)) {
        let typed = match owner {
            SecretOwner::SessionLock => self.session_lock.typed_mut(),
            SecretOwner::AuthAgent => self.auth_agent.typed_mut(),
        };
        if let Some(typed) = typed {
            edit(typed);
        }
    }

    fn submit_secret(&mut self, owner: SecretOwner) {
        match owner {
            SecretOwner::SessionLock => self.submit_session_password(),
            SecretOwner::AuthAgent => {
                if let Err(refusal) = self.auth_agent.submit(Instant::now()) {
                    tracing::debug!(reason = refusal.as_str(), "password not submitted");
                }
            }
        }
    }

    /// Bring every protected surface's password field up to the length the
    /// core holds. Runs after each edit and once a turn, since submitting,
    /// unlocking or a new request clears the text without an edit.
    pub(in crate::shell) fn show_secret_lengths(&mut self) {
        let lock = self.session_lock.typed().char_count();
        let agent = self.auth_agent.typed().char_count();
        if lock == 0 && agent == 0 && self.secret_lengths_shown.is_empty() {
            return;
        }
        for index in 0..self.components.len() {
            let runtime = &mut self.components[index];
            let length = if runtime.component.surface_role() == SurfaceRole::Lock {
                lock
            } else if runtime.component.is_auth_prompt() {
                agent
            } else {
                continue;
            };
            let shown = self.secret_lengths_shown.get(&runtime.surface_id).copied();
            if runtime.quarantined || shown.unwrap_or(0) == length {
                continue;
            }
            match runtime.component.set_secret_length(length) {
                Ok(None) => {}
                Ok(Some(requests)) => {
                    let surface_id = runtime.surface_id.clone();
                    let origin = runtime.effect_origin();
                    if length == 0 {
                        self.secret_lengths_shown.remove(&surface_id);
                    } else {
                        self.secret_lengths_shown.insert(surface_id, length);
                    }
                    self.enqueue_effects(origin.attribute(requests));
                }
                Err(error) => self.contain_component_failure(index, "callback", &error),
            }
        }
        if lock == 0 && agent == 0 {
            let components = &self.components;
            self.secret_lengths_shown.retain(|surface_id, _| {
                components
                    .iter()
                    .any(|runtime| runtime.surface_id == *surface_id)
            });
        }
    }
}

/// Keys whose name cannot tell what was typed. Every other key is withheld,
/// because names such as `eacute` or `semicolon` spell the character.
fn names_no_text(key: &str) -> bool {
    matches!(
        key,
        "Enter"
            | "Tab"
            | "Escape"
            | "Space"
            | "Backspace"
            | "ArrowLeft"
            | "ArrowRight"
            | "ArrowUp"
            | "ArrowDown"
            | "PageUp"
            | "PageDown"
            | "Home"
            | "End"
            | "Shift_L"
            | "Shift_R"
            | "Control_L"
            | "Control_R"
            | "Alt_L"
            | "Alt_R"
            | "Super_L"
            | "Super_R"
            | "Caps_Lock"
    ) || key.strip_prefix('F').is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

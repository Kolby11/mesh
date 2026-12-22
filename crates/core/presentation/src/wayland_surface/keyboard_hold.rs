//! Keeps the keyboard on an `on_demand` layer surface under sway.
//!
//! Sway up to 1.12 clears the focus of an `on_demand` layer whenever any layer
//! surface on the output maps, unmaps or changes its layer state, including as
//! that surface itself maps. It also has no request that focuses a layer: it
//! honours xdg-activation for toplevels only. An `exclusive` layer keeps its
//! focus, so the surface that should have the keyboard is committed as
//! `exclusive` while it holds it.
//!
//! The result still behaves as `on_demand`. Only a press on the surface or a
//! request by the shell starts a hold. When the user focuses something else,
//! sway moves the focus there and at once gives it back to the exclusive
//! layer, which this client sees as `leave` followed by `enter`. That ends the
//! hold, and the commit back to `on_demand` lets sway focus what the user
//! picked. Compositors that leave focus where it is instead, without the
//! `leave`, would trap the keyboard, so the hold is used under sway only.

use super::backend::WaylandRole;
use super::state::{SURFACE_FOCUS_GRAB_TIMEOUT, State};
use super::*;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Focus was asked for and has not arrived. The deadline starts once the
    /// surface is mapped, because only a mapped surface can be focused.
    Requested {
        deadline: Option<Instant>,
    },
    Focused,
    /// Focus left and has not come back.
    Displaced,
}

#[derive(Debug)]
struct Held {
    surface_id: Arc<str>,
    phase: Phase,
    /// Sway has processed the `exclusive` commit. Until then it can still
    /// drop the focus by itself, so a `leave` says nothing about the user.
    committed: bool,
}

/// The one surface committed as `exclusive` in place of `on_demand`.
#[derive(Debug, Default)]
pub(super) struct KeyboardHold {
    enabled: bool,
    held: Option<Held>,
    generation: u64,
}

/// User data of the `wl_display.sync` that follows the `exclusive` commit.
#[derive(Debug, Clone, Copy)]
pub(super) struct HoldCommitted {
    generation: u64,
}

impl KeyboardHold {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    fn surface_id(&self) -> Option<&Arc<str>> {
        self.held.as_ref().map(|held| &held.surface_id)
    }

    pub(super) fn holds(&self, surface_id: &str) -> bool {
        self.surface_id()
            .is_some_and(|held| held.as_ref() == surface_id)
    }

    /// Returns whether a new hold started.
    fn request(&mut self, surface_id: &str, focused: bool) -> bool {
        if !self.enabled {
            return false;
        }
        let phase = if focused {
            Phase::Focused
        } else {
            Phase::Requested { deadline: None }
        };
        if let Some(held) = &mut self.held
            && held.surface_id.as_ref() == surface_id
        {
            held.phase = phase;
            return false;
        }
        self.generation += 1;
        self.held = Some(Held {
            surface_id: Arc::from(surface_id),
            phase,
            committed: false,
        });
        true
    }

    fn committed(&mut self, generation: u64) {
        if generation == self.generation
            && let Some(held) = &mut self.held
        {
            held.committed = true;
        }
    }

    /// Keyboard focus entered `surface_id`. Returns the surface whose hold
    /// this ends.
    fn entered(&mut self, surface_id: &str) -> Option<Arc<str>> {
        let held = self
            .held
            .as_mut()
            .filter(|held| held.surface_id.as_ref() == surface_id)?;
        if held.phase == Phase::Displaced {
            return self.held.take().map(|held| held.surface_id);
        }
        held.phase = Phase::Focused;
        None
    }

    pub(super) fn left(&mut self, surface_id: &str) {
        if let Some(held) = &mut self.held
            && held.surface_id.as_ref() == surface_id
            && held.phase == Phase::Focused
        {
            held.phase = if held.committed {
                Phase::Displaced
            } else {
                Phase::Requested { deadline: None }
            };
        }
    }

    pub(super) fn forget(&mut self, surface_id: &str) {
        if self.holds(surface_id) {
            self.held = None;
        }
    }

    /// Give up a hold whose focus did not come back, or never came, and return
    /// its surface. Call it when no compositor event is waiting.
    fn settle(&mut self, mapped: impl Fn(&str) -> bool, now: Instant) -> Option<Arc<str>> {
        let held = self.held.as_mut()?;
        let over = match &mut held.phase {
            Phase::Focused => false,
            Phase::Displaced => true,
            Phase::Requested {
                deadline: Some(deadline),
            } => now >= *deadline,
            Phase::Requested { deadline } => {
                if mapped(&held.surface_id) {
                    *deadline = now.checked_add(SURFACE_FOCUS_GRAB_TIMEOUT);
                }
                false
            }
        };
        if over {
            self.held.take().map(|held| held.surface_id)
        } else {
            None
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        match self.held.as_ref()?.phase {
            Phase::Requested { deadline } => deadline,
            Phase::Focused | Phase::Displaced => None,
        }
    }
}

impl State {
    /// Keep the keyboard on `surface_id`, or on the layer that owns it when it
    /// is a popup: sway focuses the layer for both.
    pub(super) fn request_keyboard_hold(&mut self, surface_id: &str) {
        let mut owner = surface_id;
        while let Some(WaylandRole::Popup(role)) = self.surfaces.get(owner).map(|entry| &entry.role)
        {
            owner = &role.parent_id;
        }
        let Some(entry) = self.surfaces.get(owner).filter(|entry| {
            entry.role.as_layer().is_some() && entry.cfg.keyboard_mode == KeyboardMode::OnDemand
        }) else {
            return;
        };
        let owner: Arc<str> = Arc::from(owner);
        let connection = entry.wl_surface().backend().upgrade();
        let focused = self
            .input_seats
            .values()
            .any(|seat| seat.keyboard_focus.as_deref() == Some(owner.as_ref()));
        let previous = self.keyboard_hold.surface_id().cloned();
        if !self.keyboard_hold.request(&owner, focused) {
            return;
        }
        tracing::debug!("[focus] layer_shell: holding the keyboard for surface_id={owner}");
        // The new holder first, so focus passes to it directly instead of
        // through the window behind the shell.
        self.reapply_surface_config(&owner);
        if let Some(backend) = connection {
            let committed = HoldCommitted {
                generation: self.keyboard_hold.generation,
            };
            Connection::from_backend(backend)
                .display()
                .sync(&self.qh, committed);
        }
        if let Some(previous) = previous {
            self.reapply_surface_config(&previous);
        }
    }

    pub(super) fn keyboard_hold_entered(&mut self, surface_id: &str) {
        let ended = self.keyboard_hold.entered(surface_id);
        self.end_keyboard_hold(ended);
    }

    pub(super) fn settle_keyboard_hold(&mut self) -> bool {
        let surfaces = &self.surfaces;
        let ended = self.keyboard_hold.settle(
            |id| {
                surfaces
                    .get(id)
                    .is_some_and(|entry| !entry.outputs.as_slice().is_empty())
            },
            Instant::now(),
        );
        self.end_keyboard_hold(ended)
    }

    fn end_keyboard_hold(&mut self, ended: Option<Arc<str>>) -> bool {
        let Some(surface_id) = ended else {
            return false;
        };
        tracing::debug!("[focus] layer_shell: keyboard hold ended surface_id={surface_id}");
        self.reapply_surface_config(&surface_id);
        true
    }
}

impl Dispatch<wl_callback::WlCallback, HoldCommitted> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        data: &HoldCommitted,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.keyboard_hold.committed(data.generation);
    }
}

/// Whether the process serving this Wayland connection is sway. The socket's
/// peer is asked rather than `SWAYSOCK`, which a nested compositor inherits.
pub(super) fn compositor_is_sway(conn: &Connection) -> bool {
    let backend = conn.backend();
    let Ok(peer) = rustix::net::sockopt::get_socket_peercred(backend.poll_fd()) else {
        return false;
    };
    std::fs::read_to_string(format!("/proc/{}/comm", peer.pid.as_raw_nonzero()))
        .is_ok_and(|name| is_sway_process(name.trim_end()))
}

/// Nix wraps the binary as `.sway-wrapped`.
fn is_sway_process(name: &str) -> bool {
    matches!(name, "sway" | ".sway-wrapped")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(hold: &KeyboardHold) -> Option<&str> {
        hold.surface_id().map(AsRef::as_ref)
    }

    /// A hold on `surface_id` that sway has processed and focused.
    fn focused(surface_id: &str) -> KeyboardHold {
        let mut hold = KeyboardHold::new(true);
        assert!(hold.request(surface_id, false));
        hold.committed(hold.generation);
        assert_eq!(hold.entered(surface_id), None);
        hold
    }

    #[test]
    fn a_requested_surface_is_held_until_the_user_focuses_something_else() {
        let mut hold = focused("settings");
        hold.settle(|_| true, Instant::now() + Duration::from_secs(60));
        assert!(hold.holds("settings"), "a focused surface has no deadline");

        // Sway answers a click on a window by handing the focus straight back.
        hold.left("settings");
        assert_eq!(hold.entered("settings").as_deref(), Some("settings"));
        assert_eq!(held(&hold), None);
    }

    #[test]
    fn focus_that_leaves_for_good_ends_the_hold() {
        let mut hold = focused("widget");
        hold.left("widget");
        let ended = hold.settle(|_| true, Instant::now());
        assert_eq!(ended.as_deref(), Some("widget"));
        assert!(hold.request("widget", true), "a later press holds it again");
    }

    #[test]
    fn focus_sway_drops_before_it_sees_the_exclusive_commit_is_waited_for() {
        let mut hold = KeyboardHold::new(true);
        hold.request("bar", true);
        hold.left("bar");
        assert_eq!(hold.settle(|_| true, Instant::now()), None);
        hold.committed(hold.generation);
        assert_eq!(hold.entered("bar"), None);
        assert!(hold.holds("bar"));
    }

    #[test]
    fn a_commit_answer_for_an_earlier_hold_is_ignored() {
        let mut hold = KeyboardHold::new(true);
        hold.request("bar", true);
        let bar = hold.generation;
        hold.request("settings", true);
        hold.committed(bar);
        hold.left("settings");
        assert_eq!(hold.entered("settings"), None);
        assert!(hold.holds("settings"));
    }

    #[test]
    fn focus_events_of_the_previous_holder_leave_a_request_alone() {
        let mut hold = focused("bar");
        hold.request("settings", false);
        hold.left("bar");
        assert_eq!(hold.entered("bar"), None);
        assert_eq!(held(&hold), Some("settings"));
    }

    #[test]
    fn focus_without_a_press_or_a_request_is_not_held() {
        let mut hold = KeyboardHold::new(true);
        assert_eq!(hold.entered("bar"), None);
        assert_eq!(held(&hold), None);
    }

    #[test]
    fn a_request_expires_only_after_its_surface_mapped() {
        let now = Instant::now();
        let mut hold = KeyboardHold::new(true);
        hold.request("settings", false);
        assert_eq!(hold.settle(|_| false, now + Duration::from_secs(5)), None);
        assert_eq!(hold.deadline(), None, "still loading");

        hold.settle(|_| true, now);
        let deadline = hold.deadline().expect("the wait started");
        assert_eq!(
            hold.settle(|_| true, deadline - Duration::from_millis(1)),
            None
        );
        let ended = hold.settle(|_| true, deadline);
        assert_eq!(ended.as_deref(), Some("settings"), "sway never focused it");
    }

    #[test]
    fn other_compositors_keep_the_requested_mode() {
        let mut hold = KeyboardHold::new(false);
        assert!(!hold.request("settings", false));
        assert_eq!(held(&hold), None);
    }

    #[test]
    fn sway_is_recognized_by_its_process_name() {
        assert!(is_sway_process("sway"));
        assert!(is_sway_process(".sway-wrapped"));
        assert!(!is_sway_process("swaybg"));
        assert!(!is_sway_process("Hyprland"));
    }
}

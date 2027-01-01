//! Tells top-level surfaces that the user interacted outside every MESH
//! surface, so an expanded panel can collapse.
//!
//! A layer surface sees no pointer event beyond its input region. Where the
//! compositor offers `hyprland_focus_grab_v1`, one grab whitelisting the
//! shell's own surfaces reports a press anywhere else as `cleared`; presses on
//! MESH surfaces still arrive as ordinary pointer events. Elsewhere the signal
//! is the keyboard leaving for something that is not a MESH surface.

use super::backend::{SurfaceEntry, WaylandRole};
use super::state::{QueuedInputEvent, SeatId, State};
use super::*;
use crate::OutsideInteraction;
use std::sync::Arc;

/// User data of the outside-dismissal grab.
#[derive(Debug)]
pub(super) struct OutsideDismissalGrab;

/// Which surfaces wait for an outside interaction, and what they were told.
#[derive(Debug, Default)]
pub(super) struct OutsideDismissalWaiters {
    surfaces: Vec<Arc<str>>,
    /// The waiting surfaces were told about an outside press and still wait,
    /// so they declined it. Grabbing again would swallow every later press
    /// meant for a window; only a newly waiting surface restarts the grab.
    reported: bool,
    /// Surface the keyboard left, until it enters another MESH surface or the
    /// shell drains input.
    keyboard_left: Option<Arc<str>>,
}

impl OutsideDismissalWaiters {
    /// Replace the waiting surfaces. Returns whether the set changed.
    pub(super) fn set(&mut self, surfaces: &[&str]) -> bool {
        if self.surfaces.iter().map(AsRef::as_ref).eq(surfaces.iter().copied()) {
            return false;
        }
        if surfaces
            .iter()
            .any(|id| !self.surfaces.iter().any(|known| known.as_ref() == *id))
        {
            self.reported = false;
        }
        self.surfaces = surfaces.iter().map(|id| Arc::from(*id)).collect();
        true
    }

    fn wants_grab(&self) -> bool {
        !self.surfaces.is_empty() && !self.reported
    }

    fn pressed_outside(&mut self) -> Vec<Arc<str>> {
        self.reported = true;
        self.surfaces.clone()
    }

    fn keyboard_left(&mut self, surface_id: &str) {
        self.keyboard_left = self
            .surfaces
            .iter()
            .find(|waiting| waiting.as_ref() == surface_id)
            .cloned();
    }

    pub(super) fn keyboard_entered(&mut self) {
        self.keyboard_left = None;
    }

    fn take_keyboard_left(&mut self) -> Option<Arc<str>> {
        self.keyboard_left.take()
    }
}

/// A pointer press that takes keyboard focus only once the dispatched events
/// have shown that it was meant for the shell.
///
/// Under a grab, Hyprland sends a press outside the whitelist to the grabbed
/// surface first, at whatever position the pointer entered it, and `cleared`
/// right after. Asking for focus in between would take the keyboard from the
/// window the user pressed, which Hyprland still counts as focused and so does
/// not focus again on later presses.
#[derive(Debug)]
pub(super) struct HeldPress {
    seat_id: SeatId,
    surface_id: Arc<str>,
    event: PointerEvent,
    /// Length of the input queue before the press joined it.
    queued_from: usize,
}

/// Take the button events queued for `surface_id` since `from` out of `events`.
fn drop_button_events(events: &mut Vec<QueuedInputEvent>, from: usize, surface_id: &str) {
    let mut index = 0;
    events.retain(|queued| {
        let since_press = index >= from;
        index += 1;
        let on_surface = match &queued.event {
            DevWindowEvent::PointerButton { surface_id: id, .. }
            | DevWindowEvent::PointerButtonWithIdentity { surface_id: id, .. } => {
                id.as_ref() == surface_id
            }
            _ => false,
        };
        !(since_press && on_surface)
    });
}

/// Whether a press on this surface should pass through the grab. A `none`
/// layer such as a wallpaper is left out: when a whitelisted surface goes
/// away, Hyprland hands the keyboard to any other one under the pointer.
fn passes_grab(entry: &SurfaceEntry) -> bool {
    matches!(entry.role, WaylandRole::Popup(_)) || entry.cfg.keyboard_mode != KeyboardMode::None
}

impl State {
    pub(super) fn set_outside_dismissal_surfaces(&mut self, surfaces: &[&str]) {
        if self.outside_dismissal.set(surfaces) && surfaces.is_empty() {
            self.end_outside_dismissal_grab();
        }
    }

    /// Start the grab when a surface waits for an outside press and no other
    /// MESH grab is active; Hyprland keeps one grab per seat, so the popup and
    /// keyboard-focus grabs replace this one while they last.
    pub(super) fn sync_outside_dismissal_grab(&mut self) {
        if self.outside_dismissal_grab.is_some() || !self.outside_dismissal.wants_grab() {
            return;
        }
        let Some(manager) = self.focus_grab_manager.as_ref() else {
            return;
        };
        let other_grab = self
            .input_seats
            .values()
            .any(|seat| seat.focus_grab_surface_id.is_some())
            || self.surfaces.values().any(|entry| {
                matches!(&entry.role, WaylandRole::Popup(role) if role.focus_grab.is_some())
            });
        if other_grab {
            return;
        }
        let Some((owner_id, owner)) = self
            .outside_dismissal
            .surfaces
            .iter()
            .rev()
            .filter_map(|id| self.surfaces.get_key_value(id.as_ref()))
            .find(|(_, entry)| passes_grab(entry))
        else {
            return;
        };
        tracing::debug!("[focus] layer_shell: grabbing outside presses for surface_id={owner_id}");
        let grab = manager.create_grab(&self.qh, OutsideDismissalGrab);
        // Hyprland focuses the first committed surface, so the waiting one
        // goes in alone before the rest of the shell joins it.
        grab.add_surface(owner.wl_surface());
        grab.commit();
        let mut widened = false;
        for (id, entry) in &self.surfaces {
            if id != owner_id && passes_grab(entry) {
                grab.add_surface(entry.wl_surface());
                widened = true;
            }
        }
        if widened {
            grab.commit();
        }
        self.outside_dismissal_grab = Some(grab);
    }

    /// Let presses reach a surface created while the grab is active.
    pub(super) fn admit_to_outside_dismissal_grab(&self, surface_id: &str) {
        if let Some(grab) = &self.outside_dismissal_grab
            && let Some(entry) = self.surfaces.get(surface_id)
            && passes_grab(entry)
        {
            grab.add_surface(entry.wl_surface());
            grab.commit();
        }
    }

    /// Hold a press until [`Self::settle_held_press`]. Call it before queueing
    /// the press.
    pub(super) fn hold_press(
        &mut self,
        seat_id: &SeatId,
        surface_id: &Arc<str>,
        event: &PointerEvent,
    ) {
        self.held_press = Some(HeldPress {
            seat_id: seat_id.clone(),
            surface_id: surface_id.clone(),
            event: event.clone(),
            queued_from: self.events.len(),
        });
    }

    /// Give a held primary press the keyboard, now that no `cleared` followed
    /// it. Returns whether there was one.
    pub(super) fn settle_held_press(&mut self) -> bool {
        let Some(press) = self.held_press.take() else {
            return false;
        };
        let PointerEventKind::Press { button, .. } = press.event.kind else {
            return false;
        };
        if button != crate::PRIMARY_POINTER_BUTTON {
            return false;
        }
        self.request_surface_focus(&press.seat_id, &press.surface_id, &press.event);
        true
    }

    /// Forget a held press that cleared a grab, so the grabbed surface neither
    /// takes focus nor reacts to it.
    pub(super) fn drop_held_press(&mut self) {
        if let Some(press) = self.held_press.take() {
            drop_button_events(&mut self.events, press.queued_from, &press.surface_id);
        }
    }

    /// Drop the grab without reporting a press. Call it after committing a
    /// grab that replaces this one: destroying the object discards the
    /// `cleared` the replacement causes.
    pub(super) fn end_outside_dismissal_grab(&mut self) {
        if let Some(grab) = self.outside_dismissal_grab.take() {
            grab.destroy();
        }
    }

    pub(super) fn note_keyboard_left(&mut self, surface_id: &str) {
        if self.focus_grab_manager.is_some() {
            return;
        }
        // Focus on a popup counts as focus on the surface that opened it.
        let mut owner = surface_id;
        while let Some(WaylandRole::Popup(role)) =
            self.surfaces.get(owner).map(|entry| &entry.role)
        {
            owner = &role.parent_id;
        }
        self.outside_dismissal.keyboard_left(owner);
    }

    pub(super) fn queue_keyboard_left_dismissal(&mut self) {
        if let Some(surface_id) = self.outside_dismissal.take_keyboard_left() {
            self.queue_outside_interaction(surface_id, OutsideInteraction::FocusLeft);
        }
    }

    fn queue_outside_interaction(
        &mut self,
        surface_id: Arc<str>,
        interaction: OutsideInteraction,
    ) {
        self.events.push(super::state::QueuedInputEvent {
            seat_id: None,
            event: DevWindowEvent::OutsideInteraction {
                surface_id,
                interaction,
            },
        });
    }
}

impl Dispatch<HyprlandFocusGrabV1, OutsideDismissalGrab, State> for State {
    fn event(
        state: &mut State,
        grab: &HyprlandFocusGrabV1,
        event: hyprland_focus_grab_v1::Event,
        _: &OutsideDismissalGrab,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let hyprland_focus_grab_v1::Event::Cleared = event else {
            return;
        };
        if state.outside_dismissal_grab.as_ref() != Some(grab) {
            return;
        }
        tracing::debug!("[focus] layer_shell: press outside every MESH surface");
        state.end_outside_dismissal_grab();
        state.drop_held_press();
        for surface_id in state.outside_dismissal.pressed_outside() {
            state.queue_outside_interaction(surface_id, OutsideInteraction::Press);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(surfaces: &[Arc<str>]) -> Vec<&str> {
        surfaces.iter().map(AsRef::as_ref).collect()
    }

    #[test]
    fn a_declined_press_does_not_grab_again_until_another_surface_waits() {
        let mut waiters = OutsideDismissalWaiters::default();
        assert!(!waiters.wants_grab());
        assert!(waiters.set(&["island", "drawer"]));
        assert!(waiters.wants_grab());

        assert_eq!(names(&waiters.pressed_outside()), ["island", "drawer"]);
        assert!(!waiters.wants_grab(), "the surfaces have not answered yet");
        assert!(waiters.set(&["island"]), "the drawer closed");
        assert!(!waiters.wants_grab(), "the island declined the press");

        waiters.set(&[]);
        waiters.set(&["island"]);
        assert!(waiters.wants_grab(), "it was opened again");
    }

    #[test]
    fn a_press_that_cleared_the_grab_leaves_the_queue() {
        let button = |surface_id: &str, pressed| QueuedInputEvent {
            seat_id: None,
            event: DevWindowEvent::PointerButton {
                surface_id: Arc::from(surface_id),
                x: 0.0,
                y: 0.0,
                button: crate::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        };
        let mut events = vec![
            button("island", false),
            button("island", true),
            button("bar", false),
            QueuedInputEvent {
                seat_id: None,
                event: DevWindowEvent::PointerLeave {
                    surface_id: Arc::from("island"),
                },
            },
            button("island", false),
        ];

        drop_button_events(&mut events, 1, "island");

        let kept = events
            .iter()
            .map(|queued| match &queued.event {
                DevWindowEvent::PointerButton { surface_id, .. } => surface_id.as_ref(),
                _ => "leave",
            })
            .collect::<Vec<_>>();
        assert_eq!(kept, ["island", "bar", "leave"]);
    }

    #[test]
    fn unchanged_waiters_report_no_change() {
        let mut waiters = OutsideDismissalWaiters::default();
        assert!(!waiters.set(&[]));
        assert!(waiters.set(&["island"]));
        assert!(!waiters.set(&["island"]));
    }

    #[test]
    fn keyboard_leaving_counts_only_when_no_mesh_surface_receives_it() {
        let mut waiters = OutsideDismissalWaiters::default();
        waiters.set(&["island"]);

        waiters.keyboard_left("bar");
        assert_eq!(waiters.take_keyboard_left(), None, "the bar does not wait");

        waiters.keyboard_left("island");
        waiters.keyboard_entered();
        assert_eq!(waiters.take_keyboard_left(), None, "focus stayed in the shell");

        waiters.keyboard_left("island");
        assert_eq!(waiters.take_keyboard_left().as_deref(), Some("island"));
        assert_eq!(waiters.take_keyboard_left(), None, "reported once");
    }
}

use super::backend::{BlurProtocols, SurfaceEntry, WaylandRole, apply_config};
use super::*;
use crate::NegotiatedCapabilities;
use crate::TextInputState;
use std::sync::Arc;

const MAX_REPEAT_EVENTS_PER_POLL: usize = 64;
pub(super) const SURFACE_FOCUS_GRAB_TIMEOUT: Duration = Duration::from_millis(750);

#[derive(Clone, Copy)]
pub(super) enum GestureKind {
    Swipe,
    Pinch,
    Hold,
}

/// The keys held on a keyboard, with the name each was pressed under. A release
/// carries the keysym of the modifiers held at that moment, so a key pressed as
/// `A` is released as `a` once Shift is up; the raw code is what identifies it.
#[derive(Default)]
pub(super) struct HeldKeys(HashMap<u32, String>);

impl HeldKeys {
    pub(super) fn press(&mut self, raw_code: u32, name: &str) {
        self.0.insert(raw_code, name.to_string());
    }

    pub(super) fn release(&mut self, raw_code: u32) -> Option<String> {
        self.0.remove(&raw_code)
    }
}

pub(super) struct KeyboardRepeatState {
    pub(super) surface_id: Arc<str>,
    pub(super) raw_code: u32,
    pub(super) key: String,
    pub(super) mods: KeyMods,
    pub(super) text: Option<Arc<str>>,
    pub(super) next_at: Instant,
    pub(super) interval: Duration,
}

pub(super) type SeatId = ObjectId;

pub(super) struct QueuedInputEvent {
    pub(super) seat_id: Option<SeatId>,
    pub(super) event: DevWindowEvent,
}

#[derive(Debug, Default)]
pub(super) struct PendingTextInput {
    /// `Some(None)` represents the protocol's nullable empty preedit, while
    /// `None` means no preedit event was received in this done group.
    pub(super) preedit: Option<Option<Arc<str>>>,
    pub(super) preedit_cursor_begin: i32,
    pub(super) preedit_cursor_end: i32,
    pub(super) commit: Option<Arc<str>>,
    pub(super) before_bytes: usize,
    pub(super) after_bytes: usize,
    /// The last delivered edit left a composition on screen.
    pub(super) preedit_shown: bool,
}

/// What a seat's text-input object must be told to match the shell's state.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TextInputUpdate<'a> {
    Unchanged,
    Publish(&'a TextInputState),
    Disable,
}

/// Compare the shell's publication with what a seat last applied. A masked
/// input counts as no input: disabling is the only form of "do not learn this"
/// that does not depend on the input method honouring a content type.
pub(super) fn text_input_update<'a>(
    entered_surface: Option<&str>,
    applied: Option<&TextInputState>,
    published: Option<&'a (Arc<str>, TextInputState)>,
) -> TextInputUpdate<'a> {
    let active = published
        .filter(|(surface_id, state)| {
            entered_surface == Some(surface_id.as_ref()) && !state.masked
        })
        .map(|(_, state)| state);
    match active {
        Some(state) if applied == Some(state) => TextInputUpdate::Unchanged,
        Some(state) => TextInputUpdate::Publish(state),
        None if applied.is_some() => TextInputUpdate::Disable,
        None => TextInputUpdate::Unchanged,
    }
}

/// Remove text-input-v3 ownership for a surface before its compositor
/// identity disappears. A `done` callback may arrive after surface teardown,
/// so retaining either the entered surface or its pending transaction would
/// allow stale text to be routed to a later surface with the same id.
pub(super) fn clear_text_input_for_surface(
    surface_id: &str,
    text_input_surface: &mut Option<Arc<str>>,
    text_input_pending: &mut PendingTextInput,
    text_input_enabled: &mut bool,
    text_input_state_applied: &mut Option<TextInputState>,
) {
    if text_input_surface.as_deref() != Some(surface_id) {
        return;
    }
    *text_input_surface = None;
    *text_input_pending = PendingTextInput::default();
    *text_input_enabled = false;
    *text_input_state_applied = None;
}

/// Drop the shell's retained surrounding-text publication when its compositor
/// surface identity disappears. The next focused-input sync must publish a
/// fresh snapshot for the replacement object instead of replaying state for a
/// destroyed surface id.
pub(super) fn clear_text_input_state_for_surface(
    surface_id: &str,
    text_input_state: &mut Option<(Arc<str>, TextInputState)>,
) {
    if text_input_state
        .as_ref()
        .is_some_and(|(active_surface_id, _)| active_surface_id.as_ref() == surface_id)
    {
        *text_input_state = None;
    }
}

impl PendingTextInput {
    pub(super) fn is_empty(&self) -> bool {
        self.preedit.is_none()
            && self.commit.is_none()
            && self.before_bytes == 0
            && self.after_bytes == 0
    }

    /// A done group without a preedit event removes the one on screen.
    pub(super) fn take_edit(&mut self, surface_id: Arc<str>) -> Option<DevWindowEvent> {
        if self.is_empty() && !self.preedit_shown {
            return None;
        }
        let shown = matches!(&self.preedit, Some(Some(text)) if !text.is_empty());
        let was_shown = std::mem::replace(&mut self.preedit_shown, shown);
        Some(DevWindowEvent::TextInputEdit {
            surface_id,
            preedit_present: self.preedit.is_some() || was_shown,
            preedit: self.preedit.take().flatten(),
            preedit_cursor_begin: self.preedit_cursor_begin,
            preedit_cursor_end: self.preedit_cursor_end,
            commit: self.commit.take(),
            before_bytes: std::mem::take(&mut self.before_bytes),
            after_bytes: std::mem::take(&mut self.after_bytes),
        })
    }

    /// Drop an unfinished group and return the edit that takes a visible
    /// composition off the screen.
    pub(super) fn cancel(&mut self, surface_id: Arc<str>) -> Option<DevWindowEvent> {
        *self = Self {
            preedit_shown: self.preedit_shown,
            ..Self::default()
        };
        self.take_edit(surface_id)
    }
}

/// User data attached to one `wl_surface.frame` request. The callback object
/// only carries this value back to the client, so it must identify both the
/// live compositor object and the particular frame request. A callback from a
/// timed-out older frame or a replaced object must never release a newer
/// pacing gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FrameCallbackData {
    pub(super) surface_id: Arc<str>,
    pub(super) object_generation: u64,
    pub(super) frame_generation: u64,
    pub(super) buffer_generation: u64,
}

/// How long every seat must go without input before the session counts as
/// idle and decorative animation pauses.
pub(super) const SESSION_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Upper bound on undrained presentation samples; the oldest is dropped first.
pub(super) const MAX_PRESENTATION_SAMPLES: usize = 256;

/// User data of one `wp_presentation_feedback`, created when the commit that
/// it describes is issued.
#[derive(Debug, Clone)]
pub(super) struct PresentationFeedbackData {
    pub(super) surface_id: Arc<str>,
    pub(super) committed_at: Instant,
    pub(super) submitted_at: Instant,
    pub(super) origins: crate::PresentationOrigins,
}

/// Outcome of one committed buffer as reported by the compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentationSample {
    pub surface_id: Arc<str>,
    /// When the CPU or GPU frame was handed to presentation.
    pub submitted_at: Instant,
    /// Dispatch metadata captured at submission, before asynchronous work.
    pub origins: crate::PresentationOrigins,
    /// When `wl_surface.commit` was issued.
    pub committed_at: Instant,
    /// Compositor clock identifier and absolute display timestamp, when available.
    pub presentation_timestamp: Option<(u32, std::time::Duration)>,
    /// Display time converted to the local monotonic clock, when comparable.
    pub presented_at: Option<Instant>,
    /// Time from `wl_surface.commit` to the compositor's verdict event.
    pub commit_to_event: std::time::Duration,
    /// Output refresh interval in nanoseconds; zero when unknown or discarded.
    pub refresh_nanos: u32,
    /// The content update was never shown.
    pub discarded: bool,
}

/// The layouts of a seat's XKB keymap and the one in effect.
#[derive(Debug, Default)]
pub(super) struct KeyboardLayouts {
    names: Vec<String>,
    active: u32,
}

impl KeyboardLayouts {
    pub(super) fn set_keymap(&mut self, keymap: String) {
        use xkbcommon::xkb;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        self.names = xkb::Keymap::new_from_string(
            &context,
            keymap,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .map(|keymap| {
            // `Keymap::layouts` dereferences null for a layout without a name,
            // which virtual keyboards send.
            (0..keymap.num_layouts())
                .map(|index| keymap.layout_get_name(index).to_owned())
                .collect()
        })
        .unwrap_or_default();
    }

    pub(super) fn set_active(&mut self, layout: u32) {
        self.active = layout;
    }

    /// The active layout's XKB name, such as `English (US)`.
    pub(super) fn active_name(&self) -> Option<&str> {
        self.names
            .get(usize::try_from(self.active).ok()?)
            .map(String::as_str)
            .filter(|name| !name.is_empty())
    }
}

pub(super) struct SeatInputState {
    pub(super) seat: wl_seat::WlSeat,
    pub(super) pointer: Option<ThemedPointer>,
    pub(super) gesture_swipe: Option<ZwpPointerGestureSwipeV1>,
    pub(super) gesture_pinch: Option<ZwpPointerGesturePinchV1>,
    pub(super) gesture_hold: Option<ZwpPointerGestureHoldV1>,
    pub(super) touch: Option<wl_touch::WlTouch>,
    pub(super) touch_surfaces: HashMap<i32, Arc<str>>,
    pub(super) gesture_surface: Option<Arc<str>>,
    pub(super) gesture_kind: Option<GestureKind>,
    pub(super) keyboard: Option<wl_keyboard::WlKeyboard>,
    pub(super) pointer_focus: Option<Arc<str>>,
    pub(super) keyboard_focus: Option<Arc<str>>,
    pub(super) keyboard_mods: Modifiers,
    pub(super) keyboard_layouts: KeyboardLayouts,
    pub(super) keyboard_repeat_info: RepeatInfo,
    pub(super) keyboard_repeat: Option<KeyboardRepeatState>,
    pub(super) held_keys: HeldKeys,
    pub(super) text_input: Option<ZwpTextInputV3>,
    pub(super) text_input_surface: Option<Arc<str>>,
    pub(super) text_input_enabled: bool,
    pub(super) text_input_state_applied: Option<TextInputState>,
    pub(super) text_input_pending: PendingTextInput,
    pub(super) focus_grab: Option<HyprlandFocusGrabV1>,
    pub(super) focus_grab_surface_id: Option<Arc<str>>,
    pub(super) focus_grab_requested_at: Option<Instant>,
}

impl SeatInputState {
    pub(super) fn new(seat: wl_seat::WlSeat) -> Self {
        Self {
            seat,
            pointer: None,
            gesture_swipe: None,
            gesture_pinch: None,
            gesture_hold: None,
            touch: None,
            touch_surfaces: HashMap::new(),
            gesture_surface: None,
            gesture_kind: None,
            keyboard: None,
            pointer_focus: None,
            keyboard_focus: None,
            keyboard_mods: Modifiers::default(),
            keyboard_layouts: KeyboardLayouts::default(),
            keyboard_repeat_info: RepeatInfo::Disable,
            keyboard_repeat: None,
            held_keys: HeldKeys::default(),
            text_input: None,
            text_input_surface: None,
            text_input_enabled: false,
            text_input_state_applied: None,
            text_input_pending: PendingTextInput::default(),
            focus_grab: None,
            focus_grab_surface_id: None,
            focus_grab_requested_at: None,
        }
    }
}

impl KeyboardRepeatState {
    fn push_due_events(&mut self, now: Instant, events: &mut Vec<DevWindowEvent>) {
        let mut emitted = 0;
        while self.next_at <= now && emitted < MAX_REPEAT_EVENTS_PER_POLL {
            events.push(DevWindowEvent::Key {
                surface_id: self.surface_id.clone(),
                event: DevWindowKeyEvent::Repeated(self.key.clone(), self.mods.clone()),
            });
            if let Some(text) = self.text.as_ref() {
                events.push(DevWindowEvent::TextInput {
                    surface_id: self.surface_id.clone(),
                    text: text.clone(),
                });
            }
            self.next_at += self.interval;
            emitted += 1;
        }
    }
}

pub(super) struct State {
    pub(super) transfers: transfer::Transfers,
    pub(super) registry_state: RegistryState,
    pub(super) output_state: OutputState,
    /// Logical sizes read from `output_state`, whose `info` copies the whole
    /// output description; cleared by every output event.
    pub(super) output_sizes: std::sync::Mutex<
        std::collections::HashMap<wayland_client::backend::ObjectId, Option<(u32, u32)>>,
    >,
    /// Advanced by every output event, so the shell re-resolves placement
    /// only when outputs appear, disappear or change.
    pub(super) outputs_revision: u64,
    /// Connector of the output the pointer or keyboard focus last entered.
    pub(super) input_output: Option<String>,
    pub(super) compositor_state: CompositorState,
    pub(super) shm: Shm,
    pub(super) layer_shell: LayerShell,
    pub(super) negotiated_capabilities: NegotiatedCapabilities,
    pub(super) activation_state: Option<ActivationState>,
    pub(super) focus_grab_manager: Option<HyprlandFocusGrabManagerV1>,
    pub(super) viewporter: Option<WpViewporter>,
    pub(super) presentation: Option<WpPresentation>,
    pub(super) presentation_clock: Option<u32>,
    pub(super) idle_notifier: Option<ExtIdleNotifierV1>,
    pub(super) idle_inhibit_manager: Option<ZwpIdleInhibitManagerV1>,
    pub(super) idle_inhibition_enabled: bool,
    pub(super) inhibition_checks: HashMap<SeatId, ExtIdleNotificationV1>,
    pub(super) last_inhibition_retry: Option<Instant>,
    /// One notification per seat, with whether that seat is idle.
    pub(super) idle_notifications: HashMap<SeatId, (ExtIdleNotificationV1, bool)>,
    /// The last value handed to the shell by `take_session_idle_change`.
    pub(super) reported_session_idle: bool,
    pub(super) presentation_samples: std::collections::VecDeque<PresentationSample>,
    pub(super) fractional_scale_manager: Option<WpFractionalScaleManagerV1>,
    pub(super) blur_protocols: BlurProtocols,
    pub(super) seat_state: SeatState,
    /// Most recently announced seat, used for legacy activation requests and
    /// retained only as a selection hint. Ownership itself lives in
    /// `input_seats`.
    pub(super) activation_seat: Option<SeatId>,
    pub(super) qh: QueueHandle<State>,
    pub(super) pool: Option<SlotPool>,
    #[cfg(feature = "gpu")]
    pub(super) dmabuf: super::backend::DmabufProtocol,
    pub(super) surfaces: HashMap<String, SurfaceEntry>,
    pub(super) surface_ids_by_wl_id: HashMap<ObjectId, Arc<str>>,
    pub(super) session_lock: super::session_lock::SessionLockRuntime,
    /// Next unique identity for a compositor surface role. Values are never
    /// reused after a failed create or a successful replacement, so a late
    /// callback cannot be mistaken for the new role under the same surface id.
    pub(super) next_object_generation: u64,
    /// The cursor shown over MESH surfaces, restored on each pointer enter.
    pub(super) pointer_cursor: CursorIcon,
    /// `zwp_pointer_gestures_v1` global, bound when the compositor advertises
    /// it. `None` on compositors without the protocol — gesture events simply
    /// never fire, matching the graceful-degradation pattern used for the
    /// other optional globals (`blur_protocols`, `focus_grab_manager`, etc).
    pub(super) pointer_gestures: Option<ZwpPointerGesturesV1>,
    /// Optional text-input-v3 manager. One text-input object is created for
    /// every seat so compositor focus and IME transactions remain seat-local.
    pub(super) text_input_manager: Option<ZwpTextInputManagerV3>,
    pub(super) text_input_seats: HashMap<ObjectId, SeatId>,
    /// The shell's latest surrounding-text publication. It is replayed when
    /// a compositor sends a text-input enter after the focused input changes.
    pub(super) text_input_state: Option<(Arc<str>, TextInputState)>,
    /// All input ownership and protocol handles are partitioned by the
    /// originating `wl_seat`. The order vector makes repeat/cancellation
    /// processing deterministic while the queued event carries its owner so a
    /// capability teardown cannot discard another seat's event.
    pub(super) input_seats: HashMap<SeatId, SeatInputState>,
    pub(super) input_seat_order: Vec<SeatId>,
    pub(super) pointer_seats: HashMap<ObjectId, SeatId>,
    pub(super) keyboard_seats: HashMap<ObjectId, SeatId>,
    pub(super) touch_seats: HashMap<ObjectId, SeatId>,
    pub(super) swipe_seats: HashMap<ObjectId, SeatId>,
    pub(super) pinch_seats: HashMap<ObjectId, SeatId>,
    pub(super) hold_seats: HashMap<ObjectId, SeatId>,
    pub(super) focus_grab_seats: HashMap<ObjectId, SeatId>,
    pub(super) keyboard_hold: super::keyboard_hold::KeyboardHold,
    pub(super) outside_dismissal: super::outside_dismissal::OutsideDismissalWaiters,
    pub(super) outside_dismissal_grab: Option<HyprlandFocusGrabV1>,
    pub(super) held_press: Option<super::outside_dismissal::HeldPress>,
    /// Surfaces asked to take keyboard focus before their compositor object
    /// existed; the request runs when the surface is installed.
    pub(super) pending_keyboard_focus: std::collections::HashSet<String>,
    pub(super) events: Vec<QueuedInputEvent>,
    /// `xdg_shell` (`xdg_wm_base`) global, bound when available. Required to
    /// create `xdg_positioner`/`xdg_popup` objects for promoted `<popover>`s.
    pub(super) xdg_shell: Option<XdgShell>,
    /// Lifecycle transitions for popups the compositor dismissed (e.g.
    /// outside-click or parent destruction) and surfaces it closed. Entries are
    /// removed from `surfaces` before an event is exposed.
    pub(super) lifecycle_events: Vec<SurfaceLifecycleEvent>,
    /// `surface_id`s of windows whose close button (or compositor close
    /// binding) was activated. Drained by the shell, which decides what closing
    /// means; unlike `dismissed_popups` the surface is *not* removed here,
    /// because xdg-shell's close is a request the client may decline.
    pub(super) close_requests: Vec<String>,
    /// Once set, the Wayland connection cannot recover in this backend. The
    /// first connection failure tears down every retained object and publishes
    /// one `Lost` event per surface; later failures are idempotent.
    pub(super) connection_lost: Option<String>,
}

impl State {
    /// Ask to be told when `seat` has had no input for
    /// [`SESSION_IDLE_TIMEOUT`]. From version 2 the notification ignores idle
    /// inhibitors, so a playing video does not keep the session active.
    pub(super) fn ensure_idle_notification_for_seat(&mut self, seat: &wl_seat::WlSeat) {
        let seat_id = seat.id();
        let Some(notifier) = self.idle_notifier.as_ref() else {
            return;
        };
        if self.idle_notifications.contains_key(&seat_id) {
            return;
        }
        let timeout = SESSION_IDLE_TIMEOUT.as_millis() as u32;
        let notification = if notifier.version() >= 2 {
            notifier.get_input_idle_notification(timeout, seat, &self.qh, seat_id.clone())
        } else {
            notifier.get_idle_notification(timeout, seat, &self.qh, seat_id.clone())
        };
        self.idle_notifications.insert(seat_id, (notification, false));
        self.ensure_inhibition_check(seat);
    }

    pub(super) fn drop_idle_notification_for_seat(&mut self, seat_id: &SeatId) {
        if let Some(check) = self.inhibition_checks.remove(seat_id) {
            check.destroy();
        }
        if let Some((notification, _)) = self.idle_notifications.remove(seat_id) {
            notification.destroy();
        }
    }

    /// Whether every seat has been idle for [`SESSION_IDLE_TIMEOUT`]. Never
    /// true without `ext_idle_notifier_v1` or without a seat.
    pub(super) fn session_idle(&self) -> bool {
        !self.idle_notifications.is_empty()
            && self.idle_notifications.values().all(|(_, idle)| *idle)
    }

    pub(super) fn ensure_text_input_for_seat(&mut self, seat: &wl_seat::WlSeat) {
        let seat_id = seat.id();
        let Some(manager) = self.text_input_manager.as_ref() else {
            return;
        };
        if self
            .input_seats
            .get(&seat_id)
            .is_some_and(|input| input.text_input.is_some())
        {
            return;
        }
        let text_input = manager.get_text_input(seat, &self.qh, ());
        self.text_input_seats
            .insert(text_input.id(), seat_id.clone());
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.text_input = Some(text_input);
        }
        tracing::debug!(seat_id = ?seat_id, "layer_shell: text-input-v3 object acquired");
    }

    pub(super) fn apply_text_input_state(&mut self, seat_id: &SeatId) {
        let Some(input) = self.input_seats.get_mut(seat_id) else {
            return;
        };
        let Some(text_input) = input.text_input.as_ref() else {
            return;
        };
        match text_input_update(
            input.text_input_surface.as_deref(),
            input
                .text_input_state_applied
                .as_ref()
                .filter(|_| input.text_input_enabled),
            self.text_input_state.as_ref(),
        ) {
            TextInputUpdate::Unchanged => {}
            TextInputUpdate::Publish(state) => {
                if !input.text_input_enabled {
                    text_input.enable();
                }
                text_input.set_surrounding_text(
                    state.surrounding_text.clone(),
                    state.cursor as i32,
                    state.anchor as i32,
                );
                if let Some(caret) = state.caret {
                    text_input.set_cursor_rectangle(caret.x, caret.y, caret.width, caret.height);
                }
                text_input.commit();
                input.text_input_enabled = true;
                input.text_input_state_applied = Some(state.clone());
            }
            TextInputUpdate::Disable => {
                text_input.disable();
                text_input.commit();
                input.text_input_enabled = false;
                input.text_input_state_applied = None;
                let cleared = input
                    .text_input_surface
                    .clone()
                    .and_then(|surface_id| input.text_input_pending.cancel(surface_id));
                if let Some(cleared) = cleared {
                    self.queue_event(seat_id, cleared);
                }
            }
        }
    }

    pub(super) fn reserve_object_generation(&mut self) -> Result<u64, PresentationError> {
        let generation = self.next_object_generation;
        self.next_object_generation = generation.checked_add(1).ok_or_else(|| {
            PresentationError::SurfaceCreate("surface object generation exhausted".into())
        })?;
        Ok(generation)
    }

    pub(super) fn complete_frame_callback(&mut self, callback: &FrameCallbackData) {
        let Some(entry) = self.surfaces.get_mut(callback.surface_id.as_ref()) else {
            return;
        };
        if entry.complete_frame_callback(callback) {
            tracing::trace!(
                surface_id = callback.surface_id.as_ref(),
                object_generation = callback.object_generation,
                frame_generation = callback.frame_generation,
                buffer_generation = callback.buffer_generation,
                "layer_shell: accepted frame callback"
            );
        } else {
            tracing::debug!(
                surface_id = callback.surface_id.as_ref(),
                object_generation = callback.object_generation,
                frame_generation = callback.frame_generation,
                buffer_generation = callback.buffer_generation,
                "layer_shell: ignored stale frame callback"
            );
        }
    }

    pub(super) fn seat_id_for_pointer(
        &mut self,
        pointer: &wl_pointer::WlPointer,
    ) -> Option<SeatId> {
        let pointer_id = pointer.id();
        if let Some(seat_id) = self.pointer_seats.get(&pointer_id).cloned()
            && self
                .input_seats
                .get(&seat_id)
                .and_then(|input| input.pointer.as_ref())
                .is_some_and(|tracked| tracked.pointer() == pointer)
        {
            return Some(seat_id);
        }

        // The index is normally populated with the same proxy before any
        // compositor event can arrive. Keep a proxy-comparison recovery path
        // anyway: capability teardown/recreation and a queued callback can
        // leave the object-id index briefly out of sync, and silently dropping
        // the frame makes every hover and tooltip appear broken.
        let recovered = self.input_seats.iter().find_map(|(seat_id, input)| {
            input
                .pointer
                .as_ref()
                .filter(|tracked| tracked.pointer() == pointer)
                .map(|_| seat_id.clone())
        });
        if let Some(seat_id) = recovered.as_ref() {
            self.pointer_seats.insert(pointer_id, seat_id.clone());
            tracing::debug!(
                "[hover] layer_shell: recovered wl_pointer mapping by proxy comparison seat_id={:?}",
                seat_id
            );
        }
        recovered
    }

    pub(super) fn seat_id_for_keyboard(
        &self,
        keyboard: &wl_keyboard::WlKeyboard,
    ) -> Option<SeatId> {
        self.keyboard_seats.get(&keyboard.id()).cloned()
    }

    pub(super) fn seat_id_for_touch(&self, touch: &wl_touch::WlTouch) -> Option<SeatId> {
        self.touch_seats.get(&touch.id()).cloned()
    }

    pub(super) fn seat_id_for_swipe(&self, gesture: &ZwpPointerGestureSwipeV1) -> Option<SeatId> {
        self.swipe_seats.get(&gesture.id()).cloned()
    }

    pub(super) fn seat_id_for_pinch(&self, gesture: &ZwpPointerGesturePinchV1) -> Option<SeatId> {
        self.pinch_seats.get(&gesture.id()).cloned()
    }

    pub(super) fn seat_id_for_hold(&self, gesture: &ZwpPointerGestureHoldV1) -> Option<SeatId> {
        self.hold_seats.get(&gesture.id()).cloned()
    }

    pub(super) fn seat_id_for_focus_grab(&self, grab: &HyprlandFocusGrabV1) -> Option<SeatId> {
        self.focus_grab_seats.get(&grab.id()).cloned()
    }

    pub(super) fn queue_event(&mut self, seat_id: &SeatId, event: DevWindowEvent) {
        self.events.push(QueuedInputEvent {
            seat_id: Some(seat_id.clone()),
            event,
        });
    }

    pub(super) fn keyboard_repeat_state(
        &self,
        seat_id: &SeatId,
        surface_id: &str,
        raw_code: u32,
        key: &str,
        mods: KeyMods,
        text: Option<Arc<str>>,
        now: Instant,
    ) -> Option<KeyboardRepeatState> {
        let repeat_info = self.input_seats.get(seat_id)?.keyboard_repeat_info;
        keyboard_repeat_state_for(repeat_info, surface_id, raw_code, key, mods, text, now)
    }

    pub(super) fn next_keyboard_repeat_at(&self) -> Option<Instant> {
        self.input_seats
            .values()
            .filter_map(|seat| seat.keyboard_repeat.as_ref())
            .map(|repeat| repeat.next_at)
            .min()
    }

    pub(super) fn next_focus_grab_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        self.input_seats
            .values()
            .filter_map(|seat| {
                seat.focus_grab_surface_id.as_ref()?;
                Some(
                    seat.focus_grab_requested_at
                        .and_then(|at| at.checked_add(SURFACE_FOCUS_GRAB_TIMEOUT))
                        .unwrap_or(now),
                )
            })
            .chain(self.keyboard_hold.deadline())
            .min()
    }

    pub(super) fn push_due_keyboard_repeats(&mut self) {
        let now = Instant::now();
        let seat_ids = self.input_seat_order.clone();
        for seat_id in seat_ids {
            let mut due = Vec::new();
            if let Some(seat) = self.input_seats.get_mut(&seat_id)
                && let Some(repeat) = seat.keyboard_repeat.as_mut()
            {
                repeat.push_due_events(now, &mut due);
            }
            for event in due {
                self.queue_event(&seat_id, event);
            }
        }
    }

    pub(super) fn effective_keyboard_mode_for(
        &self,
        surface_id: &str,
        requested: KeyboardMode,
    ) -> KeyboardMode {
        if requested == KeyboardMode::OnDemand && self.keeps_keyboard(surface_id) {
            KeyboardMode::Exclusive
        } else {
            requested
        }
    }

    /// Whether an `on_demand` surface is committed as `exclusive` for now.
    fn keeps_keyboard(&self, surface_id: &str) -> bool {
        self.keyboard_hold.holds(surface_id)
            || self
                .input_seats
                .values()
                .any(|seat| seat.focus_grab_surface_id.as_deref() == Some(surface_id))
    }

    pub(super) fn reapply_surface_config(&mut self, surface_id: &str) {
        let grabbed = self.keeps_keyboard(surface_id);
        let Some(entry) = self.surfaces.get_mut(surface_id) else {
            return;
        };
        let requested = entry.cfg.keyboard_mode;
        let effective_keyboard_mode = if requested == KeyboardMode::OnDemand && grabbed {
            KeyboardMode::Exclusive
        } else {
            requested
        };
        if entry.applied_keyboard_mode == effective_keyboard_mode {
            return;
        }
        let Some(layer_surface) = entry.role.as_layer() else {
            return;
        };
        let effective_cfg = entry.cfg.with_keyboard_mode(effective_keyboard_mode);
        apply_config(layer_surface, &effective_cfg);
        layer_surface.commit();
        entry.applied_keyboard_mode = effective_keyboard_mode;
    }

    pub(super) fn request_surface_focus(
        &mut self,
        seat_id: &SeatId,
        surface_id: &str,
        event: &PointerEvent,
    ) {
        self.request_keyboard_hold(surface_id);
        if self.request_surface_focus_grab(seat_id, surface_id) {
            return;
        }
        self.request_surface_activation(seat_id, surface_id, event);
    }

    /// Ask the compositor to give an `on_demand` surface keyboard focus on
    /// every seat with a keyboard, as a pointer press on it would.
    pub(super) fn request_keyboard_focus(&mut self, surface_id: &str) {
        if !self.surfaces.contains_key(surface_id) {
            self.pending_keyboard_focus.insert(surface_id.to_string());
            return;
        }
        let seat_ids = self.input_seat_order.clone();
        for seat_id in seat_ids {
            if self
                .input_seats
                .get(&seat_id)
                .is_some_and(|seat| seat.keyboard.is_some())
            {
                self.request_surface_focus_grab(&seat_id, surface_id);
            }
        }
        self.request_keyboard_hold(surface_id);
    }

    fn request_surface_focus_grab(&mut self, seat_id: &SeatId, surface_id: &str) -> bool {
        let Some(manager) = self.focus_grab_manager.as_ref() else {
            return false;
        };
        let (keyboard_focus, current_grab) = self
            .input_seats
            .get(seat_id)
            .map(|seat| {
                (
                    seat.keyboard_focus.clone(),
                    seat.focus_grab_surface_id.clone(),
                )
            })
            .unwrap_or_default();
        if keyboard_focus.as_deref() == Some(surface_id) {
            if current_grab.as_deref() == Some(surface_id) {
                tracing::debug!(
                    "[focus] layer_shell: focus already on grabbed surface_id={surface_id}; releasing stale focus grab"
                );
                self.release_surface_focus_grab_for_seat(seat_id, surface_id, true);
            }
            return true;
        }
        let Some(surface) = self
            .surfaces
            .get(surface_id)
            .map(|entry| (entry.cfg.keyboard_mode, entry.wl_surface().clone()))
        else {
            return false;
        };
        if surface.0 != KeyboardMode::OnDemand {
            return false;
        }

        let mut changed = false;
        let previous_surface_id = {
            let Some(seat) = self.input_seats.get_mut(seat_id) else {
                return false;
            };
            let grab = seat
                .focus_grab
                .get_or_insert_with(|| manager.create_grab(&self.qh, ()));
            self.focus_grab_seats.insert(grab.id(), seat_id.clone());
            let previous_surface_id = seat.focus_grab_surface_id.clone();
            if let Some(previous_surface_id) = previous_surface_id.as_deref()
                && previous_surface_id != surface_id
                && let Some(previous_entry) = self.surfaces.get(previous_surface_id)
            {
                grab.remove_surface(previous_entry.wl_surface());
            }

            if seat.focus_grab_surface_id.as_deref() != Some(surface_id) {
                tracing::debug!(
                    "[focus] layer_shell: starting focus grab for seat={seat_id} surface_id={surface_id}"
                );
                grab.add_surface(&surface.1);
                grab.commit();
                seat.focus_grab_surface_id = Some(Arc::from(surface_id));
                seat.focus_grab_requested_at = Some(Instant::now());
                changed = true;
            }
            previous_surface_id
        };
        if changed {
            self.end_outside_dismissal_grab();
            if let Some(previous_surface_id) = previous_surface_id.as_deref()
                && previous_surface_id != surface_id
            {
                self.reapply_surface_config(previous_surface_id);
            }
            self.reapply_surface_config(surface_id);
        }

        true
    }

    pub(super) fn release_expired_surface_focus_grab(&mut self) -> bool {
        let seat_ids = self.input_seat_order.clone();
        let mut changed = self.settle_keyboard_hold();
        for seat_id in seat_ids {
            let Some((surface_id, requested_at, keyboard_focus)) =
                self.input_seats.get(&seat_id).and_then(|seat| {
                    Some((
                        seat.focus_grab_surface_id.clone()?,
                        seat.focus_grab_requested_at,
                        seat.keyboard_focus.clone(),
                    ))
                })
            else {
                continue;
            };
            let expired = requested_at
                .map(|at| at.elapsed() >= SURFACE_FOCUS_GRAB_TIMEOUT)
                .unwrap_or(true);
            if keyboard_focus
                .as_deref()
                .is_some_and(|focused| focused != surface_id.as_ref())
                || expired
            {
                self.release_surface_focus_grab_for_seat(&seat_id, &surface_id, true);
                changed = true;
            }
        }
        changed
    }

    fn request_surface_activation(&self, seat_id: &SeatId, surface_id: &str, event: &PointerEvent) {
        let Some(activation) = self.activation_state.as_ref() else {
            return;
        };
        if self
            .input_seats
            .get(seat_id)
            .and_then(|seat| seat.keyboard_focus.as_deref())
            == Some(surface_id)
        {
            return;
        }
        let Some(entry) = self.surfaces.get(surface_id) else {
            return;
        };
        if entry.cfg.keyboard_mode != KeyboardMode::OnDemand {
            return;
        }
        let Some(seat) = self.input_seats.get(seat_id).map(|seat| seat.seat.clone()) else {
            tracing::debug!("[focus] layer_shell: skipping activation request without seat");
            return;
        };
        let PointerEventKind::Press { serial, .. } = event.kind else {
            return;
        };

        tracing::debug!(
            "[focus] layer_shell: requesting activation for surface_id={surface_id} serial={serial}"
        );
        activation.request_token(
            &self.qh,
            RequestData {
                app_id: None,
                seat_and_serial: Some((seat, serial)),
                surface: Some(entry.wl_surface().clone()),
            },
        );
    }

    pub(super) fn release_surface_focus_grab(&mut self, surface_id: &str) {
        let seat_ids = self.input_seat_order.clone();
        for seat_id in seat_ids {
            self.release_surface_focus_grab_for_seat(&seat_id, surface_id, true);
        }
    }

    pub(super) fn release_surface_focus_grab_for_teardown(&mut self, surface_id: &str) {
        let seat_ids = self.input_seat_order.clone();
        for seat_id in seat_ids {
            self.release_surface_focus_grab_for_seat(&seat_id, surface_id, false);
        }
    }

    pub(super) fn release_focus_grab_for_seat_teardown(&mut self, seat_id: &SeatId) {
        let surface_id = self
            .input_seats
            .get(seat_id)
            .and_then(|seat| seat.focus_grab_surface_id.clone());
        if let Some(surface_id) = surface_id {
            // The surface outlives the seat; without this it would stay
            // keyboard-exclusive until its next configure.
            self.release_surface_focus_grab_for_seat(seat_id, &surface_id, true);
        } else if let Some(seat) = self.input_seats.get_mut(seat_id)
            && let Some(grab) = seat.focus_grab.take()
        {
            self.focus_grab_seats.remove(&grab.id());
            grab.destroy();
        }
    }

    pub(super) fn release_surface_focus_grab_for_seat(
        &mut self,
        seat_id: &SeatId,
        surface_id: &str,
        reapply_config: bool,
    ) {
        let Some(seat) = self.input_seats.get_mut(seat_id) else {
            return;
        };
        if seat.focus_grab_surface_id.as_deref() != Some(surface_id) {
            return;
        }
        let grab = seat.focus_grab.take();
        if let Some(entry) = self.surfaces.get(surface_id) {
            tracing::debug!(
                "[focus] layer_shell: releasing focus grab for surface_id={surface_id}"
            );
            if let Some(grab) = grab.as_ref() {
                grab.remove_surface(entry.wl_surface());
            }
        }
        // Destroy is the protocol's hard release path: it removes an active
        // grab even if a compositor does not process an empty whitelist the way
        // we expect. The next focus request creates a fresh grab object.
        if let Some(grab) = grab {
            self.focus_grab_seats.remove(&grab.id());
            grab.destroy();
        }
        seat.focus_grab_surface_id = None;
        seat.focus_grab_requested_at = None;
        if reapply_config {
            self.reapply_surface_config(surface_id);
        }
    }

    pub(super) fn insert_surface(&mut self, surface_id: String, entry: SurfaceEntry) {
        let wl_id = entry.wl_surface().id();
        if let Some(previous) = self.surfaces.insert(surface_id.clone(), entry) {
            previous.destroy_auxiliary_protocol_objects();
            self.surface_ids_by_wl_id
                .remove(&previous.wl_surface().id());
        }
        if self.pending_keyboard_focus.remove(&surface_id) {
            self.request_keyboard_focus(&surface_id);
        }
        self.admit_to_outside_dismissal_grab(&surface_id);
        self.surface_ids_by_wl_id
            .insert(wl_id, Arc::from(surface_id));
    }

    pub(super) fn remove_surface(&mut self, surface_id: &str) -> Option<SurfaceEntry> {
        let entry = self.surfaces.remove(surface_id)?;
        self.transfers.cancel(Some(surface_id));
        #[cfg(feature = "gpu")]
        let entry = {
            let mut entry = entry;
            entry.retire_dmabuf_buffers(&mut self.dmabuf);
            entry
        };
        self.surface_ids_by_wl_id.remove(&entry.wl_surface().id());
        Some(entry)
    }

    /// Update SHM backpressure after dispatching compositor events. Buffer
    /// release is the wakeup for a blocked surface; it must not depend on the
    /// frame-callback timeout used for pacing.
    pub(super) fn refresh_buffer_backpressure(&mut self) {
        for entry in self.surfaces.values_mut() {
            entry.refresh_buffer_backpressure(
                self.pool.as_mut(),
                #[cfg(feature = "gpu")]
                &self.dmabuf.busy,
            );
        }
    }

    /// Remove one live surface and release all presentation-owned auxiliary
    /// protocol objects. Callers use this for explicit destruction and for
    /// compositor-originated close/dismiss callbacks, so teardown remains
    /// idempotent regardless of which lifecycle path arrives first.
    pub(super) fn teardown_surface(&mut self, surface_id: &str) -> bool {
        self.teardown_surface_with_focus(surface_id, true)
    }

    pub(super) fn teardown_surface_after_compositor_event(&mut self, surface_id: &str) -> bool {
        self.teardown_surface_with_focus(surface_id, false)
    }

    /// Cancel input owned by a seat capability before dropping its Wayland
    /// object. Capability removal is independent from surface teardown: the
    /// surfaces remain valid, but no follow-up event may be routed from the
    /// capability that just disappeared.
    pub(super) fn cancel_pointer_input_for_seat(&mut self, seat_id: &SeatId) {
        let Some(seat) = self.input_seats.get_mut(seat_id) else {
            return;
        };
        cancel_pointer_input_state_for_seat(
            Some(seat_id),
            &mut seat.pointer_focus,
            &mut seat.gesture_surface,
            &mut seat.gesture_kind,
            &mut self.events,
        );
    }

    pub(super) fn cancel_keyboard_input_for_seat(&mut self, seat_id: &SeatId) {
        let Some(seat) = self.input_seats.get_mut(seat_id) else {
            return;
        };
        cancel_keyboard_input_state_for_seat(
            Some(seat_id),
            &mut seat.keyboard_focus,
            &mut seat.keyboard_mods,
            &mut seat.keyboard_repeat,
            &mut self.events,
        );
    }

    pub(super) fn cancel_touch_input_for_seat(&mut self, seat_id: &SeatId) {
        let Some(seat) = self.input_seats.get_mut(seat_id) else {
            return;
        };
        cancel_touch_input_state_for_seat(
            Some(seat_id),
            &mut seat.touch_surfaces,
            &mut self.events,
        );
    }

    pub(super) fn cancel_all_input_for_seat(&mut self, seat_id: &SeatId) {
        self.cancel_pointer_input_for_seat(seat_id);
        self.cancel_keyboard_input_for_seat(seat_id);
        self.cancel_touch_input_for_seat(seat_id);
    }

    fn teardown_surface_with_focus(&mut self, surface_id: &str, reapply_focus: bool) -> bool {
        if !self.surfaces.contains_key(surface_id) {
            return false;
        }
        self.cancel_surface_input(surface_id);
        self.keyboard_hold.forget(surface_id);
        if reapply_focus {
            self.release_surface_focus_grab(surface_id);
        } else {
            self.release_surface_focus_grab_for_teardown(surface_id);
        }
        let Some(entry) = self.remove_surface(surface_id) else {
            return false;
        };
        entry.destroy_auxiliary_protocol_objects();
        true
    }

    /// Cancel input transactions that are still owned by one surface before
    /// its Wayland identity is removed. Follow-up protocol callbacks may
    /// arrive after teardown, so clearing the ownership maps and queued stale
    /// events is part of removing the surface, not an optional shell policy.
    fn cancel_surface_input(&mut self, surface_id: &str) {
        clear_text_input_state_for_surface(surface_id, &mut self.text_input_state);
        let seat_ids = self.input_seat_order.clone();
        for seat_id in seat_ids {
            let Some(seat) = self.input_seats.get_mut(&seat_id) else {
                continue;
            };
            clear_text_input_for_surface(
                surface_id,
                &mut seat.text_input_surface,
                &mut seat.text_input_pending,
                &mut seat.text_input_enabled,
                &mut seat.text_input_state_applied,
            );
            cancel_surface_input_state_for_seat(
                Some(&seat_id),
                surface_id,
                &mut seat.pointer_focus,
                &mut seat.keyboard_focus,
                &mut seat.keyboard_mods,
                &mut seat.keyboard_repeat,
                &mut seat.touch_surfaces,
                &mut seat.gesture_surface,
                &mut seat.gesture_kind,
                &mut self.events,
            );
        }
    }

    /// Tear down a parent and all popup descendants. The returned ids are in
    /// child-first order so compositor-originated callers can publish a
    /// dismissal for each child before the parent close transition.
    pub(super) fn teardown_surface_tree(&mut self, surface_id: &str) -> Vec<String> {
        self.teardown_surface_tree_with_focus(surface_id, true)
    }

    pub(super) fn teardown_surface_tree_after_compositor_event(
        &mut self,
        surface_id: &str,
    ) -> Vec<String> {
        self.teardown_surface_tree_with_focus(surface_id, false)
    }

    fn teardown_surface_tree_with_focus(
        &mut self,
        surface_id: &str,
        reapply_focus: bool,
    ) -> Vec<String> {
        let children = self
            .surfaces
            .iter()
            .filter_map(|(id, entry)| match &entry.role {
                WaylandRole::Popup(role) if role.parent_id == surface_id => Some(id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut removed = Vec::with_capacity(children.len() + 1);
        for child_id in children {
            if self.teardown_surface_with_focus(&child_id, reapply_focus) {
                removed.push(child_id);
            }
        }
        if self.teardown_surface_with_focus(surface_id, reapply_focus) {
            removed.push(surface_id.to_string());
        }
        if !removed.is_empty() {
            self.release_idle_shm_pool();
        }
        removed
    }

    /// Replace a grown SHM pool with a minimal one once no surface holds an
    /// SHM buffer. Freed slots keep their pages resident in the pool's memfd,
    /// so a pool grown while surfaces painted on the CPU would otherwise keep
    /// that memory for the rest of the session. Buffers the compositor still
    /// reads stay valid: it holds its own mapping.
    pub(super) fn release_idle_shm_pool(&mut self) {
        if self
            .pool
            .as_ref()
            .is_none_or(|pool| pool.len() <= INITIAL_SHM_POOL_BYTES)
            || self.surfaces.values().any(SurfaceEntry::holds_shm_buffers)
        {
            return;
        }
        if let Ok(pool) = SlotPool::new(INITIAL_SHM_POOL_BYTES, &self.shm) {
            self.pool = Some(pool);
        }
    }

    pub(super) fn take_surface_lifecycle_events(&mut self) -> Vec<SurfaceLifecycleEvent> {
        std::mem::take(&mut self.lifecycle_events)
    }

    pub(super) fn connection_lost_error(&self) -> Option<PresentationError> {
        self.connection_lost
            .as_ref()
            .map(|reason| PresentationError::ConnectionLost(reason.clone()))
    }

    /// Tear down all client-owned protocol and input state after the Wayland
    /// connection has failed. No protocol request is attempted here: the
    /// socket is already unusable, so dropping the proxies and clearing the
    /// identity indexes is the only safe cleanup operation.
    pub(super) fn mark_connection_lost(&mut self, reason: String) {
        if self.connection_lost.is_some() {
            return;
        }
        self.connection_lost = Some(reason.clone());
        self.idle_inhibit_manager = None;
        self.idle_inhibition_enabled = false;
        self.inhibition_checks.clear();

        let seat_ids = self.input_seat_order.clone();
        self.activation_seat = None;

        // Discard queued input addressed to objects that no longer exist, but
        // preserve local cancellation signals for active ownership.
        self.events.clear();
        for seat_id in &seat_ids {
            self.cancel_all_input_for_seat(seat_id);
        }
        self.input_seats.clear();
        self.input_seat_order.clear();
        self.pointer_seats.clear();
        self.keyboard_seats.clear();
        self.touch_seats.clear();
        self.swipe_seats.clear();
        self.pinch_seats.clear();
        self.hold_seats.clear();
        self.text_input_seats.clear();
        self.focus_grab_seats.clear();
        self.outside_dismissal = Default::default();
        self.outside_dismissal_grab = None;
        self.held_press = None;
        self.pending_keyboard_focus.clear();
        self.keyboard_hold = Default::default();
        self.close_requests.clear();

        let mut surface_ids = self.surfaces.keys().cloned().collect::<Vec<_>>();
        surface_ids.sort();
        self.surfaces.clear();
        self.surface_ids_by_wl_id.clear();
        self.pool.take();
        self.text_input_manager = None;
        self.text_input_state = None;
        for surface_id in surface_ids {
            self.lifecycle_events.push(SurfaceLifecycleEvent::Lost {
                surface_id,
                reason: reason.clone(),
            });
        }
    }

    pub(super) fn surface_id_for_wl_surface(
        &mut self,
        surface: &wl_surface::WlSurface,
    ) -> Option<Arc<str>> {
        if let Some(surface_id) = self.surface_ids_by_wl_id.get(&surface.id()).cloned() {
            if self
                .surfaces
                .get(surface_id.as_ref())
                .is_some_and(|entry| entry.wl_surface() == surface)
            {
                return Some(surface_id);
            }
            tracing::debug!(
                "[hover] layer_shell: stale wl_surface index entry id={:?} surface_id={surface_id}",
                surface.id()
            );
        }

        if let Some(fallback) = self.session_lock.fallback_for_wl_surface(surface) {
            return Some(fallback);
        }

        // The object-id index is the normal path, but a role replacement can
        // race a compositor input callback during the same dispatch cycle.
        // Recover by comparing the live proxies before dropping the event;
        // otherwise a single stale index entry silently loses pointer enter,
        // motion, and press events until the compositor sends another enter.
        let recovered: Option<Arc<str>> = self
            .surfaces
            .iter()
            .find(|(_, entry)| entry.wl_surface() == surface)
            .map(|(surface_id, _)| Arc::from(surface_id.as_str()));
        if let Some(surface_id) = recovered.as_ref() {
            self.surface_ids_by_wl_id
                .insert(surface.id(), surface_id.clone());
            tracing::debug!(
                "[hover] layer_shell: recovered wl_surface mapping by proxy comparison surface_id={surface_id}"
            );
        }
        recovered
    }

    /// Record that the seat's pointer is over `surface_id`, first leaving the
    /// surface it was last seen on when the compositor sent no `leave` for it
    /// (popup grabs and unmapping surfaces can hand the pointer over silently).
    pub(super) fn move_pointer_focus(&mut self, seat_id: &SeatId, surface_id: &Arc<str>) {
        let left = self
            .input_seats
            .get_mut(seat_id)
            .and_then(|input| hand_over_pointer_focus(&mut input.pointer_focus, surface_id));
        if let Some(left) = left {
            tracing::debug!(
                "[hover] layer_shell: pointer moved from surface_id={left} to surface_id={surface_id} without a leave"
            );
            self.pointer_left_surface(seat_id, left);
        }
    }

    pub(super) fn pointer_left_surface(&mut self, seat_id: &SeatId, surface_id: Arc<str>) {
        let focus_grabbed = self
            .input_seats
            .get(seat_id)
            .and_then(|input| input.focus_grab_surface_id.as_deref())
            == Some(surface_id.as_ref());
        if focus_grabbed {
            tracing::debug!(
                "[focus] layer_shell: pointer left grabbed surface_id={surface_id}; releasing focus grab"
            );
            self.release_surface_focus_grab_for_seat(seat_id, &surface_id, true);
        }
        self.queue_event(seat_id, DevWindowEvent::PointerLeave { surface_id });
    }

    pub(super) fn bind_fractional_scale(
        &self,
        surface: &wl_surface::WlSurface,
        qh: &QueueHandle<Self>,
        surface_id: String,
    ) -> Option<WpFractionalScaleV1> {
        self.fractional_scale_manager
            .as_ref()
            .map(|mgr| mgr.get_fractional_scale(surface, qh, surface_id))
    }
}

/// Point the seat at `surface_id` and return the surface it was still
/// recorded on, which has not been told the pointer left.
fn hand_over_pointer_focus(
    pointer_focus: &mut Option<Arc<str>>,
    surface_id: &Arc<str>,
) -> Option<Arc<str>> {
    if pointer_focus.as_ref() == Some(surface_id) {
        return None;
    }
    pointer_focus.replace(Arc::clone(surface_id))
}

fn cancel_surface_input_state_for_seat(
    seat_id: Option<&SeatId>,
    surface_id: &str,
    pointer_focus: &mut Option<Arc<str>>,
    keyboard_focus: &mut Option<Arc<str>>,
    keyboard_mods: &mut Modifiers,
    keyboard_repeat: &mut Option<KeyboardRepeatState>,
    touch_surfaces: &mut HashMap<i32, Arc<str>>,
    gesture_surface: &mut Option<Arc<str>>,
    gesture_kind: &mut Option<GestureKind>,
    events: &mut Vec<QueuedInputEvent>,
) {
    // Events already queued for this identity were observed before teardown
    // but cannot be routed safely after it. Retain only the cancellation
    // events emitted below.
    events.retain(|queued| {
        !(queued_for_seat(queued, seat_id) && crate::event_surface_id(&queued.event) == surface_id)
    });

    if pointer_focus
        .as_deref()
        .is_some_and(|focused_surface| focused_surface == surface_id)
    {
        let surface_id = pointer_focus
            .take()
            .expect("pointer focus was present after the identity check");
        push_queued_event(seat_id, events, DevWindowEvent::PointerLeave { surface_id });
    }

    let keyboard_focus_owned = keyboard_focus
        .as_deref()
        .is_some_and(|focused_surface| focused_surface == surface_id);
    let keyboard_repeat_owned = keyboard_repeat
        .as_ref()
        .is_some_and(|repeat| repeat.surface_id.as_ref() == surface_id);
    if keyboard_focus_owned {
        *keyboard_focus = None;
        *keyboard_mods = Modifiers::default();
    }
    if keyboard_repeat_owned {
        *keyboard_repeat = None;
    }

    if gesture_surface
        .as_deref()
        .is_some_and(|owned_surface| owned_surface == surface_id)
    {
        let gesture_surface = gesture_surface
            .take()
            .expect("gesture surface was present after the identity check");
        push_cancelled_gesture(seat_id, Some(gesture_surface), gesture_kind.take(), events);
    }

    let touch_owned = touch_surfaces
        .values()
        .any(|owned_surface| owned_surface.as_ref() == surface_id);
    touch_surfaces.retain(|_, owned_surface| owned_surface.as_ref() != surface_id);
    if touch_owned {
        push_queued_event(
            seat_id,
            events,
            DevWindowEvent::TouchCancel {
                surface_id: Arc::from(surface_id),
            },
        );
    }
}

fn cancel_pointer_input_state_for_seat(
    seat_id: Option<&SeatId>,
    pointer_focus: &mut Option<Arc<str>>,
    gesture_surface: &mut Option<Arc<str>>,
    gesture_kind: &mut Option<GestureKind>,
    events: &mut Vec<QueuedInputEvent>,
) {
    // Focus can already be on the next surface while the previous one's
    // leave is still queued. Only the current owner gets a fresh leave below.
    events.retain(|queued| {
        !queued_for_seat(queued, seat_id)
            || !is_pointer_event(&queued.event)
            || matches!(&queued.event, DevWindowEvent::PointerLeave { surface_id }
                if pointer_focus.as_ref() != Some(surface_id))
    });
    if let Some(surface_id) = pointer_focus.take() {
        push_queued_event(seat_id, events, DevWindowEvent::PointerLeave { surface_id });
    }
    push_cancelled_gesture(seat_id, gesture_surface.take(), gesture_kind.take(), events);
}

fn cancel_keyboard_input_state_for_seat(
    seat_id: Option<&SeatId>,
    keyboard_focus: &mut Option<Arc<str>>,
    keyboard_mods: &mut Modifiers,
    keyboard_repeat: &mut Option<KeyboardRepeatState>,
    events: &mut Vec<QueuedInputEvent>,
) {
    events.retain(|queued| !(queued_for_seat(queued, seat_id) && is_keyboard_event(&queued.event)));
    keyboard_focus.take();
    *keyboard_mods = Modifiers::default();
    keyboard_repeat.take();
}

fn cancel_touch_input_state_for_seat(
    seat_id: Option<&SeatId>,
    touch_surfaces: &mut HashMap<i32, Arc<str>>,
    events: &mut Vec<QueuedInputEvent>,
) {
    events.retain(|queued| !(queued_for_seat(queued, seat_id) && is_touch_event(&queued.event)));
    let mut surfaces: Vec<Arc<str>> = touch_surfaces.drain().map(|(_, id)| id).collect();
    surfaces.sort();
    surfaces.dedup();
    for surface_id in surfaces {
        push_queued_event(seat_id, events, DevWindowEvent::TouchCancel { surface_id });
    }
}

// The focused unit tests below exercise the cancellation primitives without a
// live Wayland object. Keep that small API seat-neutral while production paths
// use the seat-tagged queue above.
#[cfg(test)]
fn cancel_surface_input_state(
    surface_id: &str,
    pointer_focus: &mut Option<Arc<str>>,
    keyboard_focus: &mut Option<Arc<str>>,
    keyboard_mods: &mut Modifiers,
    keyboard_repeat: &mut Option<KeyboardRepeatState>,
    touch_surfaces: &mut HashMap<i32, Arc<str>>,
    gesture_surface: &mut Option<Arc<str>>,
    gesture_kind: &mut Option<GestureKind>,
    events: &mut Vec<DevWindowEvent>,
) {
    let mut queued = events
        .drain(..)
        .map(|event| QueuedInputEvent {
            seat_id: None,
            event,
        })
        .collect();
    cancel_surface_input_state_for_seat(
        None,
        surface_id,
        pointer_focus,
        keyboard_focus,
        keyboard_mods,
        keyboard_repeat,
        touch_surfaces,
        gesture_surface,
        gesture_kind,
        &mut queued,
    );
    events.extend(queued.into_iter().map(|queued| queued.event));
}

#[cfg(test)]
fn cancel_pointer_input_state(
    pointer_focus: &mut Option<Arc<str>>,
    gesture_surface: &mut Option<Arc<str>>,
    gesture_kind: &mut Option<GestureKind>,
    events: &mut Vec<DevWindowEvent>,
) {
    let mut queued = events
        .drain(..)
        .map(|event| QueuedInputEvent {
            seat_id: None,
            event,
        })
        .collect();
    cancel_pointer_input_state_for_seat(
        None,
        pointer_focus,
        gesture_surface,
        gesture_kind,
        &mut queued,
    );
    events.extend(queued.into_iter().map(|queued| queued.event));
}

#[cfg(test)]
fn cancel_keyboard_input_state(
    keyboard_focus: &mut Option<Arc<str>>,
    keyboard_mods: &mut Modifiers,
    keyboard_repeat: &mut Option<KeyboardRepeatState>,
    events: &mut Vec<DevWindowEvent>,
) {
    let mut queued = events
        .drain(..)
        .map(|event| QueuedInputEvent {
            seat_id: None,
            event,
        })
        .collect();
    cancel_keyboard_input_state_for_seat(
        None,
        keyboard_focus,
        keyboard_mods,
        keyboard_repeat,
        &mut queued,
    );
    events.extend(queued.into_iter().map(|queued| queued.event));
}

#[cfg(test)]
fn cancel_touch_input_state(
    touch_surfaces: &mut HashMap<i32, Arc<str>>,
    events: &mut Vec<DevWindowEvent>,
) {
    let mut queued = events
        .drain(..)
        .map(|event| QueuedInputEvent {
            seat_id: None,
            event,
        })
        .collect();
    cancel_touch_input_state_for_seat(None, touch_surfaces, &mut queued);
    events.extend(queued.into_iter().map(|queued| queued.event));
}

fn push_cancelled_gesture(
    seat_id: Option<&SeatId>,
    gesture_surface: Option<Arc<str>>,
    gesture_kind: Option<GestureKind>,
    events: &mut Vec<QueuedInputEvent>,
) {
    let Some(surface_id) = gesture_surface else {
        return;
    };
    match gesture_kind {
        Some(GestureKind::Swipe) => push_queued_event(
            seat_id,
            events,
            DevWindowEvent::GestureSwipeEnd {
                surface_id,
                cancelled: true,
            },
        ),
        Some(GestureKind::Pinch) => push_queued_event(
            seat_id,
            events,
            DevWindowEvent::GesturePinchEnd {
                surface_id,
                cancelled: true,
            },
        ),
        Some(GestureKind::Hold) => push_queued_event(
            seat_id,
            events,
            DevWindowEvent::GestureHoldEnd {
                surface_id,
                cancelled: true,
            },
        ),
        None => {}
    }
}

fn queued_for_seat(queued: &QueuedInputEvent, seat_id: Option<&SeatId>) -> bool {
    seat_id.is_none_or(|seat_id| queued.seat_id.as_ref() == Some(seat_id))
}

fn push_queued_event(
    seat_id: Option<&SeatId>,
    events: &mut Vec<QueuedInputEvent>,
    event: DevWindowEvent,
) {
    events.push(QueuedInputEvent {
        seat_id: seat_id.cloned(),
        event,
    });
}

fn is_pointer_event(event: &DevWindowEvent) -> bool {
    matches!(
        event,
        DevWindowEvent::PointerMove { .. }
            | DevWindowEvent::PointerLeave { .. }
            | DevWindowEvent::PointerButton { .. }
            | DevWindowEvent::PointerButtonWithIdentity { .. }
            | DevWindowEvent::Scroll { .. }
            | DevWindowEvent::TwoFingerScroll { .. }
            | DevWindowEvent::GestureSwipeBegin { .. }
            | DevWindowEvent::GestureSwipeUpdate { .. }
            | DevWindowEvent::GestureSwipeEnd { .. }
            | DevWindowEvent::GesturePinchBegin { .. }
            | DevWindowEvent::GesturePinchUpdate { .. }
            | DevWindowEvent::GesturePinchEnd { .. }
            | DevWindowEvent::GestureHoldBegin { .. }
            | DevWindowEvent::GestureHoldEnd { .. }
    )
}

fn is_keyboard_event(event: &DevWindowEvent) -> bool {
    matches!(
        event,
        DevWindowEvent::Key { .. }
            | DevWindowEvent::Char { .. }
            | DevWindowEvent::TextInput { .. }
            | DevWindowEvent::TextDelete { .. }
            | DevWindowEvent::TextInputEdit { .. }
            | DevWindowEvent::KeyboardEnter { .. }
    )
}

fn is_touch_event(event: &DevWindowEvent) -> bool {
    matches!(
        event,
        DevWindowEvent::TouchDown { .. }
            | DevWindowEvent::TouchMove { .. }
            | DevWindowEvent::TouchUp { .. }
            | DevWindowEvent::TouchCancel { .. }
    )
}

pub(super) fn clear_repeat_for_key(repeat: &mut Option<KeyboardRepeatState>, raw_code: u32) {
    if repeat
        .as_ref()
        .is_some_and(|repeat| repeat.raw_code == raw_code)
    {
        *repeat = None;
    }
}

fn keyboard_repeat_state_for(
    repeat_info: RepeatInfo,
    surface_id: &str,
    raw_code: u32,
    key: &str,
    mods: KeyMods,
    text: Option<Arc<str>>,
    now: Instant,
) -> Option<KeyboardRepeatState> {
    let RepeatInfo::Repeat { rate, delay } = repeat_info else {
        return None;
    };
    if is_non_repeating_key(key) {
        return None;
    }
    let interval = Duration::from_micros((1_000_000 / rate.get() as u64).max(1));
    Some(KeyboardRepeatState {
        surface_id: Arc::from(surface_id),
        raw_code,
        key: key.to_string(),
        mods,
        text,
        next_at: now + Duration::from_millis(delay as u64),
        interval,
    })
}

fn is_non_repeating_key(key: &str) -> bool {
    if key.len() == 1 {
        return false;
    }
    contains_ignore_ascii_case(key, "shift")
        || contains_ignore_ascii_case(key, "control")
        || key.eq_ignore_ascii_case("ctrl")
        || contains_ignore_ascii_case(key, "alt")
        || contains_ignore_ascii_case(key, "super")
        || contains_ignore_ascii_case(key, "meta")
        || key.eq_ignore_ascii_case("capslock")
        || key.eq_ignore_ascii_case("numlock")
        || key.eq_ignore_ascii_case("scrolllock")
        || key.eq_ignore_ascii_case("escape")
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod keyboard_layout_tests {
    use super::KeyboardLayouts;

    #[test]
    fn keyboard_layouts_name_the_active_group_of_the_keymap() {
        let keymap = r#"xkb_keymap {
            xkb_keycodes { <AC01> = 38; };
            xkb_types { };
            xkb_compat { };
            xkb_symbols {
                name[Group1] = "English (US)";
                name[Group2] = "Slovak (QWERTY)";
                key <AC01> { [ a ], [ b ] };
            };
        };"#;
        let mut layouts = KeyboardLayouts::default();
        assert_eq!(layouts.active_name(), None);
        layouts.set_keymap(keymap.into());
        assert_eq!(layouts.active_name(), Some("English (US)"));
        layouts.set_active(1);
        assert_eq!(layouts.active_name(), Some("Slovak (QWERTY)"));
        layouts.set_active(2);
        assert_eq!(layouts.active_name(), None);
        layouts.set_keymap("not a keymap".into());
        assert_eq!(layouts.active_name(), None);
    }

    #[test]
    fn a_layout_without_a_name_reads_as_unknown() {
        let mut layouts = KeyboardLayouts::default();
        layouts.set_keymap(
            r#"xkb_keymap {
                xkb_keycodes { <K1> = 9; };
                xkb_types { };
                xkb_compat { };
                xkb_symbols { key <K1> { [ a ] }; };
            };"#
            .into(),
        );
        assert_eq!(layouts.names, [""]);
        assert_eq!(layouts.active_name(), None);
    }
}

#[cfg(test)]
mod performance_tests {
    use super::*;
    use std::num::NonZeroU32;
    use std::time::Instant;

    #[test]
    fn non_repeating_key_detection_is_case_insensitive() {
        assert!(is_non_repeating_key("Shift_L"));
        assert!(is_non_repeating_key("ISO_Level3_Shift"));
        assert!(is_non_repeating_key("CTRL"));
        assert!(is_non_repeating_key("CapsLock"));
        assert!(is_non_repeating_key("Escape"));
        assert!(!is_non_repeating_key("a"));
        assert!(!is_non_repeating_key("Enter"));
    }

    #[test]
    fn keyboard_repeat_state_skips_non_repeating_keys() {
        let repeat_info = RepeatInfo::Repeat {
            rate: NonZeroU32::new(30).unwrap(),
            delay: 250,
        };
        let mods = KeyMods::default();
        let now = Instant::now();

        assert!(
            keyboard_repeat_state_for(repeat_info, "panel", 38, "Shift_L", mods.clone(), None, now)
                .is_none()
        );
        assert!(
            keyboard_repeat_state_for(repeat_info, "panel", 38, "Escape", mods.clone(), None, now)
                .is_none()
        );

        let repeat =
            keyboard_repeat_state_for(repeat_info, "panel", 38, "a", mods, Some(Arc::from("a")), now)
                .unwrap();
        assert_eq!(repeat.surface_id.as_ref(), "panel");
        assert_eq!(repeat.key, "a");
        assert_eq!(repeat.text.as_deref(), Some("a"));
        assert_eq!(repeat.next_at, now + Duration::from_millis(250));
    }

    /// Shift down, A down, Shift up, A up: the release is named `a`.
    #[test]
    fn releasing_shift_before_a_key_still_ends_its_repeat() {
        let repeat_info = RepeatInfo::Repeat {
            rate: NonZeroU32::new(30).unwrap(),
            delay: 250,
        };
        let press = |held: &mut HeldKeys, raw_code, name: &str| {
            held.press(raw_code, name);
            let text = Some(Arc::from(name));
            let now = Instant::now();
            keyboard_repeat_state_for(
                repeat_info,
                "panel",
                raw_code,
                name,
                KeyMods::default(),
                text,
                now,
            )
        };
        let mut held = HeldKeys::default();
        let mut repeat = press(&mut held, 38, "A");
        assert!(repeat.is_some());
        clear_repeat_for_key(&mut repeat, 50);
        assert!(repeat.is_some(), "another key's release keeps the repeat");

        clear_repeat_for_key(&mut repeat, 38);
        assert!(repeat.is_none());
        assert_eq!(
            held.release(38).as_deref(),
            Some("A"),
            "the release pairs with the press the shell saw"
        );
        assert_eq!(held.release(38), None);
    }

    #[test]
    fn keyboard_repeat_preserves_the_committed_text_payload() {
        let now = Instant::now();
        let mut repeat = KeyboardRepeatState {
            surface_id: Arc::from("panel"),
            raw_code: 38,
            key: "a".into(),
            mods: KeyMods::default(),
            text: Some(Arc::from("A🙂B")),
            next_at: now,
            interval: Duration::from_millis(30),
        };
        let mut events = Vec::new();

        repeat.push_due_events(now, &mut events);

        assert!(matches!(
            events.as_slice(),
            [
                DevWindowEvent::Key { .. },
                DevWindowEvent::TextInput { text, .. }
            ] if text.as_ref() == "A🙂B"
        ));
    }
}

#[cfg(test)]
mod input_teardown_tests {
    use super::*;

    #[test]
    fn pointer_handover_leaves_the_surface_that_got_no_leave() {
        let bar: Arc<str> = Arc::from("bar");
        let dock: Arc<str> = Arc::from("dock");
        let mut focus = None;
        assert_eq!(hand_over_pointer_focus(&mut focus, &bar), None);
        assert_eq!(hand_over_pointer_focus(&mut focus, &bar), None);
        assert_eq!(
            hand_over_pointer_focus(&mut focus, &dock),
            Some(bar),
            "the first surface must be told the pointer is gone"
        );
        assert_eq!(focus, Some(dock));
    }

    #[test]
    fn surface_input_cancellation_clears_ownership_and_emits_local_cancels() {
        let mut pointer_focus = Some(Arc::from("panel") as Arc<str>);
        let mut keyboard_focus = Some(Arc::from("panel") as Arc<str>);
        let mut keyboard_mods = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        let mut keyboard_repeat = Some(KeyboardRepeatState {
            surface_id: Arc::from("panel"),
            raw_code: 38,
            key: "a".to_string(),
            mods: KeyMods::default(),
            text: Some(Arc::from("a")),
            next_at: Instant::now(),
            interval: Duration::from_millis(30),
        });
        let mut touch_surfaces = HashMap::from([
            (1, Arc::from("panel") as Arc<str>),
            (2, Arc::from("panel") as Arc<str>),
            (3, Arc::from("other") as Arc<str>),
        ]);
        let mut gesture_surface = Some(Arc::from("panel") as Arc<str>);
        let mut gesture_kind = Some(GestureKind::Pinch);
        let mut events = vec![
            DevWindowEvent::PointerMove {
                surface_id: Arc::from("panel"),
                x: 4.0,
                y: 8.0,
            },
            DevWindowEvent::Key {
                surface_id: Arc::from("panel"),
                event: DevWindowKeyEvent::Pressed("a".to_string(), KeyMods::default()),
            },
            DevWindowEvent::PointerMove {
                surface_id: Arc::from("other"),
                x: 1.0,
                y: 2.0,
            },
        ];

        cancel_surface_input_state(
            "panel",
            &mut pointer_focus,
            &mut keyboard_focus,
            &mut keyboard_mods,
            &mut keyboard_repeat,
            &mut touch_surfaces,
            &mut gesture_surface,
            &mut gesture_kind,
            &mut events,
        );

        assert!(pointer_focus.is_none());
        assert!(keyboard_focus.is_none());
        assert!(keyboard_repeat.is_none());
        assert!(!keyboard_mods.ctrl);
        assert!(!keyboard_mods.shift);
        assert!(gesture_surface.is_none());
        assert!(gesture_kind.is_none());
        assert_eq!(touch_surfaces.len(), 1);
        assert_eq!(touch_surfaces.get(&3).map(Arc::as_ref), Some("other"));

        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::PointerMove { surface_id, x, y }
                if surface_id.as_ref() == "other" && (*x, *y) == (1.0, 2.0)
        )));
        assert_eq!(
            events
                .iter()
                .filter(|event| crate::event_surface_id(event) == "panel")
                .count(),
            3,
            "only pointer leave, gesture end, and touch cancel should remain"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::PointerLeave { surface_id } if surface_id.as_ref() == "panel"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::GesturePinchEnd { surface_id, cancelled }
                if surface_id.as_ref() == "panel" && *cancelled
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::TouchCancel { surface_id } if surface_id.as_ref() == "panel"
        )));
    }

    #[test]
    fn surface_input_cancellation_preserves_other_surface_ownership() {
        let mut pointer_focus = Some(Arc::from("other") as Arc<str>);
        let mut keyboard_focus = Some(Arc::from("other") as Arc<str>);
        let mut keyboard_mods = Modifiers::default();
        let mut keyboard_repeat = Some(KeyboardRepeatState {
            surface_id: Arc::from("other"),
            raw_code: 38,
            key: "a".to_string(),
            mods: KeyMods::default(),
            text: Some(Arc::from("a")),
            next_at: Instant::now(),
            interval: Duration::from_millis(30),
        });
        let mut touch_surfaces = HashMap::from([(1, Arc::from("other") as Arc<str>)]);
        let mut gesture_surface = Some(Arc::from("other") as Arc<str>);
        let mut gesture_kind = Some(GestureKind::Swipe);
        let mut events = vec![DevWindowEvent::PointerMove {
            surface_id: Arc::from("other"),
            x: 1.0,
            y: 2.0,
        }];

        cancel_surface_input_state(
            "panel",
            &mut pointer_focus,
            &mut keyboard_focus,
            &mut keyboard_mods,
            &mut keyboard_repeat,
            &mut touch_surfaces,
            &mut gesture_surface,
            &mut gesture_kind,
            &mut events,
        );

        assert_eq!(pointer_focus.as_deref(), Some("other"));
        assert_eq!(keyboard_focus.as_deref(), Some("other"));
        assert!(keyboard_repeat.is_some());
        assert_eq!(touch_surfaces.get(&1).map(Arc::as_ref), Some("other"));
        assert_eq!(gesture_surface.as_deref(), Some("other"));
        assert!(matches!(gesture_kind, Some(GestureKind::Swipe)));
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            DevWindowEvent::PointerMove { surface_id, .. } if surface_id.as_ref() == "other"
        ));
    }
}

#[cfg(test)]
mod input_capability_tests {
    use super::*;

    #[test]
    fn seat_keyboard_cancellation_discards_all_keyboard_events_only_for_that_seat() {
        let seat_id = ObjectId::null();
        let surface_id: Arc<str> = Arc::from("panel");
        let mut pending = PendingTextInput {
            commit: Some(Arc::from("候")),
            ..PendingTextInput::default()
        };
        let keyboard_events = vec![
            DevWindowEvent::KeyboardEnter {
                surface_id: surface_id.clone(),
            },
            DevWindowEvent::Key {
                surface_id: surface_id.clone(),
                event: DevWindowKeyEvent::Pressed("a".to_string(), KeyMods::default()),
            },
            DevWindowEvent::Char {
                surface_id: surface_id.clone(),
                ch: 'a',
            },
            DevWindowEvent::TextInput {
                surface_id: surface_id.clone(),
                text: Arc::from("a"),
            },
            DevWindowEvent::TextDelete {
                surface_id: surface_id.clone(),
                before_bytes: 1,
                after_bytes: 0,
            },
            pending.take_edit(surface_id.clone()).unwrap(),
        ];
        let mut events = Vec::new();
        for event in keyboard_events {
            events.push(QueuedInputEvent {
                seat_id: Some(seat_id.clone()),
                event: event.clone(),
            });
            events.push(QueuedInputEvent {
                seat_id: None,
                event,
            });
        }
        let mut focus = Some(surface_id.clone());
        let mut mods = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let mut repeat = Some(KeyboardRepeatState {
            surface_id,
            raw_code: 38,
            key: "a".to_string(),
            mods: KeyMods::default(),
            text: Some(Arc::from("a")),
            next_at: Instant::now(),
            interval: Duration::from_millis(30),
        });

        cancel_keyboard_input_state_for_seat(
            Some(&seat_id),
            &mut focus,
            &mut mods,
            &mut repeat,
            &mut events,
        );

        assert!(focus.is_none());
        assert!(!mods.ctrl);
        assert!(repeat.is_none());
        assert_eq!(events.len(), 6);
        assert!(events.iter().all(|event| event.seat_id.is_none()));
        assert!(events.iter().all(|event| is_keyboard_event(&event.event)));
        assert!(pending.is_empty());
    }

    #[test]
    fn seat_scoped_surface_cancellation_preserves_another_seat_queue() {
        let seat_id = ObjectId::null();
        let mut pointer_focus = Some(Arc::from("panel") as Arc<str>);
        let mut keyboard_focus = None;
        let mut keyboard_mods = Modifiers::default();
        let mut keyboard_repeat = None;
        let mut touch_surfaces = HashMap::new();
        let mut gesture_surface = Some(Arc::from("panel") as Arc<str>);
        let mut gesture_kind = Some(GestureKind::Swipe);
        let mut events = vec![
            QueuedInputEvent {
                seat_id: Some(seat_id.clone()),
                event: DevWindowEvent::PointerMove {
                    surface_id: Arc::from("panel"),
                    x: 1.0,
                    y: 2.0,
                },
            },
            QueuedInputEvent {
                // A second live seat may target the same surface. Its queued
                // event must not be discarded by the first seat's teardown.
                seat_id: None,
                event: DevWindowEvent::PointerMove {
                    surface_id: Arc::from("panel"),
                    x: 3.0,
                    y: 4.0,
                },
            },
        ];

        cancel_surface_input_state_for_seat(
            Some(&seat_id),
            "panel",
            &mut pointer_focus,
            &mut keyboard_focus,
            &mut keyboard_mods,
            &mut keyboard_repeat,
            &mut touch_surfaces,
            &mut gesture_surface,
            &mut gesture_kind,
            &mut events,
        );

        assert!(pointer_focus.is_none());
        assert!(gesture_surface.is_none());
        assert!(gesture_kind.is_none());
        assert!(events.iter().any(|queued| {
            queued.seat_id.is_none()
                && matches!(
                    &queued.event,
                    DevWindowEvent::PointerMove { x, y, .. } if (*x, *y) == (3.0, 4.0)
                )
        }));
        assert!(events.iter().any(|queued| {
            queued.seat_id.as_ref() == Some(&seat_id)
                && matches!(&queued.event, DevWindowEvent::PointerLeave { .. })
        }));
        assert!(events.iter().any(|queued| {
            queued.seat_id.as_ref() == Some(&seat_id)
                && matches!(
                    &queued.event,
                    DevWindowEvent::GestureSwipeEnd {
                        cancelled: true,
                        ..
                    }
                )
        }));
    }

    #[test]
    fn pointer_cancellation_preserves_leave_from_previous_surface() {
        let mut focus = Some(Arc::from("popup"));
        let mut events = vec![
            DevWindowEvent::PointerLeave {
                surface_id: Arc::from("bar"),
            },
            DevWindowEvent::PointerMove {
                surface_id: Arc::from("popup"),
                x: 5.0,
                y: 7.0,
            },
        ];
        cancel_pointer_input_state(&mut focus, &mut None, &mut None, &mut events);
        assert!(matches!(
            events.as_slice(),
            [
                DevWindowEvent::PointerLeave { surface_id: old },
                DevWindowEvent::PointerLeave { surface_id: new }
            ] if &**old == "bar" && &**new == "popup"
        ));
    }

    #[test]
    fn pointer_capability_cancellation_emits_leave_and_gesture_end() {
        let mut pointer_focus = Some(Arc::from("panel") as Arc<str>);
        let mut gesture_surface = Some(Arc::from("panel") as Arc<str>);
        let mut gesture_kind = Some(GestureKind::Pinch);
        let mut events = vec![
            DevWindowEvent::PointerMove {
                surface_id: Arc::from("panel"),
                x: 1.0,
                y: 2.0,
            },
            DevWindowEvent::GesturePinchUpdate {
                surface_id: Arc::from("other"),
                dx: 1.0,
                dy: 2.0,
                scale: 1.0,
                rotation: 0.0,
            },
            DevWindowEvent::Key {
                surface_id: Arc::from("other"),
                event: DevWindowKeyEvent::Pressed("a".to_string(), KeyMods::default()),
            },
        ];

        cancel_pointer_input_state(
            &mut pointer_focus,
            &mut gesture_surface,
            &mut gesture_kind,
            &mut events,
        );

        assert!(pointer_focus.is_none());
        assert!(gesture_surface.is_none());
        assert!(gesture_kind.is_none());
        assert_eq!(
            events
                .iter()
                .filter(|event| is_pointer_event(event))
                .count(),
            2,
            "only the synthetic leave and gesture end should remain"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::PointerLeave { surface_id } if surface_id.as_ref() == "panel"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::GesturePinchEnd { surface_id, cancelled }
                if surface_id.as_ref() == "panel" && *cancelled
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::Key { surface_id, .. } if surface_id.as_ref() == "other"
        )));
    }

    #[test]
    fn keyboard_capability_cancellation_drops_key_events_and_repeat() {
        let mut keyboard_focus = Some(Arc::from("panel") as Arc<str>);
        let mut keyboard_mods = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let mut keyboard_repeat = Some(KeyboardRepeatState {
            surface_id: Arc::from("panel"),
            raw_code: 38,
            key: "a".to_string(),
            mods: KeyMods::default(),
            text: Some(Arc::from("a")),
            next_at: Instant::now(),
            interval: Duration::from_millis(30),
        });
        let mut events = vec![
            DevWindowEvent::Key {
                surface_id: Arc::from("panel"),
                event: DevWindowKeyEvent::Pressed("a".to_string(), KeyMods::default()),
            },
            DevWindowEvent::Char {
                surface_id: Arc::from("panel"),
                ch: 'a',
            },
            DevWindowEvent::PointerMove {
                surface_id: Arc::from("other"),
                x: 1.0,
                y: 2.0,
            },
        ];

        cancel_keyboard_input_state(
            &mut keyboard_focus,
            &mut keyboard_mods,
            &mut keyboard_repeat,
            &mut events,
        );

        assert!(keyboard_focus.is_none());
        assert!(keyboard_repeat.is_none());
        assert!(!keyboard_mods.ctrl);
        assert!(!events.iter().any(is_keyboard_event));
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::PointerMove { surface_id, .. } if surface_id.as_ref() == "other"
        )));
    }

    #[test]
    fn touch_capability_cancellation_emits_one_cancel_per_surface() {
        let mut touch_surfaces = HashMap::from([
            (1, Arc::from("panel") as Arc<str>),
            (2, Arc::from("panel") as Arc<str>),
            (3, Arc::from("other") as Arc<str>),
        ]);
        let mut events = vec![
            DevWindowEvent::TouchMove {
                surface_id: Arc::from("panel"),
                id: 1,
                x: 1.0,
                y: 2.0,
            },
            DevWindowEvent::TouchUp {
                surface_id: Arc::from("other"),
                id: 3,
            },
            DevWindowEvent::Key {
                surface_id: Arc::from("other"),
                event: DevWindowKeyEvent::Pressed("a".to_string(), KeyMods::default()),
            },
        ];

        cancel_touch_input_state(&mut touch_surfaces, &mut events);

        assert!(touch_surfaces.is_empty());
        assert_eq!(
            events.iter().filter(|event| is_touch_event(event)).count(),
            2,
            "only one cancellation per owned surface should remain"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            DevWindowEvent::Key { surface_id, .. } if surface_id.as_ref() == "other"
        )));
        let cancelled_surfaces: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                DevWindowEvent::TouchCancel { surface_id } => Some(surface_id.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(cancelled_surfaces, ["other", "panel"]);
    }
}

#[cfg(test)]
mod text_input_tests {
    use super::*;

    #[test]
    fn surface_teardown_clears_text_input_ownership_and_pending_edit() {
        let mut text_input_surface = Some(Arc::from("panel") as Arc<str>);
        let mut pending = PendingTextInput {
            preedit: Some(Some(Arc::from("候"))),
            preedit_cursor_begin: 0,
            preedit_cursor_end: 3,
            commit: Some(Arc::from("候")),
            before_bytes: 3,
            after_bytes: 1,
            preedit_shown: true,
        };
        let mut enabled = true;
        let mut applied = Some(TextInputState::new("A🙂B", 5, 5));

        clear_text_input_for_surface(
            "panel",
            &mut text_input_surface,
            &mut pending,
            &mut enabled,
            &mut applied,
        );

        assert!(text_input_surface.is_none());
        assert!(pending.is_empty());
        assert!(!enabled);
        assert!(applied.is_none());
    }

    #[test]
    fn surface_teardown_preserves_another_surface_text_input_transaction() {
        let mut text_input_surface = Some(Arc::from("other") as Arc<str>);
        let mut pending = PendingTextInput {
            preedit: Some(Some(Arc::from("候"))),
            ..PendingTextInput::default()
        };
        let mut enabled = true;
        let mut applied = Some(TextInputState::new("other", 0, 0));

        clear_text_input_for_surface(
            "panel",
            &mut text_input_surface,
            &mut pending,
            &mut enabled,
            &mut applied,
        );

        assert_eq!(text_input_surface.as_deref(), Some("other"));
        assert!(!pending.is_empty());
        assert!(enabled);
        assert!(applied.is_some());
    }

    #[test]
    fn surface_teardown_clears_only_its_published_text_input_state() {
        let mut published = Some((
            Arc::from("panel") as Arc<str>,
            TextInputState::new("panel", 6, 6),
        ));
        clear_text_input_state_for_surface("panel", &mut published);
        assert!(published.is_none());

        let mut published = Some((
            Arc::from("other") as Arc<str>,
            TextInputState::new("other", 5, 5),
        ));
        clear_text_input_state_for_surface("panel", &mut published);
        assert_eq!(
            published
                .as_ref()
                .map(|(surface_id, _)| surface_id.as_ref()),
            Some("other")
        );
    }

    #[test]
    fn pending_text_input_events_commit_as_one_atomic_edit() {
        let mut pending = PendingTextInput {
            preedit: Some(Some(Arc::from("候"))),
            preedit_cursor_begin: 0,
            preedit_cursor_end: 3,
            commit: Some(Arc::from("候")),
            before_bytes: 4,
            after_bytes: 1,
            preedit_shown: false,
        };

        let event = pending
            .take_edit(Arc::from("launcher"))
            .expect("pending edit");
        assert!(matches!(
            event,
            DevWindowEvent::TextInputEdit {
                surface_id,
                preedit_present: true,
                preedit: Some(preedit),
                preedit_cursor_begin: 0,
                preedit_cursor_end: 3,
                commit: Some(commit),
                before_bytes: 4,
                after_bytes: 1,
            } if surface_id.as_ref() == "launcher"
                && preedit.as_ref() == "候"
                && commit.as_ref() == "候"
        ));
        assert!(pending.is_empty());
    }

    #[test]
    fn nullable_empty_preedit_is_preserved_as_an_update() {
        let mut pending = PendingTextInput {
            preedit: Some(None),
            ..PendingTextInput::default()
        };

        let event = pending
            .take_edit(Arc::from("launcher"))
            .expect("preedit clear edit");
        assert!(matches!(
            event,
            DevWindowEvent::TextInputEdit {
                preedit_present: true,
                preedit: None,
                commit: None,
                before_bytes: 0,
                after_bytes: 0,
                ..
            }
        ));
        assert!(pending.is_empty());
    }

    fn preedit_of(event: Option<DevWindowEvent>) -> Option<(bool, Option<String>)> {
        match event? {
            DevWindowEvent::TextInputEdit {
                preedit_present,
                preedit,
                ..
            } => Some((preedit_present, preedit.map(|text| text.to_string()))),
            other => panic!("expected a text-input edit, got {other:?}"),
        }
    }

    #[test]
    fn leaving_with_a_visible_preedit_clears_it_once() {
        let surface: Arc<str> = Arc::from("launcher");
        let mut pending = PendingTextInput {
            preedit: Some(Some(Arc::from("候"))),
            ..PendingTextInput::default()
        };
        assert_eq!(
            preedit_of(pending.take_edit(surface.clone())),
            Some((true, Some("候".to_string())))
        );
        pending.commit = Some(Arc::from("unfinished"));

        let cleared = pending.cancel(surface.clone());

        assert!(matches!(
            &cleared,
            Some(DevWindowEvent::TextInputEdit { commit: None, .. })
        ));
        assert_eq!(preedit_of(cleared), Some((true, None)));
        assert!(pending.cancel(surface).is_none());
    }

    #[test]
    fn an_empty_done_group_clears_a_visible_preedit() {
        let surface: Arc<str> = Arc::from("launcher");
        let mut pending = PendingTextInput {
            preedit: Some(Some(Arc::from("候"))),
            ..PendingTextInput::default()
        };
        pending.take_edit(surface.clone());

        assert_eq!(preedit_of(pending.take_edit(surface.clone())), Some((true, None)));
        assert!(pending.take_edit(surface).is_none());
    }

    #[test]
    fn a_masked_input_leaves_text_input_disabled() {
        let plain = TextInputState::new("user", 4, 4);
        let masked = (
            Arc::from("lock") as Arc<str>,
            TextInputState::new("", 0, 0).with_masked(true),
        );
        assert_eq!(
            text_input_update(Some("lock"), None, Some(&masked)),
            TextInputUpdate::Unchanged
        );
        assert_eq!(
            text_input_update(Some("lock"), Some(&plain), Some(&masked)),
            TextInputUpdate::Disable
        );
    }

    #[test]
    fn a_moved_caret_is_published_without_a_text_change() {
        let state = TextInputState::new("user", 4, 4);
        let moved = (
            Arc::from("launcher") as Arc<str>,
            state.clone().with_caret(Some(crate::TextInputCaret {
                x: 12,
                y: 8,
                width: 1,
                height: 16,
            })),
        );
        assert_eq!(
            text_input_update(Some("launcher"), Some(&state), Some(&moved)),
            TextInputUpdate::Publish(&moved.1)
        );
        assert_eq!(
            text_input_update(Some("launcher"), Some(&moved.1), Some(&moved)),
            TextInputUpdate::Unchanged
        );
        assert_eq!(
            text_input_update(Some("bar"), None, Some(&moved)),
            TextInputUpdate::Unchanged
        );
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState, SeatState];
}

use super::backend::{PopupFocusGrab, WaylandRole};
use super::state::{FrameCallbackData, GestureKind, HeldKeys, clear_repeat_for_key};
use super::state::{PendingTextInput, clear_text_input_for_surface};
use super::*;
use std::{borrow::Cow, sync::Arc};

impl Dispatch<wl_callback::WlCallback, FrameCallbackData> for State {
    fn event(
        state: &mut Self,
        _callback: &wl_callback::WlCallback,
        event: wl_callback::Event,
        data: &FrameCallbackData,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.complete_frame_callback(data);
        }
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        let Some(entry) = self
            .surfaces
            .values_mut()
            .find(|entry| entry.wl_surface() == surface)
        else {
            return;
        };
        // When wp_fractional_scale_v1 is bound for this surface, prefer its
        // more precise preferred_scale events over the deprecated integer path.
        if entry.fractional_scale.is_some() {
            return;
        }
        // Clamp to 1..=3 to prevent extreme scale values from
        // malicious compositors that could cause zero-size or overflow buffers.
        let new_scale = new_factor.clamp(1, 3) as f32;
        if (entry.scale - new_scale).abs() > f32::EPSILON {
            entry.scale = new_scale;
            entry.needs_full_redraw = true;
            tracing::info!(
                scale = new_scale,
                surface_width = entry.width,
                surface_height = entry.height,
                "scale_factor_changed: integer scale update triggered full redraw"
            );
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        // Every frame request carries `FrameCallbackData`, whose dispatch
        // above matches the callback to the commit it belongs to.
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        // Track which output this surface actually landed on so size
        // resolution (spanning-bar clamp, dynamic-size fallback) can use that
        // output's geometry instead of an arbitrary "first enumerated output"
        // guess. Layer surfaces are created with `output: None` (compositor
        // picks one), so this event is the only way to learn which output it
        // chose — critical on multi-monitor setups where outputs differ in
        // size (a wrong-output guess previously clamped spanning bars to a
        // smaller monitor's width even when placed on a larger one).
        if let Some((surface_id, entry)) = self
            .surfaces
            .iter_mut()
            .find(|(_, entry)| entry.wl_surface() == surface)
        {
            tracing::debug!(surface_id = surface_id.as_str(), "wl_surface::enter fired");
            if entry.enter_output(output.clone()) {
                // A first buffer may have been committed while the compositor
                // still considered the surface off-screen.
                if self.idle_inhibition_enabled {
                    self.last_inhibition_retry = None;
                    entry.renew_idle_inhibitor(self.idle_inhibit_manager.as_ref(), &self.qh);
                }
                tracing::debug!(
                    surface_id = surface_id.as_str(),
                    output_generation = entry.surface_generation().output,
                    "wl_surface::enter updated output generation"
                );
            }
        }
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        if let Some((surface_id, entry)) = self
            .surfaces
            .iter_mut()
            .find(|(_, entry)| entry.wl_surface() == surface)
            && entry.leave_output(output)
        {
            tracing::debug!(
                surface_id = surface_id.as_str(),
                output_generation = entry.surface_generation().output,
                "wl_surface::leave cleared output membership"
            );
        }
    }
}

impl State {
    pub(super) fn forget_output_sizes(&mut self) {
        if let Ok(sizes) = self.output_sizes.get_mut() {
            sizes.clear();
        }
        self.outputs_revision = self.outputs_revision.wrapping_add(1);
    }

    /// Remember the output a surface receiving pointer or keyboard focus is
    /// on, so on-demand surfaces can open where the user is working.
    pub(super) fn note_input_output(&mut self, surface_id: &str) {
        let name = self
            .surfaces
            .get(surface_id)
            .and_then(|entry| entry.active_output())
            .and_then(|output| self.output_state.info(output))
            .and_then(|info| info.name);
        if name.is_some() {
            self.input_output = name;
        }
    }

    /// The connected output with this connector name.
    pub(super) fn output_named(&self, name: &str) -> Option<wl_output::WlOutput> {
        self.output_state.outputs().find(|output| {
            self.output_state
                .info(output)
                .is_some_and(|info| info.name.as_deref() == Some(name))
        })
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        let id = self.surface_id_for_wl_surface(layer.wl_surface());
        if let Some(id) = id {
            tracing::debug!(
                "[focus] layer_shell: layer surface closed, releasing focus grab if active for surface_id={id}"
            );
            let removed = self.teardown_surface_tree_after_compositor_event(&id);
            for removed_id in removed {
                if removed_id == id.as_ref() {
                    self.lifecycle_events.push(SurfaceLifecycleEvent::Closed {
                        surface_id: removed_id,
                    });
                } else {
                    self.lifecycle_events
                        .push(SurfaceLifecycleEvent::Dismissed {
                            surface_id: removed_id,
                        });
                }
            }
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let entry = self
            .surfaces
            .values_mut()
            .find(|entry| entry.wl_surface() == layer.wl_surface());
        if let Some(entry) = entry {
            let was_configured = entry.configured;
            let old_size = (entry.width, entry.height);
            let (w, h) = configure.new_size;
            if w > 0 {
                entry.width = w;
            }
            if h > 0 {
                entry.height = h;
            }
            entry.configured_axes = (w > 0, h > 0);
            entry.accept_configure();
            if was_configured {
                if (entry.width, entry.height) != old_size {
                    entry.needs_full_redraw = true;
                } else {
                    entry.pending_ack_commit = true;
                }
            }
            tracing::debug!(
                requested = ?entry.cfg.surface_size(),
                configured = ?(w, h),
                "layer_shell: layer configure applied"
            );
        }
    }
}

impl WindowHandler for State {
    /// The user asked to close the window (title-bar button, compositor
    /// keybind). Per xdg-shell this is a *request*, not a destruction: the
    /// surface stays alive until the client drops it. Record it and let the
    /// shell decide — a module may want to run teardown, or keep the surface
    /// mapped. Dropping the `Window` here would destroy a live component's
    /// compositor object behind its back.
    fn request_close(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, window: &Window) {
        if let Some(id) = self.surface_id_for_wl_surface(window.wl_surface()) {
            tracing::debug!("layer_shell: close requested for window surface_id={id}");
            self.close_requests.push(id.to_string());
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        let target = window.wl_surface().clone();
        let Some((surface_id, entry)) = self
            .surfaces
            .iter_mut()
            .find(|(_, entry)| entry.wl_surface() == &target)
        else {
            return;
        };

        // A toplevel configure with no size means "pick your own", which is the
        // usual first configure — leave the CSS-measured size in place. A sized
        // configure is binding: the compositor (tiling layout, maximize,
        // fullscreen, interactive resize) has decided, and content must lay out
        // into it. This is the inverse of the layer-shell direction, where the
        // client's measured size is the request.
        let (width, height) = configure.new_size;
        let size = match (width, height) {
            (Some(width), Some(height)) => Some((width.get(), height.get())),
            _ => None,
        };
        if let Some((width, height)) = size {
            entry.width = width;
            entry.height = height;
        }
        // The states are the compositor's answer to "what is this window now" —
        // they arrive on every configure, including ones with no size. The shell
        // projects them onto the surface tree as CSS state so a module can lay
        // out differently when it fills the output than when it floats.
        let states = WindowStates {
            maximized: configure.is_maximized(),
            fullscreen: configure.is_fullscreen(),
            activated: configure.is_activated(),
            tiled: configure.is_tiled_top()
                || configure.is_tiled_bottom()
                || configure.is_tiled_left()
                || configure.is_tiled_right(),
        };
        if let WaylandRole::Window(role) = &mut entry.role {
            role.compositor_size = size;
            role.states = states;
        }
        entry.accept_configure();
        entry.needs_full_redraw = true;
        tracing::debug!(
            surface_id = surface_id.as_str(),
            ?size,
            ?states,
            "layer_shell: window configure applied"
        );
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _c: &Connection, _q: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        let seat_id = seat.id();
        if self.input_seats.contains_key(&seat_id) {
            return;
        }
        self.input_seat_order.push(seat_id.clone());
        self.input_seats
            .insert(seat_id, super::state::SeatInputState::new(seat.clone()));
        self.ensure_text_input_for_seat(&seat);
        self.ensure_idle_notification_for_seat(&seat);
    }

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: SeatCapability,
    ) {
        let seat_id = seat.id();
        if !self.input_seats.contains_key(&seat_id) {
            self.input_seat_order.push(seat_id.clone());
            self.input_seats.insert(
                seat_id.clone(),
                super::state::SeatInputState::new(seat.clone()),
            );
        }
        self.ensure_text_input_for_seat(&seat);
        self.ensure_idle_notification_for_seat(&seat);
        self.activation_seat = Some(seat_id.clone());
        if capability == SeatCapability::Pointer
            && self
                .input_seats
                .get(&seat_id)
                .is_some_and(|input| input.pointer.is_none())
        {
            self.transfers.add_seat(&seat, qh);
            let cursor_surface = self.compositor_state.create_surface(qh);
            let pointer = self.seat_state.get_pointer_with_theme(
                qh,
                &seat,
                self.shm.wl_shm(),
                cursor_surface,
                ThemeSpec::default(),
            );
            match pointer {
                Ok(ptr) => {
                    tracing::debug!("[hover] layer_shell: pointer capability acquired");
                    let pointer_id = ptr.pointer().id();
                    let mut gesture_handles = None;
                    if let Some(gestures) = self.pointer_gestures.as_ref() {
                        let wl_ptr = ptr.pointer();
                        let swipe = gestures.get_swipe_gesture(wl_ptr, qh, GlobalData);
                        let pinch = gestures.get_pinch_gesture(wl_ptr, qh, GlobalData);
                        let hold = gestures.get_hold_gesture(wl_ptr, qh, GlobalData);
                        self.swipe_seats.insert(swipe.id(), seat_id.clone());
                        self.pinch_seats.insert(pinch.id(), seat_id.clone());
                        self.hold_seats.insert(hold.id(), seat_id.clone());
                        gesture_handles = Some((swipe, pinch, hold));
                    }
                    self.pointer_seats.insert(pointer_id, seat_id.clone());
                    if let Some(input) = self.input_seats.get_mut(&seat_id) {
                        input.pointer = Some(ptr);
                        if let Some((swipe, pinch, hold)) = gesture_handles {
                            input.gesture_swipe = Some(swipe);
                            input.gesture_pinch = Some(pinch);
                            input.gesture_hold = Some(hold);
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        "[hover] layer_shell: failed to acquire pointer capability for seat={:?}: {error}",
                        seat_id
                    );
                }
            }
        }
        if capability == SeatCapability::Touch
            && self
                .input_seats
                .get(&seat_id)
                .is_some_and(|input| input.touch.is_none())
            && let Ok(touch) = self.seat_state.get_touch(qh, &seat)
        {
            self.touch_seats.insert(touch.id(), seat_id.clone());
            if let Some(input) = self.input_seats.get_mut(&seat_id) {
                input.touch = Some(touch);
            }
        }
        if capability == SeatCapability::Keyboard
            && self
                .input_seats
                .get(&seat_id)
                .is_some_and(|input| input.keyboard.is_none())
            && let Ok(kbd) = self.seat_state.get_keyboard(qh, &seat, None)
        {
            self.keyboard_seats.insert(kbd.id(), seat_id.clone());
            if let Some(input) = self.input_seats.get_mut(&seat_id) {
                input.keyboard = Some(kbd);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: SeatCapability,
    ) {
        let seat_id = seat.id();
        if capability == SeatCapability::Pointer {
            self.transfers.remove_seat(&seat_id);
            self.cancel_pointer_input_for_seat(&seat_id);
            if let Some(input) = self.input_seats.get_mut(&seat_id) {
                if let Some(gesture) = input.gesture_swipe.take() {
                    self.swipe_seats.remove(&gesture.id());
                    gesture.destroy();
                }
                if let Some(gesture) = input.gesture_pinch.take() {
                    self.pinch_seats.remove(&gesture.id());
                    gesture.destroy();
                }
                if let Some(gesture) = input.gesture_hold.take() {
                    self.hold_seats.remove(&gesture.id());
                    gesture.destroy();
                }
                if let Some(pointer) = input.pointer.take() {
                    self.pointer_seats.remove(&pointer.pointer().id());
                }
            }
        }
        if capability == SeatCapability::Touch {
            self.cancel_touch_input_for_seat(&seat_id);
            if let Some(input) = self.input_seats.get_mut(&seat_id)
                && let Some(touch) = input.touch.take()
            {
                self.touch_seats.remove(&touch.id());
                touch.release();
            }
        }
        if capability == SeatCapability::Keyboard {
            self.cancel_keyboard_input_for_seat(&seat_id);
            self.release_focus_grab_for_seat_teardown(&seat_id);
            if let Some(input) = self.input_seats.get_mut(&seat_id)
                && let Some(keyboard) = input.keyboard.take()
            {
                self.keyboard_seats.remove(&keyboard.id());
                keyboard.release();
            }
        }
    }

    fn remove_seat(&mut self, _c: &Connection, _q: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        let seat_id = seat.id();
        self.transfers.remove_seat(&seat_id);
        self.drop_idle_notification_for_seat(&seat_id);
        self.cancel_all_input_for_seat(&seat_id);
        self.release_focus_grab_for_seat_teardown(&seat_id);
        let text_input = self
            .input_seats
            .get_mut(&seat_id)
            .and_then(|input| {
                let cleared = input
                    .text_input_surface
                    .take()
                    .and_then(|surface_id| input.text_input_pending.cancel(surface_id));
                Some((input.text_input.take()?, cleared))
            });
        if let Some((text_input, cleared)) = text_input {
            if let Some(cleared) = cleared {
                self.queue_event(&seat_id, cleared);
            }
            self.text_input_seats.remove(&text_input.id());
            text_input.destroy();
        }
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            if let Some(gesture) = input.gesture_swipe.take() {
                self.swipe_seats.remove(&gesture.id());
                gesture.destroy();
            }
            if let Some(gesture) = input.gesture_pinch.take() {
                self.pinch_seats.remove(&gesture.id());
                gesture.destroy();
            }
            if let Some(gesture) = input.gesture_hold.take() {
                self.hold_seats.remove(&gesture.id());
                gesture.destroy();
            }
            if let Some(pointer) = input.pointer.take() {
                self.pointer_seats.remove(&pointer.pointer().id());
            }
            if let Some(touch) = input.touch.take() {
                self.touch_seats.remove(&touch.id());
                touch.release();
            }
            if let Some(keyboard) = input.keyboard.take() {
                self.keyboard_seats.remove(&keyboard.id());
                keyboard.release();
            }
        }
        self.input_seats.remove(&seat_id);
        self.input_seat_order.retain(|id| id != &seat_id);
        if self.activation_seat.as_ref() == Some(&seat_id) {
            self.activation_seat = self.input_seat_order.last().cloned();
        }
    }
}

// A parent and its popup share one hover path. Deliver the old leave before
// entering the next surface, even if the compositor's leave was dropped.
// A delayed leave must not clear the new path or start a second hide timer.
fn pointer_focus_departure(
    focus: &mut Option<Arc<str>>,
    surface: &Arc<str>,
    event: &PointerEventKind,
) -> Option<Arc<str>> {
    match event {
        PointerEventKind::Enter { .. } if focus.as_ref() != Some(surface) => {
            focus.replace(surface.clone())
        }
        PointerEventKind::Leave { .. } if focus.as_ref() == Some(surface) => focus.take(),
        _ => None,
    }
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _qh: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let Some(seat_id) = self.seat_id_for_pointer(pointer) else {
            tracing::warn!(
                "[hover] layer_shell: dropping pointer frame for unknown wl_pointer id={:?}",
                pointer.id()
            );
            return;
        };
        for event in events {
            let Some(surface_id) = self.surface_id_for_wl_surface(&event.surface) else {
                tracing::debug!(
                    "[hover] layer_shell: dropping pointer event for unknown wl_surface id={:?} kind={:?}",
                    event.surface.id(),
                    event.kind
                );
                continue;
            };
            self.transfers.pointer(&seat_id, &surface_id, event);
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Leave { .. } => {
                    let Some(input) = self.input_seats.get_mut(&seat_id) else {
                        continue;
                    };
                    if let Some(previous) =
                        pointer_focus_departure(&mut input.pointer_focus, &surface_id, &event.kind)
                    {
                        tracing::debug!("[hover] layer_shell: pointer leave surface_id={previous}");
                        self.pointer_left_surface(&seat_id, previous);
                    }
                    if matches!(event.kind, PointerEventKind::Leave { .. }) {
                        continue;
                    }
                    tracing::debug!("[hover] layer_shell: pointer enter surface_id={surface_id}");
                    self.note_input_output(&surface_id);
                    if let Some(pointer) = self
                        .input_seats
                        .get(&seat_id)
                        .and_then(|input| input.pointer.as_ref())
                        && let Err(error) = pointer.set_cursor(conn, self.pointer_cursor)
                    {
                        tracing::debug!(
                            "[hover] layer_shell: failed to set cursor on enter: {error}"
                        );
                    }
                    // Emit a synthetic PointerMove at the entry coordinates so the shell
                    // cancels any pending hover-bridge hide immediately on entry rather
                    // than waiting for the first motion event.
                    let (x, y) = (event.position.0 as f32, event.position.1 as f32);
                    self.queue_event(&seat_id, DevWindowEvent::PointerMove { surface_id, x, y });
                }
                PointerEventKind::Motion { .. } => {
                    let (x, y) = (event.position.0 as f32, event.position.1 as f32);
                    tracing::trace!(
                        "[hover] layer_shell: pointer motion surface_id={surface_id} x={x:.1} y={y:.1}"
                    );
                    self.move_pointer_focus(&seat_id, &surface_id);
                    self.queue_event(&seat_id, DevWindowEvent::PointerMove { surface_id, x, y });
                }
                PointerEventKind::Press { button, serial, .. } => {
                    self.move_pointer_focus(&seat_id, &surface_id);
                    self.hold_press(&seat_id, &surface_id, event);
                    let (x, y) = (event.position.0 as f32, event.position.1 as f32);
                    tracing::debug!(
                        "[hover] layer_shell: pointer press surface_id={surface_id} button={button} x={x:.1} y={y:.1}"
                    );
                    self.queue_event(
                        &seat_id,
                        DevWindowEvent::PointerButtonWithIdentity {
                            surface_id,
                            x,
                            y,
                            button,
                            pressed: true,
                            identity: crate::PointerButtonIdentity {
                                seat_id: seat_id.protocol_id(),
                                serial,
                            },
                        },
                    );
                }
                PointerEventKind::Release { button, .. } => {
                    let (x, y) = (event.position.0 as f32, event.position.1 as f32);
                    tracing::debug!(
                        "[hover] layer_shell: pointer release surface_id={surface_id} button={button} x={x:.1} y={y:.1}"
                    );
                    self.queue_event(
                        &seat_id,
                        DevWindowEvent::PointerButton {
                            surface_id,
                            x,
                            y,
                            button,
                            pressed: false,
                        },
                    );
                }
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    source,
                    ..
                } => {
                    self.move_pointer_focus(&seat_id, &surface_id);
                    if let Some(event) =
                        axis_event(surface_id, event.position, &horizontal, &vertical, source)
                    {
                        tracing::debug!(?source, ?event, "Wayland pointer axis input");
                        self.queue_event(&seat_id, event);
                    }
                }
            }
        }
    }
}

/// The scroll event for one `wl_pointer` axis frame, or `None` for a frame
/// without motion such as a lone `axis_stop`.
///
/// Only the `finger` source is a touchpad pan in logical pixels. Every other
/// source, and a compositor that names none, is wheel motion in axis units.
/// Natural scrolling arrives already inverted.
fn axis_event(
    surface_id: Arc<str>,
    position: (f64, f64),
    horizontal: &AxisScroll,
    vertical: &AxisScroll,
    source: Option<wl_pointer::AxisSource>,
) -> Option<DevWindowEvent> {
    let (x, y) = (position.0 as f32, position.1 as f32);
    let dx = normalized_axis_delta(horizontal.absolute, horizontal.discrete);
    let dy = normalized_axis_delta(vertical.absolute, vertical.discrete);
    if dx.abs() <= f32::EPSILON && dy.abs() <= f32::EPSILON {
        return None;
    }
    Some(if source == Some(wl_pointer::AxisSource::Finger) {
        DevWindowEvent::TwoFingerScroll { surface_id, x, y, dx, dy }
    } else {
        DevWindowEvent::Scroll { surface_id, x, y, dx, dy }
    })
}

/// Convert SCTK's axis payload into MESH's direction convention (positive is
/// up/left). Compositors normally provide the continuous `absolute` value,
/// but the protocol also permits step-only axis frames. Dropping those frames
/// makes some pointer devices appear completely inert to component handlers.
fn normalized_axis_delta(absolute: f64, discrete: i32) -> f32 {
    let protocol_delta = if absolute.is_finite() && absolute.abs() > f64::EPSILON {
        absolute as f32
    } else {
        discrete as f32 * mesh_core_wayland::WHEEL_AXIS_UNITS_PER_DETENT
    };
    -protocol_delta
}

impl ActivationHandler for State {
    type RequestData = RequestData;

    fn new_token(&mut self, token: String, data: &Self::RequestData) {
        let Some(activation) = self.activation_state.as_ref() else {
            return;
        };
        let Some(surface) = data.surface.as_ref() else {
            return;
        };
        tracing::debug!("[focus] layer_shell: activating surface via xdg-activation");
        activation.activate::<State>(surface, token);
    }
}

impl Dispatch<HyprlandFocusGrabManagerV1, GlobalData, State> for State {
    fn event(
        _: &mut State,
        _: &HyprlandFocusGrabManagerV1,
        _: hyprland_focus_grab_manager_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("hyprland_focus_grab_manager_v1 has no events");
    }
}

impl Dispatch<ExtIdleNotifierV1, GlobalData, State> for State {
    fn event(
        _: &mut State,
        _: &ExtIdleNotifierV1,
        _: ext_idle_notifier_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("ext_idle_notifier_v1 has no events");
    }
}

impl Dispatch<ExtIdleNotificationV1, super::state::SeatId, State> for State {
    fn event(
        state: &mut State,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        seat_id: &super::state::SeatId,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let idle = match event {
            ext_idle_notification_v1::Event::Idled => true,
            ext_idle_notification_v1::Event::Resumed => false,
            _ => return,
        };
        if let Some((_, seat_idle)) = state.idle_notifications.get_mut(seat_id) {
            *seat_idle = idle;
        }
    }
}

impl Dispatch<WpPresentation, GlobalData, State> for State {
    fn event(
        state: &mut State,
        _: &WpPresentation,
        event: wp_presentation::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.presentation_clock = Some(clk_id);
        }
    }
}

fn monotonic_presentation_time(
    timestamp: Option<(u32, std::time::Duration)>,
    committed_at: Instant,
    received_at: Instant,
    monotonic_now: std::time::Duration,
) -> Option<Instant> {
    let (clock, timestamp) = timestamp?;
    if clock != rustix::time::ClockId::Monotonic as u32 {
        return None;
    }
    let presented = received_at.checked_sub(monotonic_now.checked_sub(timestamp)?)?;
    (presented >= committed_at).then_some(presented)
}

impl Dispatch<WpPresentationFeedback, super::state::PresentationFeedbackData, State> for State {
    fn event(
        state: &mut State,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        data: &super::state::PresentationFeedbackData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let (refresh_nanos, discarded, presentation_timestamp) = match event {
            wp_presentation_feedback::Event::Presented { refresh, tv_sec_hi, tv_sec_lo, tv_nsec, .. } => {
                let seconds = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                let timestamp = state.presentation_clock
                    .filter(|_| tv_nsec < 1_000_000_000)
                    .map(|clock| (clock, std::time::Duration::new(seconds, tv_nsec)));
                (refresh, false, timestamp)
            }
            wp_presentation_feedback::Event::Discarded => (0, true, None),
            _ => return,
        };
        let received_at = Instant::now();
        let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        let presented_at = monotonic_presentation_time(
            presentation_timestamp, data.committed_at, received_at,
            std::time::Duration::new(now.tv_sec as u64, now.tv_nsec as u32),
        );
        if state.presentation_samples.len() >= super::state::MAX_PRESENTATION_SAMPLES {
            state.presentation_samples.pop_front();
        }
        state
            .presentation_samples
            .push_back(super::state::PresentationSample {
                surface_id: data.surface_id.clone(),
                submitted_at: data.submitted_at,
                origins: data.origins.clone(),
                committed_at: data.committed_at,
                presentation_timestamp,
                presented_at,
                commit_to_event: received_at.duration_since(data.committed_at),
                refresh_nanos,
                discarded,
            });
    }
}

impl Dispatch<WpViewporter, GlobalData, State> for State {
    fn event(
        _: &mut State,
        _: &WpViewporter,
        _: wp_viewporter::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("wp_viewporter has no events");
    }
}

impl Dispatch<WpFractionalScaleManagerV1, GlobalData, State> for State {
    fn event(
        _: &mut State,
        _: &WpFractionalScaleManagerV1,
        _: wp_fractional_scale_manager_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("wp_fractional_scale_manager_v1 has no events");
    }
}

impl Dispatch<HyprlandFocusGrabV1, (), State> for State {
    fn event(
        state: &mut State,
        grab: &HyprlandFocusGrabV1,
        event: hyprland_focus_grab_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(seat_id) = state.seat_id_for_focus_grab(grab) else {
            return;
        };
        if let hyprland_focus_grab_v1::Event::Cleared = event {
            tracing::debug!("[focus] layer_shell: compositor cleared focus grab");
            let surface_id = state
                .input_seats
                .get(&seat_id)
                .and_then(|input| input.focus_grab_surface_id.clone());
            if let Some(input) = state.input_seats.get_mut(&seat_id) {
                if let Some(grab) = input.focus_grab.take() {
                    state.focus_grab_seats.remove(&grab.id());
                    grab.destroy();
                }
                input.focus_grab_requested_at = None;
                input.focus_grab_surface_id = None;
            }
            if let Some(surface_id) = surface_id {
                state.reapply_surface_config(&surface_id);
            }
        }
    }
}

impl Dispatch<HyprlandFocusGrabV1, PopupFocusGrab, State> for State {
    fn event(
        state: &mut State,
        _: &HyprlandFocusGrabV1,
        event: hyprland_focus_grab_v1::Event,
        grab: &PopupFocusGrab,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let hyprland_focus_grab_v1::Event::Cleared = event else {
            return;
        };
        let surface_id = grab.surface_id.as_ref();
        tracing::debug!(
            "[popover] layer_shell: compositor cleared popup focus grab surface_id={surface_id}"
        );
        state.drop_held_press();
        if state.teardown_surface_after_compositor_event(surface_id) {
            state.lifecycle_events.push(SurfaceLifecycleEvent::Dismissed {
                surface_id: surface_id.to_string(),
            });
        }
    }
}

impl Dispatch<WpFractionalScaleV1, String, State> for State {
    fn event(
        state: &mut State,
        fractional_scale: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        surface_id: &String,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = event else {
            return;
        };
        // Clamp preferred_scale to 60..=480 (0.5x to 4.0x) to
        // prevent extreme values from a malicious compositor. Values outside
        // this range are silently ignored.
        let clamped = scale.clamp(60, 480);
        let new_scale = clamped as f32 / 120.0;
        if let Some(entry) = state.surfaces.get_mut(surface_id)
            && entry.fractional_scale.as_ref() == Some(fractional_scale)
            && (entry.scale - new_scale).abs() > f32::EPSILON
        {
            entry.scale = new_scale;
            entry.needs_full_redraw = true;
            tracing::info!(
                scale = new_scale,
                surface_id = surface_id.as_str(),
                "wp_fractional_scale_v1: preferred_scale update triggered full redraw"
            );
        }
    }
}

impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
        let Some(seat_id) = self.seat_id_for_keyboard(keyboard) else {
            return;
        };
        let focused = self.surface_id_for_wl_surface(surface);
        let release_grab = self.input_seats.get(&seat_id).is_some_and(|input| {
            if input.keyboard_focus != focused {
                // The previous focus is no longer eligible for repeats.
                // The mutable clear happens just below, outside this
                // predicate, to keep the seat lookup borrow short.
                true
            } else {
                false
            }
        });
        if release_grab {
            if let Some(input) = self.input_seats.get_mut(&seat_id) {
                input.keyboard_repeat = None;
            }
        }
        let grabbed = focused.as_ref().is_some_and(|surface_id| {
            self.input_seats
                .get(&seat_id)
                .and_then(|input| input.focus_grab_surface_id.as_deref())
                == Some(surface_id.as_ref())
        });
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.keyboard_focus = focused.clone();
        }
        if let Some(surface_id) = focused.clone() {
            tracing::debug!("[focus] layer_shell: keyboard enter surface_id={surface_id}");
            self.note_input_output(&surface_id);
            self.outside_dismissal.keyboard_entered();
            self.keyboard_hold_entered(&surface_id);
            self.queue_event(&seat_id, DevWindowEvent::KeyboardEnter { surface_id });
        }
        if let Some(surface_id) = focused
            && grabbed
        {
            tracing::debug!(
                "[focus] layer_shell: keyboard focus entered grabbed surface_id={surface_id}; releasing focus grab"
            );
            self.release_surface_focus_grab_for_seat(&seat_id, &surface_id, true);
        }
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
        let Some(seat_id) = self.seat_id_for_keyboard(keyboard) else {
            return;
        };
        let left = self.surface_id_for_wl_surface(surface);
        if let Some(surface_id) = &left {
            self.note_keyboard_left(surface_id);
            self.keyboard_hold.left(surface_id);
        }
        if let Some(surface_id) = left
            && self
                .input_seats
                .get(&seat_id)
                .and_then(|input| input.focus_grab_surface_id.as_deref())
                == Some(surface_id.as_ref())
        {
            tracing::debug!(
                "[focus] layer_shell: keyboard focus left grabbed surface_id={surface_id}; releasing focus grab"
            );
            self.release_surface_focus_grab_for_seat(&seat_id, &surface_id, true);
        }
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.keyboard_focus = None;
            input.keyboard_repeat = None;
            input.held_keys = HeldKeys::default();
        }
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        let Some(seat_id) = self.seat_id_for_keyboard(keyboard) else {
            return;
        };
        let Some(surface_id) = self
            .input_seats
            .get(&seat_id)
            .and_then(|input| input.keyboard_focus.clone())
        else {
            return;
        };
        let name = keysym_name(event.keysym);
        let mods = self
            .input_seats
            .get(&seat_id)
            .map_or_else(KeyMods::default, |input| KeyMods {
                ctrl: input.keyboard_mods.ctrl,
                shift: input.keyboard_mods.shift,
                alt: input.keyboard_mods.alt,
            });
        let text = committed_text(event.utf8.as_deref());
        // Text-producing keys are logged without their name so the log never
        // records what was typed.
        tracing::debug!(
            surface_id = surface_id.as_ref(),
            key = if text.is_some() {
                "<text>"
            } else {
                name.as_ref()
            },
            "Wayland key press"
        );
        let repeat = self.keyboard_repeat_state(
            &seat_id,
            &surface_id,
            event.raw_code,
            name.as_ref(),
            mods.clone(),
            text.clone(),
            Instant::now(),
        );
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.keyboard_repeat = repeat;
            input.held_keys.press(event.raw_code, name.as_ref());
        }
        let key_surface_id = surface_id.clone();
        self.queue_event(
            &seat_id,
            DevWindowEvent::Key {
                surface_id: key_surface_id,
                event: DevWindowKeyEvent::PressedWithIdentity(
                    name.into_owned(),
                    mods,
                    crate::InputPressIdentity {
                        seat_id: seat_id.protocol_id(),
                        serial,
                    },
                ),
            },
        );
        if let Some(text) = text {
            self.queue_event(&seat_id, DevWindowEvent::TextInput { surface_id, text });
        }
    }

    fn release_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        let Some(seat_id) = self.seat_id_for_keyboard(keyboard) else {
            return;
        };
        let Some(surface_id) = self
            .input_seats
            .get(&seat_id)
            .and_then(|input| input.keyboard_focus.clone())
        else {
            return;
        };
        let Some(input) = self.input_seats.get_mut(&seat_id) else {
            return;
        };
        clear_repeat_for_key(&mut input.keyboard_repeat, event.raw_code);
        let name = input
            .held_keys
            .release(event.raw_code)
            .unwrap_or_else(|| keysym_name(event.keysym).into_owned());
        self.queue_event(
            &seat_id,
            DevWindowEvent::Key {
                surface_id,
                event: DevWindowKeyEvent::Released(name),
            },
        );
    }

    fn update_keymap(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        keymap: Keymap<'_>,
    ) {
        if let Some(seat_id) = self.seat_id_for_keyboard(keyboard)
            && let Some(input) = self.input_seats.get_mut(&seat_id)
        {
            input.keyboard_layouts.set_keymap(keymap.as_string());
        }
    }

    fn update_modifiers(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        modifiers: Modifiers,
        layout: u32,
    ) {
        let Some(seat_id) = self.seat_id_for_keyboard(keyboard) else {
            return;
        };
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.keyboard_mods = modifiers;
            input.keyboard_layouts.set_active(layout);
        }
        let mods = KeyMods {
            ctrl: modifiers.ctrl,
            shift: modifiers.shift,
            alt: modifiers.alt,
        };
        if let Some(input) = self.input_seats.get_mut(&seat_id)
            && let Some(repeat) = input.keyboard_repeat.as_mut()
        {
            repeat.mods = mods;
        }
    }

    fn update_repeat_info(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        keyboard: &wl_keyboard::WlKeyboard,
        info: RepeatInfo,
    ) {
        let Some(seat_id) = self.seat_id_for_keyboard(keyboard) else {
            return;
        };
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.keyboard_repeat_info = info;
        }
        if matches!(info, RepeatInfo::Disable) {
            if let Some(input) = self.input_seats.get_mut(&seat_id) {
                input.keyboard_repeat = None;
            }
        }
    }
}

fn keysym_name(sym: Keysym) -> Cow<'static, str> {
    let name = sym.name().map(normalize_keysym_name);
    // XKB names printable punctuation and accented letters ("slash",
    // "zcaron"). Logical shortcuts and their labels use the actual glyph.
    if let Some(ch) = sym.key_char()
        && !ch.is_whitespace()
        && !ch.is_control()
        && !name.as_deref().is_some_and(|name| name.starts_with("KP_") || name.len() == 1)
    {
        return Cow::Owned(ch.to_string());
    }
    name.unwrap_or_else(|| Cow::Owned(format!("{:#x}", sym.raw())))
}

/// Preserve the compositor's complete committed payload. `KeyEvent::utf8`
/// can contain more than one scalar for composed input, and splitting it into
/// `Char` events would make one logical commit run the input/change handlers
/// several times with partial values.
fn committed_text(utf8: Option<&str>) -> Option<Arc<str>> {
    let text: String = utf8?.chars().filter(|ch| !ch.is_control()).collect();
    (!text.is_empty()).then(|| Arc::from(text))
}

fn normalize_keysym_name(name: &'static str) -> Cow<'static, str> {
    // `xkeysym::Keysym::name()` returns Rust-constant identifiers like `XK_Tab`.
    // Strip the prefix so downstream key matching sees the bare xkbcommon name.
    let name = name.strip_prefix("XK_").unwrap_or(name);
    match name {
        "Return" | "KP_Enter" => Cow::Borrowed("Enter"),
        "space" | "KP_Space" => Cow::Borrowed("Space"),
        "Tab" | "ISO_Left_Tab" => Cow::Borrowed("Tab"),
        "BackSpace" => Cow::Borrowed("Backspace"),
        "Left" | "KP_Left" => Cow::Borrowed("ArrowLeft"),
        "Right" | "KP_Right" => Cow::Borrowed("ArrowRight"),
        "Up" | "KP_Up" => Cow::Borrowed("ArrowUp"),
        "Down" | "KP_Down" => Cow::Borrowed("ArrowDown"),
        "Prior" => Cow::Borrowed("PageUp"),
        "Next" => Cow::Borrowed("PageDown"),
        other => Cow::Borrowed(other),
    }
}

impl PopupHandler for State {
    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        let target = popup.wl_surface().clone();
        let Some(entry) = self
            .surfaces
            .values_mut()
            .find(|entry| entry.wl_surface() == &target)
        else {
            return;
        };
        tracing::debug!(
            x = config.position.0,
            y = config.position.1,
            width = config.width,
            height = config.height,
            reposition = matches!(config.kind, ConfigureKind::Reposition { .. }),
            "layer_shell: popup configure"
        );
        let was_configured = entry.configured;
        let old_extent = (entry.width, entry.height);
        if let WaylandRole::Popup(role) = &mut entry.role {
            let extent = role.placement.extent_for_geometry(
                entry.padding,
                (config.width.max(0) as u32, config.height.max(0) as u32),
            );
            if config.width > 0 {
                entry.width = extent.0;
            }
            if config.height > 0 {
                entry.height = extent.1;
            }
            role.position = config.position;
            if let ConfigureKind::Reposition { token } = &config.kind {
                if role.pending_reposition_token != Some(*token) {
                    tracing::warn!(
                        expected_token = ?role.pending_reposition_token,
                        received_token = token,
                        "layer_shell: popup reposition configure token did not match the live request"
                    );
                } else {
                    role.pending_reposition_token = None;
                }
            }
        }
        entry.accept_configure();
        if !was_configured || (entry.width, entry.height) != old_extent {
            entry.needs_full_redraw = true;
        } else {
            entry.pending_ack_commit = true;
        }
    }

    fn done(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, popup: &Popup) {
        let dismissed = self.surface_id_for_wl_surface(popup.wl_surface());
        if let Some(id) = dismissed {
            tracing::debug!("[popover] layer_shell: compositor dismissed popup surface_id={id}");
            if self.teardown_surface_after_compositor_event(&id) {
                self.lifecycle_events
                    .push(SurfaceLifecycleEvent::Dismissed {
                        surface_id: id.to_string(),
                    });
            }
        }
    }
}

impl Dispatch<ZwpTextInputV3, (), State> for State {
    fn event(
        state: &mut State,
        text_input: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(seat_id) = state.text_input_seats.get(&text_input.id()).cloned() else {
            return;
        };

        match event {
            zwp_text_input_v3::Event::Enter { surface } => {
                let Some(surface_id) = state.surface_id_for_wl_surface(&surface) else {
                    tracing::warn!("layer_shell: text-input-v3 entered an unknown surface");
                    return;
                };
                if let Some(input) = state.input_seats.get_mut(&seat_id) {
                    input.text_input_surface = Some(surface_id);
                    input.text_input_pending = PendingTextInput::default();
                }
                state.apply_text_input_state(&seat_id);
            }
            zwp_text_input_v3::Event::Leave { surface } => {
                let Some(surface_id) = state.surface_id_for_wl_surface(&surface) else {
                    return;
                };
                let mut cleared = None;
                if let Some(input) = state.input_seats.get_mut(&seat_id)
                    && input.text_input_surface.as_deref() == Some(surface_id.as_ref())
                {
                    cleared = input.text_input_pending.cancel(surface_id.clone());
                    clear_text_input_for_surface(
                        surface_id.as_ref(),
                        &mut input.text_input_surface,
                        &mut input.text_input_pending,
                        &mut input.text_input_enabled,
                        &mut input.text_input_state_applied,
                    );
                }
                if let Some(cleared) = cleared {
                    state.queue_event(&seat_id, cleared);
                }
            }
            zwp_text_input_v3::Event::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                if let Some(input) = state.input_seats.get_mut(&seat_id)
                    && input.text_input_surface.is_some()
                {
                    input.text_input_pending.preedit =
                        Some(text.map(|text| Arc::from(text.as_str())));
                    input.text_input_pending.preedit_cursor_begin = cursor_begin;
                    input.text_input_pending.preedit_cursor_end = cursor_end;
                }
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                if let Some(input) = state.input_seats.get_mut(&seat_id)
                    && input.text_input_surface.is_some()
                {
                    input.text_input_pending.commit = text.map(|text| Arc::from(text.as_str()));
                }
            }
            zwp_text_input_v3::Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                if let Some(input) = state.input_seats.get_mut(&seat_id)
                    && input.text_input_surface.is_some()
                {
                    input.text_input_pending.before_bytes = before_length as usize;
                    input.text_input_pending.after_bytes = after_length as usize;
                }
            }
            zwp_text_input_v3::Event::Done { .. } => {
                let edit = state.input_seats.get_mut(&seat_id).and_then(|input| {
                    let surface_id = input.text_input_surface.clone()?;
                    // A group sent before the compositor saw `disable`
                    // belongs to the input that lost focus.
                    if !input.text_input_enabled {
                        input.text_input_pending = PendingTextInput::default();
                        return None;
                    }
                    input.text_input_pending.take_edit(surface_id)
                });
                if let Some(edit) = edit {
                    state.queue_event(&seat_id, edit);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTextInputManagerV3, GlobalData> for State {
    fn event(
        _: &mut State,
        _: &ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("zwp_text_input_manager_v3 has no events");
    }
}

delegate_activation!(State);
delegate_compositor!(State);
delegate_output!(State);
delegate_shm!(State);
delegate_layer!(State);
delegate_seat!(State);
delegate_pointer!(State);
delegate_keyboard!(State);
delegate_registry!(State);
delegate_xdg_popup!(State);
// `xdg_surface` + `xdg_toplevel` for `role: "window"` surfaces.
delegate_xdg_window!(State);

// SCTK's `XdgShell` backs three things here: `xdg_wm_base` ping/pong, the
// positioner/popup factory, and the toplevel window factory. `delegate_xdg_shell!`
// would cover `xdg_wm_base` and the decoration manager together; we delegate them
// separately so the decoration-manager impl can stay documented in place.
wayland_client::delegate_dispatch!(State: [
    smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_wm_base::XdgWmBase: smithay_client_toolkit::globals::GlobalData
] => smithay_client_toolkit::shell::xdg::XdgShell);

// Per-toplevel decoration objects, created by `XdgShell::create_window` when the
// compositor advertises the manager. `delegate_xdg_window!` does not cover them.
wayland_client::delegate_dispatch!(State: [
    wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1: smithay_client_toolkit::shell::xdg::window::WindowData
] => smithay_client_toolkit::shell::xdg::XdgShell);

// `XdgShell::bind` also binds the optional `zxdg_decoration_manager_v1` global,
// which requires `State: Dispatch<ZxdgDecorationManagerV1, GlobalData>`. The
// manager itself is a pure factory with no events — the per-toplevel decoration
// objects above carry the mode negotiation.
impl Dispatch<ZxdgDecorationManagerV1, GlobalData> for State {
    fn event(
        _: &mut State,
        _: &ZxdgDecorationManagerV1,
        _: zxdg_decoration_manager_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("zxdg_decoration_manager_v1 has no events");
    }
}

impl Dispatch<WpViewport, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &WpViewport,
        _event: <WpViewport as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // wp_viewport has no events in protocol version 1.
    }
}

// `capabilities` is sent on bind and whenever the compositor's effects
// change. A withdrawn `blur` bit stops the effect even for regions already
// set, so the shell reads the capability again every frame
// (`supports_compositor_backdrop_blur`) and every surface with blur restages
// on whichever protocol is now preferred.
impl Dispatch<ExtBackgroundEffectManagerV1, GlobalData> for State {
    fn event(
        state: &mut State,
        _: &ExtBackgroundEffectManagerV1,
        event: ext_background_effect_manager_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let ext_background_effect_manager_v1::Event::Capabilities { flags } = event else {
            return;
        };
        let blur = flags
            .into_result()
            .is_ok_and(|flags| flags.contains(ext_background_effect_manager_v1::Capability::Blur));
        if state.blur_protocols.background_effect_blur == blur {
            return;
        }
        tracing::info!(
            blur,
            "ext_background_effect_manager_v1: blur capability changed"
        );
        state.blur_protocols.background_effect_blur = blur;
        for entry in state.surfaces.values_mut() {
            if !entry.blur_regions.is_empty() || entry.blur_object.is_some() {
                entry.blur_region_dirty = true;
            }
        }
    }
}

// ext_background_effect_surface_v1 has no events.
impl Dispatch<ExtBackgroundEffectSurfaceV1, ()> for State {
    fn event(
        _: &mut State,
        _: &ExtBackgroundEffectSurfaceV1,
        _: ext_background_effect_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("ext_background_effect_surface_v1 has no events");
    }
}

// The org_kde_kwin_blur_manager interface has no events — it is a factory
// that only creates org_kde_kwin_blur objects.
impl Dispatch<OrgKdeKwinBlurManager, GlobalData> for State {
    fn event(
        _: &mut State,
        _: &OrgKdeKwinBlurManager,
        _: org_kde_kwin_blur_manager::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("org_kde_kwin_blur_manager has no events");
    }
}

// The org_kde_kwin_blur interface has no events — it is a pure request
// interface for set_region + commit.
impl Dispatch<OrgKdeKwinBlur, ()> for State {
    fn event(
        _: &mut State,
        _: &OrgKdeKwinBlur,
        _: org_kde_kwin_blur::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("org_kde_kwin_blur has no events");
    }
}

// zwp_pointer_gestures_v1 has no events — it is a factory for the swipe/
// pinch/hold gesture objects.
impl Dispatch<ZwpPointerGesturesV1, GlobalData> for State {
    fn event(
        _: &mut State,
        _: &ZwpPointerGesturesV1,
        _: zwp_pointer_gestures_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        unreachable!("zwp_pointer_gestures_v1 has no events");
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, GlobalData> for State {
    fn event(
        state: &mut State,
        gesture: &ZwpPointerGestureSwipeV1,
        event: zwp_pointer_gesture_swipe_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(seat_id) = state.seat_id_for_swipe(gesture) else {
            return;
        };
        match event {
            zwp_pointer_gesture_swipe_v1::Event::Begin {
                surface, fingers, ..
            } => {
                let Some(surface_id) = state.surface_id_for_wl_surface(&surface) else {
                    return;
                };
                if let Some(input) = state.input_seats.get_mut(&seat_id) {
                    input.gesture_surface = Some(surface_id.clone());
                    input.gesture_kind = Some(GestureKind::Swipe);
                }
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GestureSwipeBegin {
                        surface_id,
                        fingers,
                    },
                );
            }
            zwp_pointer_gesture_swipe_v1::Event::Update { dx, dy, .. } => {
                let Some(surface_id) = state
                    .input_seats
                    .get(&seat_id)
                    .and_then(|input| input.gesture_surface.clone())
                else {
                    return;
                };
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GestureSwipeUpdate {
                        surface_id,
                        dx: dx as f32,
                        dy: dy as f32,
                    },
                );
            }
            zwp_pointer_gesture_swipe_v1::Event::End { cancelled, .. } => {
                let Some(input) = state.input_seats.get_mut(&seat_id) else {
                    return;
                };
                let Some(surface_id) = input.gesture_surface.take() else {
                    return;
                };
                input.gesture_kind = None;
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GestureSwipeEnd {
                        surface_id,
                        cancelled: cancelled != 0,
                    },
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, GlobalData> for State {
    fn event(
        state: &mut State,
        gesture: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(seat_id) = state.seat_id_for_pinch(gesture) else {
            return;
        };
        match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin {
                surface, fingers, ..
            } => {
                let Some(surface_id) = state.surface_id_for_wl_surface(&surface) else {
                    return;
                };
                if let Some(input) = state.input_seats.get_mut(&seat_id) {
                    input.gesture_surface = Some(surface_id.clone());
                    input.gesture_kind = Some(GestureKind::Pinch);
                }
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GesturePinchBegin {
                        surface_id,
                        fingers,
                    },
                );
            }
            zwp_pointer_gesture_pinch_v1::Event::Update {
                dx,
                dy,
                scale,
                rotation,
                ..
            } => {
                let Some(surface_id) = state
                    .input_seats
                    .get(&seat_id)
                    .and_then(|input| input.gesture_surface.clone())
                else {
                    return;
                };
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GesturePinchUpdate {
                        surface_id,
                        dx: dx as f32,
                        dy: dy as f32,
                        scale: scale as f32,
                        rotation: rotation as f32,
                    },
                );
            }
            zwp_pointer_gesture_pinch_v1::Event::End { cancelled, .. } => {
                let Some(input) = state.input_seats.get_mut(&seat_id) else {
                    return;
                };
                let Some(surface_id) = input.gesture_surface.take() else {
                    return;
                };
                input.gesture_kind = None;
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GesturePinchEnd {
                        surface_id,
                        cancelled: cancelled != 0,
                    },
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureHoldV1, GlobalData> for State {
    fn event(
        state: &mut State,
        gesture: &ZwpPointerGestureHoldV1,
        event: zwp_pointer_gesture_hold_v1::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let Some(seat_id) = state.seat_id_for_hold(gesture) else {
            return;
        };
        match event {
            zwp_pointer_gesture_hold_v1::Event::Begin {
                surface, fingers, ..
            } => {
                let Some(surface_id) = state.surface_id_for_wl_surface(&surface) else {
                    return;
                };
                if let Some(input) = state.input_seats.get_mut(&seat_id) {
                    input.gesture_surface = Some(surface_id.clone());
                    input.gesture_kind = Some(GestureKind::Hold);
                }
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GestureHoldBegin {
                        surface_id,
                        fingers,
                    },
                );
            }
            zwp_pointer_gesture_hold_v1::Event::End { cancelled, .. } => {
                let Some(input) = state.input_seats.get_mut(&seat_id) else {
                    return;
                };
                let Some(surface_id) = input.gesture_surface.take() else {
                    return;
                };
                input.gesture_kind = None;
                state.queue_event(
                    &seat_id,
                    DevWindowEvent::GestureHoldEnd {
                        surface_id,
                        cancelled: cancelled != 0,
                    },
                );
            }
            _ => {}
        }
    }
}

impl TouchHandler for State {
    fn down(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        touch: &wl_touch::WlTouch,
        _serial: u32,
        _time: u32,
        surface: wl_surface::WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        let Some(seat_id) = self.seat_id_for_touch(touch) else {
            return;
        };
        let Some(surface_id) = self.surface_id_for_wl_surface(&surface) else {
            return;
        };
        if let Some(input) = self.input_seats.get_mut(&seat_id) {
            input.touch_surfaces.insert(id, surface_id.clone());
        }
        self.queue_event(
            &seat_id,
            DevWindowEvent::TouchDown {
                surface_id,
                id,
                x: position.0 as f32,
                y: position.1 as f32,
            },
        );
    }

    fn up(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        touch: &wl_touch::WlTouch,
        _serial: u32,
        _time: u32,
        id: i32,
    ) {
        let Some(seat_id) = self.seat_id_for_touch(touch) else {
            return;
        };
        let Some(surface_id) = self
            .input_seats
            .get_mut(&seat_id)
            .and_then(|input| input.touch_surfaces.remove(&id))
        else {
            return;
        };
        self.queue_event(&seat_id, DevWindowEvent::TouchUp { surface_id, id });
    }

    fn motion(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        touch: &wl_touch::WlTouch,
        _time: u32,
        id: i32,
        position: (f64, f64),
    ) {
        let Some(seat_id) = self.seat_id_for_touch(touch) else {
            return;
        };
        let Some(surface_id) = self
            .input_seats
            .get(&seat_id)
            .and_then(|input| input.touch_surfaces.get(&id).cloned())
        else {
            return;
        };
        self.queue_event(
            &seat_id,
            DevWindowEvent::TouchMove {
                surface_id,
                id,
                x: position.0 as f32,
                y: position.1 as f32,
            },
        );
    }

    fn shape(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        _id: i32,
        _major: f64,
        _minor: f64,
    ) {
        // Touch ellipse shape is not surfaced as a MESH event; no builtin
        // gesture currently needs contact-area precision.
    }

    fn orientation(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        _id: i32,
        _orientation: f64,
    ) {
        // Not surfaced; see `shape` above.
    }

    fn cancel(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, touch: &wl_touch::WlTouch) {
        let Some(seat_id) = self.seat_id_for_touch(touch) else {
            return;
        };
        self.cancel_touch_input_for_seat(&seat_id);
    }
}

delegate_touch!(State);

#[cfg(test)]
mod tests {
    use super::committed_text;
    use super::normalize_keysym_name;
    use super::{Keysym, keysym_name};
    use super::normalized_axis_delta;

    #[test]
    fn monotonic_presentation_time_uses_display_time_and_rejects_bad_clocks() {
        use super::monotonic_presentation_time;
        use std::time::{Duration, Instant};
        let clock = rustix::time::ClockId::Monotonic as u32;
        let commit = Instant::now();
        let receive = commit + Duration::from_millis(20);
        let convert = |stamp| monotonic_presentation_time(
            stamp, commit, receive, Duration::from_millis(100),
        );
        assert_eq!(
            convert(Some((clock, Duration::from_millis(92)))),
            Some(commit + Duration::from_millis(12)),
        );
        assert_eq!(convert(None), None);
        assert_eq!(convert(Some((clock + 1, Duration::from_millis(92)))), None);
        assert_eq!(convert(Some((clock, Duration::from_millis(102)))), None);
        assert_eq!(convert(Some((clock, Duration::from_millis(70)))), None);
    }

    #[test]
    fn crossing_surfaces_retires_each_hover_path_once() {
        use super::{Arc, PointerEventKind, pointer_focus_departure};
        let bar: Arc<str> = Arc::from("bar");
        let popup: Arc<str> = Arc::from("popup");
        let enter = PointerEventKind::Enter { serial: 1 };
        let leave = PointerEventKind::Leave { serial: 2 };
        let mut focus = None;
        let mut change = |id, event| pointer_focus_departure(&mut focus, id, event);
        assert_eq!(change(&bar, &enter), None);
        assert_eq!(change(&bar, &enter), None);
        assert_eq!(change(&popup, &enter), Some(bar.clone()));
        assert_eq!(change(&bar, &leave), None);
        assert_eq!(change(&popup, &leave), Some(popup.clone()));
        assert_eq!(change(&bar, &enter), None);
        assert_eq!(focus, Some(bar));
    }

    #[test]
    fn axis_delta_prefers_continuous_motion_and_normalizes_direction() {
        assert_eq!(normalized_axis_delta(2.5, 1), -2.5);
        assert_eq!(normalized_axis_delta(-3.0, -1), 3.0);
    }

    #[test]
    fn axis_delta_converts_step_only_frames_to_continuous_units() {
        assert_eq!(normalized_axis_delta(0.0, 1), -15.0);
        assert_eq!(normalized_axis_delta(0.0, -2), 30.0);
    }

    /// SCTK binds `wl_seat` up to version 7, so a wheel reports whole steps in
    /// `axis_discrete` beside the continuous value; `axis_value120` never
    /// arrives and a high-resolution wheel shows as a fractional value.
    #[test]
    fn axis_frames_keep_wheel_and_touchpad_motion_apart() {
        use super::{AxisScroll, DevWindowEvent, axis_event};
        use wayland_client::protocol::wl_pointer::AxisSource;

        let frame = |absolute, discrete, source| {
            let axis = |absolute, discrete| AxisScroll { absolute, discrete, stop: false };
            axis_event("list".into(), (3.0, 4.0), &axis(0.0, 0), &axis(absolute, discrete), source)
        };
        let wheel = |event| match event {
            Some(DevWindowEvent::Scroll { x: 3.0, y: 4.0, dx, dy, .. }) if dx == 0.0 => dy,
            other => panic!("expected a wheel event, got {other:?}"),
        };
        let finger = |event| match event {
            Some(DevWindowEvent::TwoFingerScroll { x: 3.0, y: 4.0, dx, dy, .. }) if dx == 0.0 => dy,
            other => panic!("expected a touchpad event, got {other:?}"),
        };

        assert_eq!(wheel(frame(15.0, 1, Some(AxisSource::Wheel))), -15.0);
        assert_eq!(wheel(frame(-15.0, -1, Some(AxisSource::Wheel))), 15.0);
        assert_eq!(wheel(frame(3.75, 0, Some(AxisSource::Wheel))), -3.75);
        assert_eq!(wheel(frame(0.0, 2, Some(AxisSource::Wheel))), -30.0);
        assert_eq!(wheel(frame(15.0, 1, None)), -15.0);
        assert_eq!(finger(frame(2.5, 0, Some(AxisSource::Finger))), -2.5);
        assert_eq!(finger(frame(-2.5, 0, Some(AxisSource::Finger))), 2.5);
        assert!(frame(0.0, 0, Some(AxisSource::Finger)).is_none());
    }

    #[test]
    fn axis_delta_falls_back_when_continuous_motion_is_not_finite() {
        assert_eq!(normalized_axis_delta(f64::NAN, 1), -15.0);
    }
    use std::borrow::Cow;

    #[test]
    fn keybinds_receive_logical_printable_keys_and_named_controls() {
        for ch in ['a', 'Ž', 'ž', '/', '+', '1', 'š'] {
            assert_eq!(keysym_name(Keysym::from_char(ch)), ch.to_string());
        }
        assert_eq!(keysym_name(Keysym::from_char(' ')), "Space");
        assert_eq!(keysym_name(Keysym::KP_Enter), "Enter");
        assert_eq!(keysym_name(Keysym::KP_1), "KP_1");
    }

    #[test]
    fn normalize_keysym_name_maps_common_xkb_names_to_shell_names() {
        assert_eq!(normalize_keysym_name("Return"), "Enter");
        assert_eq!(normalize_keysym_name("space"), "Space");
        assert_eq!(normalize_keysym_name("ISO_Left_Tab"), "Tab");
        assert_eq!(normalize_keysym_name("BackSpace"), "Backspace");
        assert_eq!(normalize_keysym_name("Escape"), "Escape");
        assert_eq!(normalize_keysym_name("Left"), "ArrowLeft");
        assert_eq!(normalize_keysym_name("Right"), "ArrowRight");
        assert_eq!(normalize_keysym_name("Up"), "ArrowUp");
        assert_eq!(normalize_keysym_name("Down"), "ArrowDown");
    }

    #[test]
    fn normalize_keysym_name_borrows_common_names() {
        assert!(matches!(
            normalize_keysym_name("Return"),
            Cow::Borrowed("Enter")
        ));
        assert!(matches!(normalize_keysym_name("XK_a"), Cow::Borrowed("a")));
    }

    #[test]
    fn committed_text_keeps_the_complete_unicode_payload() {
        assert_eq!(committed_text(Some("A🙂B")).as_deref(), Some("A🙂B"));
        assert_eq!(committed_text(Some("\n\t")).as_deref(), None);
    }
}

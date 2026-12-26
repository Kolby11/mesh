use crate::{PresentStatus, PresentationError};
use mesh_core_render::PixelBuffer;
use minifb::{InputCallback, Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// How the user turned away from the shell's surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideInteraction {
    /// A pointer press landed outside every MESH surface.
    Press,
    /// Keyboard focus moved to something that is not a MESH surface. Reported
    /// by compositors that cannot tell the shell about outside presses.
    FocusLeft,
}

#[derive(Debug, Clone)]
pub enum DevWindowEvent {
    PointerMove {
        surface_id: Arc<str>,
        x: f32,
        y: f32,
    },
    PointerLeave {
        surface_id: Arc<str>,
    },
    /// The compositor gave this surface keyboard focus (`wl_keyboard.enter`).
    KeyboardEnter {
        surface_id: Arc<str>,
    },
    /// The user interacted outside every MESH surface while `surface_id`
    /// waited for it; see
    /// [`crate::PresentationEngine::set_outside_dismissal_surfaces`].
    OutsideInteraction {
        surface_id: Arc<str>,
        interaction: OutsideInteraction,
    },
    PointerButton {
        surface_id: Arc<str>,
        x: f32,
        y: f32,
        button: u32,
        pressed: bool,
    },
    /// A Wayland pointer press carrying the seat/serial identity required for
    /// an `xdg_popup` grab. Non-Wayland backends continue to emit
    /// [`Self::PointerButton`] because they have no protocol identity.
    PointerButtonWithIdentity {
        surface_id: Arc<str>,
        x: f32,
        y: f32,
        button: u32,
        pressed: bool,
        identity: crate::PointerButtonIdentity,
    },
    Scroll {
        surface_id: Arc<str>,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    /// Continuous two-finger trackpad pan reported by `wl_pointer` with the
    /// `finger` axis source. Kept distinct from discrete wheel scrolling while
    /// allowing the shell to fall back to normal scrolling when unhandled.
    TwoFingerScroll {
        surface_id: Arc<str>,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    Key {
        surface_id: Arc<str>,
        event: DevWindowKeyEvent,
    },
    Char {
        surface_id: Arc<str>,
        ch: char,
    },
    /// A committed text payload. This stays whole so composed or IME text is
    /// not delivered as a series of partial field updates.
    TextInput {
        surface_id: Arc<str>,
        text: Arc<str>,
    },
    /// Delete UTF-8 bytes around the focused text-input cursor. The Wayland
    /// text-input-v3 adapter will preserve the protocol's byte lengths here;
    /// the shell applies them only at valid UTF-8 boundaries.
    TextDelete {
        surface_id: Arc<str>,
        before_bytes: usize,
        after_bytes: usize,
    },
    /// One atomic `zwp_text_input_v3.done` transaction. The compositor can
    /// send preedit, deletion, and commit records in any combination before
    /// the done boundary; presentation preserves that boundary for the shell.
    TextInputEdit {
        surface_id: Arc<str>,
        preedit_present: bool,
        preedit: Option<Arc<str>>,
        preedit_cursor_begin: i32,
        preedit_cursor_end: i32,
        commit: Option<Arc<str>>,
        before_bytes: usize,
        after_bytes: usize,
    },
    /// `zwp_pointer_gesture_swipe_v1` begin — a 3+ finger trackpad swipe started.
    GestureSwipeBegin {
        surface_id: Arc<str>,
        fingers: u32,
    },
    /// Incremental swipe motion since the last update, in surface-local units.
    GestureSwipeUpdate {
        surface_id: Arc<str>,
        dx: f32,
        dy: f32,
    },
    GestureSwipeEnd {
        surface_id: Arc<str>,
        cancelled: bool,
    },
    /// `zwp_pointer_gesture_pinch_v1` begin — a 2+ finger pinch/rotate gesture started.
    GesturePinchBegin {
        surface_id: Arc<str>,
        fingers: u32,
    },
    /// `scale` is relative to the gesture's starting finger separation (1.0 = no
    /// change); `rotation` is the cumulative clockwise angle in degrees.
    GesturePinchUpdate {
        surface_id: Arc<str>,
        dx: f32,
        dy: f32,
        scale: f32,
        rotation: f32,
    },
    GesturePinchEnd {
        surface_id: Arc<str>,
        cancelled: bool,
    },
    /// `zwp_pointer_gesture_hold_v1` begin — a press-and-hold with no motion.
    GestureHoldBegin {
        surface_id: Arc<str>,
        fingers: u32,
    },
    GestureHoldEnd {
        surface_id: Arc<str>,
        cancelled: bool,
    },
    /// `wl_touch` down — a new touch point appeared. `id` identifies this touch
    /// point for the rest of its sequence (reused after the matching `TouchUp`).
    TouchDown {
        surface_id: Arc<str>,
        id: i32,
        x: f32,
        y: f32,
    },
    TouchMove {
        surface_id: Arc<str>,
        id: i32,
        x: f32,
        y: f32,
    },
    /// `wl_touch` up has no surface-local position; the shell must track the
    /// last known position per touch id if it needs one.
    TouchUp {
        surface_id: Arc<str>,
        id: i32,
    },
    /// The compositor cancelled the whole touch sequence (e.g. it recognized a
    /// compositor-level gesture). Not per-surface in the protocol, but carries
    /// the last-focused surface so it composes with the rest of this enum.
    TouchCancel {
        surface_id: Arc<str>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct KeyMods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Debug, Clone)]
pub enum DevWindowKeyEvent {
    Pressed(String, KeyMods),
    /// Physical Wayland key press with the matching seat and serial.
    PressedWithIdentity(String, KeyMods, crate::InputPressIdentity),
    /// Auto-repeat of a key that is still held.
    Repeated(String, KeyMods),
    Released(String),
}

#[derive(Default)]
pub struct DevWindowBackend {
    windows: HashMap<Arc<str>, WindowSurface>,
}

struct WindowSurface {
    window: Window,
    frame: Vec<u32>,
    width: u32,
    height: u32,
    last_mouse_pos: Option<(f32, f32)>,
    last_left_down: bool,
    chars: Arc<Mutex<Vec<char>>>,
}

impl DevWindowBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn destroy_surface(&mut self, surface_id: &str) {
        self.windows.remove(surface_id);
    }

    pub fn present(
        &mut self,
        surface_id: &str,
        title: &str,
        visible: bool,
        buffer: &PixelBuffer,
    ) -> Result<PresentStatus, PresentationError> {
        if !visible {
            self.windows.remove(surface_id);
            return Ok(PresentStatus::Presented);
        }

        let width = buffer.width().max(1);
        let height = buffer.height().max(1);
        let needs_new_window = self
            .windows
            .get(surface_id)
            .map(|surface| surface.width != width || surface.height != height)
            .unwrap_or(true);

        if needs_new_window {
            let surface = create_window_surface(title, width, height)
                .map_err(PresentationError::SurfaceCreate)?;
            self.windows.insert(Arc::from(surface_id), surface);
        }

        let surface = self.windows.get_mut(surface_id).ok_or_else(|| {
            PresentationError::SurfaceCreate("window missing after creation".into())
        })?;

        surface.window.set_title(title);
        surface.frame.resize((width * height) as usize, 0);
        convert_bgra_to_u32(buffer, &mut surface.frame);
        surface
            .window
            .update_with_buffer(&surface.frame, width as usize, height as usize)
            .map_err(|err: minifb::Error| PresentationError::SurfaceCreate(format!("{err:?}")))?;

        Ok(PresentStatus::Presented)
    }

    pub fn pump(&mut self) {
        self.windows.retain(|_, surface| {
            surface.window.update();
            surface.window.is_open()
        });
    }

    pub fn poll_events(&mut self) -> Vec<DevWindowEvent> {
        let mut events = Vec::new();

        for (surface_id, surface) in &mut self.windows {
            let current_mouse_pos = normalized_mouse_pos(surface);
            if current_mouse_pos != surface.last_mouse_pos {
                if let Some((x, y)) = current_mouse_pos {
                    events.push(DevWindowEvent::PointerMove {
                        surface_id: surface_id.clone(),
                        x,
                        y,
                    });
                }
                surface.last_mouse_pos = current_mouse_pos;
            }

            let current_left_down = surface.window.get_mouse_down(MouseButton::Left);
            if current_left_down != surface.last_left_down {
                let (x, y) = current_mouse_pos.unwrap_or((0.0, 0.0));
                events.push(DevWindowEvent::PointerButton {
                    surface_id: surface_id.clone(),
                    x,
                    y,
                    button: crate::PRIMARY_POINTER_BUTTON,
                    pressed: current_left_down,
                });
                surface.last_left_down = current_left_down;
            }

            if let Some((dx, dy)) = surface.window.get_scroll_wheel()
                && (dx.abs() > f32::EPSILON || dy.abs() > f32::EPSILON)
            {
                let (x, y) = current_mouse_pos.unwrap_or((0.0, 0.0));
                events.push(DevWindowEvent::Scroll {
                    surface_id: surface_id.clone(),
                    x,
                    y,
                    dx,
                    dy,
                });
            }

            let mods = KeyMods {
                ctrl: surface.window.is_key_down(Key::LeftCtrl)
                    || surface.window.is_key_down(Key::RightCtrl),
                shift: surface.window.is_key_down(Key::LeftShift)
                    || surface.window.is_key_down(Key::RightShift),
                alt: surface.window.is_key_down(Key::LeftAlt)
                    || surface.window.is_key_down(Key::RightAlt),
            };
            let newly_pressed = surface.window.get_keys_pressed(KeyRepeat::No);
            for key in surface.window.get_keys_pressed(KeyRepeat::Yes) {
                let event = if newly_pressed.contains(&key) {
                    DevWindowKeyEvent::Pressed(key_name(key), mods.clone())
                } else {
                    DevWindowKeyEvent::Repeated(key_name(key), mods.clone())
                };
                events.push(DevWindowEvent::Key {
                    surface_id: surface_id.clone(),
                    event,
                });
            }

            for key in surface.window.get_keys_released() {
                events.push(DevWindowEvent::Key {
                    surface_id: surface_id.clone(),
                    event: DevWindowKeyEvent::Released(key_name(key)),
                });
            }

            if let Ok(mut chars) = surface.chars.lock() {
                for ch in chars.drain(..) {
                    events.push(DevWindowEvent::Char {
                        surface_id: surface_id.clone(),
                        ch,
                    });
                }
            }
        }

        events
    }

    pub fn needs_polling_dispatch(&self) -> bool {
        !self.windows.is_empty()
    }
}

fn create_window_surface(title: &str, width: u32, height: u32) -> Result<WindowSurface, String> {
    let mut window = Window::new(
        title,
        width as usize,
        height as usize,
        WindowOptions {
            resize: false,
            ..WindowOptions::default()
        },
    )
    .map_err(|err| format!("{err:?}"))?;
    window.set_target_fps(60);
    let chars = Arc::new(Mutex::new(Vec::new()));
    window.set_input_callback(Box::new(WindowInputCallback {
        chars: chars.clone(),
    }));

    Ok(WindowSurface {
        window,
        frame: vec![0; (width * height) as usize],
        width,
        height,
        last_mouse_pos: None,
        last_left_down: false,
        chars,
    })
}

fn convert_bgra_to_u32(buffer: &PixelBuffer, out: &mut [u32]) {
    for (chunk, pixel) in buffer.data().chunks_exact(4).zip(out.iter_mut()) {
        let b = chunk[0] as u32;
        let g = chunk[1] as u32;
        let r = chunk[2] as u32;
        *pixel = (r << 16) | (g << 8) | b;
    }
}

#[derive(Debug)]
struct WindowInputCallback {
    chars: Arc<Mutex<Vec<char>>>,
}

impl InputCallback for WindowInputCallback {
    fn add_char(&mut self, uni_char: u32) {
        let Some(ch) = char::from_u32(uni_char) else {
            return;
        };

        if let Ok(mut chars) = self.chars.lock() {
            chars.push(ch);
        }
    }
}

fn key_name(key: Key) -> String {
    format!("{key:?}")
}

fn normalized_mouse_pos(surface: &WindowSurface) -> Option<(f32, f32)> {
    let (window_w, window_h) = surface.window.get_size();
    if window_w == 0 || window_h == 0 {
        return None;
    }

    let (raw_x, raw_y) = surface.window.get_unscaled_mouse_pos(MouseMode::Discard)?;
    let scale_x = surface.width as f32 / window_w as f32;
    let scale_y = surface.height as f32 / window_h as f32;

    Some((
        (raw_x * scale_x).clamp(0.0, surface.width.saturating_sub(1) as f32),
        (raw_y * scale_y).clamp(0.0, surface.height.saturating_sub(1) as f32),
    ))
}

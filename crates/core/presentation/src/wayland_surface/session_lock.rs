//! `ext-session-lock-v1`: the compositor-enforced session lock.
//!
//! The protocol requires one lock surface per output for as long as the lock
//! is held. A shell-managed surface with [`SurfaceRole::Lock`] takes one
//! output; every other output gets a core fallback surface painted here from
//! raw pixels. The fallback depends on no script, font or layout code, so it
//! keeps drawing when the lock UI cannot, and its key events reach the shell
//! under [`LOCK_FALLBACK_SURFACE_PREFIX`] ids.
//!
//! Failure is secure by construction: dropping a held [`SessionLock`] without
//! `unlock_and_destroy` is a protocol error, which ends the connection while
//! the compositor keeps the session locked.

use super::backend::{LockRole, WaylandRole};
use super::*;
use crate::{
    LOCK_FALLBACK_SURFACE_PREFIX, LockIndicator, LockIndicatorState, SessionLockEvent,
    SessionLockStatus,
};
use smithay_client_toolkit::delegate_session_lock;
use smithay_client_toolkit::session_lock::{
    SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
    SessionLockSurfaceConfigure,
};
use std::sync::Arc;

pub(super) struct FallbackLockSurface {
    pub(super) id: Arc<str>,
    pub(super) output: wl_output::WlOutput,
    pub(super) surface: SessionLockSurface,
    pub(super) size: Option<(u32, u32)>,
    /// Keeps the last attached buffer alive until the next repaint replaces it.
    buffer: Option<Buffer>,
}

#[derive(Default)]
pub(super) struct SessionLockRuntime {
    pub(super) manager: Option<SessionLockState>,
    pub(super) lock: Option<SessionLock>,
    pub(super) status: SessionLockStatus,
    pub(super) fallbacks: Vec<FallbackLockSurface>,
    pub(super) events: Vec<SessionLockEvent>,
    pub(super) indicator: LockIndicator,
    pool: Option<SlotPool>,
    next_fallback: u64,
}

impl SessionLockRuntime {
    pub(super) fn bind(
        globals: &wayland_client::globals::GlobalList,
        qh: &QueueHandle<State>,
    ) -> Self {
        let advertised = globals.contents().with_list(|list| {
            list.iter()
                .any(|global| global.interface == "ext_session_lock_manager_v1")
        });
        Self {
            manager: advertised.then(|| SessionLockState::new(globals, qh)),
            ..Self::default()
        }
    }

    pub(super) fn fallback_for_wl_surface(
        &self,
        surface: &wl_surface::WlSurface,
    ) -> Option<Arc<str>> {
        self.fallbacks
            .iter()
            .find(|fallback| fallback.surface.wl_surface() == surface)
            .map(|fallback| fallback.id.clone())
    }
}

impl State {
    fn create_fallback_lock_surface(&mut self, output: &wl_output::WlOutput) {
        let Some(lock) = self.session_lock.lock.clone() else {
            return;
        };
        if self
            .session_lock
            .fallbacks
            .iter()
            .any(|fallback| &fallback.output == output)
        {
            return;
        }
        let surface = self.compositor_state.create_surface(&self.qh);
        let lock_surface = lock.create_lock_surface(surface, output, &self.qh);
        self.session_lock.next_fallback += 1;
        let id: Arc<str> = Arc::from(format!(
            "{LOCK_FALLBACK_SURFACE_PREFIX}{}",
            self.session_lock.next_fallback
        ));
        tracing::debug!(
            surface_id = id.as_ref(),
            "session lock: fallback surface created"
        );
        self.session_lock.fallbacks.push(FallbackLockSurface {
            id,
            output: output.clone(),
            surface: lock_surface,
            size: None,
            buffer: None,
        });
    }

    fn paint_fallback_lock_surfaces(&mut self) {
        let indicator = self.session_lock.indicator;
        let runtime = &mut self.session_lock;
        for fallback in &mut runtime.fallbacks {
            let Some((width, height)) = fallback.size else {
                continue;
            };
            let bytes = (width as usize) * (height as usize) * 4;
            if runtime.pool.is_none() {
                runtime.pool = SlotPool::new(bytes.max(4096), &self.shm).ok();
            }
            let Some(pool) = runtime.pool.as_mut() else {
                tracing::error!("session lock: no SHM pool for the fallback surface");
                return;
            };
            let Ok((buffer, canvas)) = pool.create_buffer(
                width as i32,
                height as i32,
                (width * 4) as i32,
                wl_shm::Format::Argb8888,
            ) else {
                tracing::error!(
                    width,
                    height,
                    "session lock: fallback buffer allocation failed"
                );
                continue;
            };
            paint_fallback(canvas, width, height, indicator);
            let wl_surface = fallback.surface.wl_surface();
            if buffer.attach_to(wl_surface).is_err() {
                continue;
            }
            wl_surface.damage_buffer(0, 0, width as i32, height as i32);
            wl_surface.commit();
            fallback.buffer = Some(buffer);
        }
    }

    /// The output a shell-managed lock surface takes: the named output when
    /// it is connected and free, else the first free output. Its fallback
    /// surface is destroyed first because the protocol allows one lock
    /// surface per output.
    fn claim_lock_output(&mut self, preferred: Option<&str>) -> Option<wl_output::WlOutput> {
        let occupied: Vec<wl_output::WlOutput> = self
            .surfaces
            .values()
            .filter_map(|entry| match &entry.role {
                WaylandRole::Lock(role) => Some(role.output.clone()),
                _ => None,
            })
            .collect();
        let free = || {
            self.output_state
                .outputs()
                .filter(|output| !occupied.contains(output))
        };
        let output = preferred
            .and_then(|name| {
                free().find(|output| {
                    self.output_state
                        .info(output)
                        .is_some_and(|info| info.name.as_deref() == Some(name))
                })
            })
            .or_else(|| free().next())?;
        self.session_lock
            .fallbacks
            .retain(|fallback| fallback.output != output);
        Some(output)
    }
}

impl WaylandSurfaceBackend {
    pub fn session_lock_supported(&self) -> bool {
        self.state.session_lock.manager.is_some()
    }

    pub fn session_lock_status(&self) -> SessionLockStatus {
        self.state.session_lock.status
    }

    /// Ask the compositor to lock the session and cover every output with a
    /// fallback lock surface. Idempotent while a lock is pending or held.
    pub fn lock_session(&mut self) -> Result<(), PresentationError> {
        if let Some(error) = self.state.connection_lost_error() {
            return Err(error);
        }
        if self.state.session_lock.status != SessionLockStatus::Unlocked {
            return Ok(());
        }
        let manager = self.state.session_lock.manager.as_ref().ok_or_else(|| {
            PresentationError::ProtocolUnsupported(
                "ext_session_lock_manager_v1 unavailable; cannot lock the session".into(),
            )
        })?;
        let lock = manager
            .lock(&self.state.qh)
            .map_err(|error| PresentationError::ProtocolUnsupported(error.to_string()))?;
        self.state.session_lock.lock = Some(lock);
        self.state.session_lock.status = SessionLockStatus::Pending;
        self.set_idle_inhibited(false);
        self.state.session_lock.indicator = LockIndicator::default();
        let outputs: Vec<_> = self.state.output_state.outputs().collect();
        for output in &outputs {
            self.state.create_fallback_lock_surface(output);
        }
        tracing::info!(outputs = outputs.len(), "session lock requested");
        Ok(())
    }

    /// Release the lock. Only the session-lock authority calls this, after
    /// authentication succeeded.
    pub fn unlock_session(&mut self) {
        let lock_surfaces: Vec<String> = self
            .state
            .surfaces
            .iter()
            .filter(|(_, entry)| matches!(entry.role, WaylandRole::Lock(_)))
            .map(|(id, _)| id.clone())
            .collect();
        if let Some(lock) = self.state.session_lock.lock.take() {
            // `unlock` is a no-op before `locked`; dropping the last handle
            // then sends `destroy`, which cancels a pending lock.
            lock.unlock();
        }
        self.state.session_lock.status = SessionLockStatus::Unlocked;
        self.state.session_lock.fallbacks.clear();
        self.state.session_lock.pool = None;
        for surface_id in lock_surfaces {
            self.state.teardown_surface_tree(&surface_id);
            self.state
                .lifecycle_events
                .push(SurfaceLifecycleEvent::Closed { surface_id });
        }
        tracing::info!("session unlocked");
    }

    pub fn set_lock_indicator(&mut self, indicator: LockIndicator) {
        if self.state.session_lock.indicator == indicator {
            return;
        }
        self.state.session_lock.indicator = indicator;
        self.state.paint_fallback_lock_surfaces();
    }

    pub fn take_session_lock_events(&mut self) -> Vec<SessionLockEvent> {
        std::mem::take(&mut self.state.session_lock.events)
    }

    /// Whether any seat's keyboard reports Caps Lock.
    pub fn caps_lock_active(&self) -> bool {
        self.state
            .input_seats
            .values()
            .any(|seat| seat.keyboard.is_some() && seat.keyboard_mods.caps_lock)
    }

    /// The XKB name of the active keyboard layout, from the seat holding
    /// keyboard focus when there is one.
    pub fn keyboard_layout(&self) -> Option<&str> {
        let seats = || {
            self.state
                .input_seats
                .values()
                .filter(|seat| seat.keyboard.is_some())
        };
        seats()
            .find(|seat| seat.keyboard_focus.is_some())
            .or_else(|| seats().next())
            .and_then(|seat| seat.keyboard_layouts.active_name())
    }

    pub(super) fn create_lock_role(
        &mut self,
        preferred_output: Option<&str>,
        qh: &QueueHandle<State>,
    ) -> Result<WaylandRole, PresentationError> {
        let lock =
            self.state.session_lock.lock.clone().ok_or_else(|| {
                PresentationError::SurfaceCreate("no session lock is held".into())
            })?;
        let output = self.state.claim_lock_output(preferred_output).ok_or_else(|| {
            PresentationError::SurfaceCreate("no output is free for a lock surface".into())
        })?;
        let surface = Surface::new(&self.state.compositor_state, qh)
            .map_err(|error| PresentationError::SurfaceCreate(format!("lock surface: {error}")))?;
        let lock_surface = lock.create_lock_surface(surface, &output, qh);
        Ok(WaylandRole::Lock(LockRole {
            surface: lock_surface,
            output,
            compositor_size: None,
        }))
    }

    /// Restore the fallback on the output a destroyed lock-role surface held,
    /// so a lock UI that goes away never leaves an output without input.
    pub(super) fn restore_fallback_after_lock_surface(&mut self, output: wl_output::WlOutput) {
        if self.state.session_lock.status == SessionLockStatus::Unlocked {
            return;
        }
        if self.state.output_state.outputs().any(|live| live == output) {
            self.state.create_fallback_lock_surface(&output);
        }
    }
}

/// Destroy a lock object the compositor has declared finished. A lock that was
/// confirmed must go through `unlock_and_destroy`: plain `destroy` after
/// `locked` is an `invalid_destroy` protocol error, which would end the whole
/// connection. This cannot unlock a session that is still held, because the
/// compositor no longer uses the object. For an unconfirmed lock `unlock` does
/// nothing and dropping the last handle sends `destroy`.
fn release_finished_lock(lock: SessionLock) {
    lock.unlock();
}

impl SessionLockHandler for State {
    fn locked(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _lock: SessionLock) {
        if self.session_lock.lock.is_none() {
            return;
        }
        tracing::info!("session lock confirmed by the compositor");
        self.session_lock.status = SessionLockStatus::Locked;
        self.session_lock.events.push(SessionLockEvent::Locked);
    }

    fn finished(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _lock: SessionLock) {
        tracing::warn!("compositor ended or refused the session lock");
        if let Some(lock) = self.session_lock.lock.take() {
            release_finished_lock(lock);
        }
        self.session_lock.status = SessionLockStatus::Unlocked;
        self.session_lock.fallbacks.clear();
        self.session_lock.pool = None;
        self.session_lock.events.push(SessionLockEvent::Finished);
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _serial: u32,
    ) {
        let size = (configure.new_size.0.max(1), configure.new_size.1.max(1));
        if let Some(fallback) = self
            .session_lock
            .fallbacks
            .iter_mut()
            .find(|fallback| fallback.surface.wl_surface() == surface.wl_surface())
        {
            fallback.size = Some(size);
            self.paint_fallback_lock_surfaces();
            return;
        }
        let Some((surface_id, entry)) = self
            .surfaces
            .iter_mut()
            .find(|(_, entry)| entry.wl_surface() == surface.wl_surface())
        else {
            return;
        };
        if let WaylandRole::Lock(role) = &mut entry.role {
            role.compositor_size = Some(size);
        }
        entry.width = size.0;
        entry.height = size.1;
        entry.accept_configure();
        entry.needs_full_redraw = true;
        tracing::debug!(
            surface_id = surface_id.as_str(),
            ?size,
            "session lock: lock surface configured"
        );
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _c: &Connection, _q: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.forget_output_sizes();
        // An output plugged in while locked must be covered too.
        self.create_fallback_lock_surface(&output);
    }

    fn update_output(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.forget_output_sizes();
        for (surface_id, entry) in &mut self.surfaces {
            if entry.is_on_output(&output) && entry.mark_output_revision_changed() {
                tracing::debug!(
                    surface_id = surface_id.as_str(),
                    output_generation = entry.surface_generation().output,
                    "wl_output update invalidated surface output revision"
                );
            }
        }
    }

    fn output_destroyed(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.forget_output_sizes();
        self.session_lock
            .fallbacks
            .retain(|fallback| fallback.output != output);
        for (surface_id, entry) in &mut self.surfaces {
            if entry.leave_output(&output) {
                tracing::debug!(
                    surface_id = surface_id.as_str(),
                    output_generation = entry.surface_generation().output,
                    "wl_output destruction cleared surface output membership"
                );
            }
        }
    }
}

delegate_session_lock!(State);

const FALLBACK_BACKGROUND: [u8; 4] = [0x15, 0x11, 0x0f, 0xff];
const FALLBACK_FRAME: [u8; 4] = [0x4b, 0x3f, 0x3a, 0xff];
const FALLBACK_BUSY: [u8; 4] = [0x27, 0xa2, 0xc9, 0xff];
const FALLBACK_FAILED: [u8; 4] = [0x2b, 0x39, 0xc0, 0xff];
const FALLBACK_DOT: [u8; 4] = [0xe6, 0xe1, 0xdc, 0xff];
const FALLBACK_MAX_DOTS: u32 = 24;

/// Paint the core fallback into a little-endian ARGB8888 canvas: a dark
/// backdrop with a centered field whose frame shows the authentication state
/// and whose dots count the typed characters. No text: the fallback must not
/// depend on fonts.
pub(crate) fn paint_fallback(canvas: &mut [u8], width: u32, height: u32, indicator: LockIndicator) {
    fill_rect(
        canvas,
        width,
        height,
        (0, 0, width, height),
        FALLBACK_BACKGROUND,
    );
    let field_width = 360.min(width.saturating_sub(32)).max(64);
    let field_height = 56.min(height).max(8);
    let x = (width.saturating_sub(field_width)) / 2;
    let y = (height.saturating_sub(field_height)) / 2;
    let frame = match indicator.state {
        LockIndicatorState::Idle => FALLBACK_FRAME,
        LockIndicatorState::Busy => FALLBACK_BUSY,
        LockIndicatorState::Failed => FALLBACK_FAILED,
    };
    fill_rect(
        canvas,
        width,
        height,
        (x, y, field_width, field_height),
        frame,
    );
    fill_rect(
        canvas,
        width,
        height,
        (
            x + 3,
            y + 3,
            field_width.saturating_sub(6),
            field_height.saturating_sub(6),
        ),
        FALLBACK_BACKGROUND,
    );
    let dots = u32::from(indicator.typed).min(FALLBACK_MAX_DOTS);
    let dot = 8;
    let gap = 6;
    let row = dots * dot + dots.saturating_sub(1) * gap;
    let mut dot_x = x + field_width.saturating_sub(row) / 2;
    let dot_y = y + field_height.saturating_sub(dot) / 2;
    for _ in 0..dots {
        fill_rect(
            canvas,
            width,
            height,
            (dot_x, dot_y, dot, dot),
            FALLBACK_DOT,
        );
        dot_x += dot + gap;
    }
}

fn fill_rect(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    (x, y, w, h): (u32, u32, u32, u32),
    color: [u8; 4],
) {
    let x_end = x.saturating_add(w).min(width) as usize;
    let y_end = y.saturating_add(h).min(height) as usize;
    let stride = width as usize * 4;
    for row in (y as usize)..y_end {
        let start = row * stride + x as usize * 4;
        let end = row * stride + x_end * 4;
        if let Some(pixels) = canvas.get_mut(start..end) {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.copy_from_slice(&color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(canvas: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * width + x) * 4) as usize;
        canvas[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn fallback_frame_shows_the_authentication_state() {
        let (width, height) = (640, 480);
        let mut canvas = vec![0u8; (width * height * 4) as usize];
        for (state, color) in [
            (LockIndicatorState::Idle, FALLBACK_FRAME),
            (LockIndicatorState::Busy, FALLBACK_BUSY),
            (LockIndicatorState::Failed, FALLBACK_FAILED),
        ] {
            paint_fallback(
                &mut canvas,
                width,
                height,
                LockIndicator { typed: 0, state },
            );
            assert_eq!(pixel(&canvas, width, 0, 0), FALLBACK_BACKGROUND);
            assert_eq!(pixel(&canvas, width, 140, 212), color);
        }
    }

    #[test]
    fn fallback_dots_count_typed_characters_up_to_a_cap() {
        let (width, height) = (640, 480);
        let mut canvas = vec![0u8; (width * height * 4) as usize];
        let count_dots = |canvas: &[u8]| {
            let row = height / 2;
            let mut dots = 0;
            let mut inside = false;
            for x in 0..width {
                let lit = pixel(canvas, width, x, row) == FALLBACK_DOT;
                if lit && !inside {
                    dots += 1;
                }
                inside = lit;
            }
            dots
        };
        paint_fallback(
            &mut canvas,
            width,
            height,
            LockIndicator {
                typed: 5,
                ..Default::default()
            },
        );
        assert_eq!(count_dots(&canvas), 5);
        paint_fallback(
            &mut canvas,
            width,
            height,
            LockIndicator {
                typed: 200,
                ..Default::default()
            },
        );
        assert_eq!(count_dots(&canvas), FALLBACK_MAX_DOTS);
    }

    #[test]
    fn fallback_paints_tiny_outputs_without_panicking() {
        let mut canvas = vec![0u8; 4 * 4 * 4];
        paint_fallback(
            &mut canvas,
            4,
            4,
            LockIndicator {
                typed: 3,
                ..Default::default()
            },
        );
    }

    use smithay_client_toolkit::reexports::client::globals::{
        GlobalListContents, registry_queue_init,
    };
    use smithay_client_toolkit::reexports::client::{Dispatch, protocol::wl_registry};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    #[derive(Default)]
    struct LockClient {
        lock: Option<SessionLock>,
        finished: bool,
    }

    impl SessionLockHandler for LockClient {
        fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {}

        fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
            release_finished_lock(self.lock.take().expect("one finished event per lock"));
            self.finished = true;
        }

        fn configure(
            &mut self,
            _: &Connection,
            _: &QueueHandle<Self>,
            _: SessionLockSurface,
            _: SessionLockSurfaceConfigure,
            _: u32,
        ) {
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for LockClient {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_session_lock!(LockClient);

    /// One wire message: `(object, opcode, body)`.
    fn read_message(stream: &mut UnixStream) -> Option<(u32, u16, Vec<u8>)> {
        let mut header = [0; 8];
        stream.read_exact(&mut header).ok()?;
        let object = u32::from_ne_bytes(header[..4].try_into().unwrap());
        let word = u32::from_ne_bytes(header[4..].try_into().unwrap());
        let mut body = vec![0; (word >> 16) as usize - 8];
        stream.read_exact(&mut body).ok()?;
        Some((object, word as u16, body))
    }

    fn send_event(stream: &mut UnixStream, object: u32, opcode: u16, body: &[u8]) {
        let size = 8 + body.len() as u32;
        let mut message = object.to_ne_bytes().to_vec();
        message.extend((size << 16 | u32::from(opcode)).to_ne_bytes());
        message.extend(body);
        stream.write_all(&message).unwrap();
    }

    fn last_word(body: &[u8]) -> u32 {
        u32::from_ne_bytes(body[body.len() - 4..].try_into().unwrap())
    }

    /// Plays a compositor that answers one lock request with `events` (opcodes
    /// of `ext_session_lock_v1`) and returns the opcodes of the requests the
    /// client then made on the lock object.
    fn serve_lock(mut stream: UnixStream, events: &[u16]) -> Vec<u16> {
        const DISPLAY: u32 = 1;
        const INTERFACE: &[u8] = b"ext_session_lock_manager_v1\0";
        let (mut registry, mut manager, mut lock) = (0, 0, 0);
        let mut requests = Vec::new();
        while let Some((object, opcode, body)) = read_message(&mut stream) {
            match (object, opcode) {
                (DISPLAY, 0) => {
                    let callback = last_word(&body);
                    send_event(&mut stream, callback, 0, &0u32.to_ne_bytes());
                    send_event(&mut stream, DISPLAY, 1, &callback.to_ne_bytes());
                }
                (DISPLAY, 1) => {
                    registry = last_word(&body);
                    let mut global = 1u32.to_ne_bytes().to_vec();
                    global.extend((INTERFACE.len() as u32).to_ne_bytes());
                    global.extend(INTERFACE);
                    global.extend(1u32.to_ne_bytes());
                    send_event(&mut stream, registry, 0, &global);
                }
                (object, 0) if object == registry => manager = last_word(&body),
                (object, 1) if object == manager => {
                    lock = last_word(&body);
                    for &event in events {
                        send_event(&mut stream, lock, event, &[]);
                    }
                }
                (object, opcode) if object == lock => requests.push(opcode),
                other => panic!("unexpected request {other:?}"),
            }
        }
        requests
    }

    fn requests_after(events: &'static [u16]) -> Vec<u16> {
        let (client, server) = UnixStream::pair().unwrap();
        let compositor = std::thread::spawn(move || serve_lock(server, events));
        {
            let connection = Connection::from_socket(client).unwrap();
            let (globals, mut queue) = registry_queue_init::<LockClient>(&connection).unwrap();
            let handle = queue.handle();
            let manager = SessionLockState::new(&globals, &handle);
            let mut state = LockClient {
                lock: Some(manager.lock(&handle).unwrap()),
                finished: false,
            };
            while !state.finished {
                queue.blocking_dispatch(&mut state).unwrap();
            }
            queue.roundtrip(&mut state).unwrap();
        }
        compositor.join().unwrap()
    }

    #[test]
    fn a_finished_lock_is_destroyed_with_the_request_its_state_allows() {
        const LOCKED: u16 = 0;
        const FINISHED: u16 = 1;
        const DESTROY: u16 = 0;
        const UNLOCK_AND_DESTROY: u16 = 2;
        assert_eq!(requests_after(&[LOCKED, FINISHED]), [UNLOCK_AND_DESTROY]);
        assert_eq!(requests_after(&[FINISHED]), [DESTROY]);
    }
}

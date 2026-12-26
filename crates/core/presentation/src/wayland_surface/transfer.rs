use super::*;
use mesh_core_wayland::{
    DragIcon, DragSource, DropTarget, MAX_TRANSFER_BYTES, Transfer, TransferKind,
};
use rustix::fs::{FileType, OFlags, fcntl_getfl, fcntl_setfl, fstat};
use rustix::io::{Errno, read, write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, Mutex};
use wayland_client::{
    WEnum, event_created_child,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{self, DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
    },
};

const UTF8: &str = "text/plain;charset=utf-8";
const PLAIN: &str = "text/plain";
const URIS: &str = "text/uri-list";
const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// A compositor drag in surface-local coordinates. Only a completed drop
/// carries data. A probe must be answered before the compositor sees consent.
pub struct DragEvent {
    pub surface: Arc<str>,
    pub x: f32,
    pub y: f32,
    pub action: DragAction,
    seat: ObjectId,
}

pub enum DragAction {
    Started,
    Probe,
    Drop(DropTarget, Transfer),
}

#[derive(Default)]
struct MimeTypes {
    utf8: bool,
    plain: bool,
    files: bool,
    copy: bool,
}

impl MimeTypes {
    fn select(&self, kind: TransferKind) -> Option<&'static str> {
        match kind {
            TransferKind::Text if self.utf8 => Some(UTF8),
            TransferKind::Text if self.plain => Some(PLAIN),
            TransferKind::Files if self.files => Some(URIS),
            _ => None,
        }
    }
}

struct Press {
    surface: Arc<str>,
    serial: u32,
    x: f32,
    y: f32,
    moved: bool,
    payload: Option<DragSource>,
}

struct Source {
    surface: Arc<str>,
    proxy: WlDataSource,
    icon: Option<wl_surface::WlSurface>,
    kind: TransferKind,
    data: Arc<[u8]>,
    writes: Vec<PendingWrite>,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.proxy.destroy();
        if let Some(icon) = self.icon.take() {
            icon.destroy();
        }
    }
}

struct Offer {
    surface: Arc<str>,
    proxy: WlDataOffer,
    serial: u32,
    x: f32,
    y: f32,
    changed: bool,
    accepted: Option<(DropTarget, &'static str)>,
}

impl Drop for Offer {
    fn drop(&mut self) {
        self.proxy.destroy();
    }
}

impl Offer {
    fn types(&self) -> std::sync::MutexGuard<'_, MimeTypes> {
        self.proxy
            .data::<Mutex<MimeTypes>>()
            .unwrap()
            .lock()
            .unwrap()
    }

    fn respond(&mut self, target: Option<DropTarget>) {
        self.accepted = target.and_then(|target| {
            let mime = self.types().select(target.kind)?;
            Some((target, mime))
        });
        self.proxy.accept(
            self.serial,
            self.accepted.as_ref().map(|(_, mime)| (*mime).into()),
        );
    }

    fn receive(mut self) -> Option<Incoming> {
        let (target, mime) = self.accepted.take()?;
        if !self.types().copy {
            return None;
        }
        let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).ok()?;
        nonblocking(&reader).ok()?;
        self.proxy.receive(mime.into(), writer.as_fd());
        Some(Incoming {
            offer: self,
            target,
            reader,
            data: Vec::new(),
            deadline: Instant::now() + IO_TIMEOUT,
        })
    }
}

fn nonblocking(fd: &OwnedFd) -> Result<(), Errno> {
    fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)
}

struct PendingWrite {
    writer: OwnedFd,
    offset: usize,
    deadline: Instant,
}

impl PendingWrite {
    fn pending(&mut self, data: &[u8]) -> bool {
        if Instant::now() >= self.deadline {
            return false;
        }
        match write(&self.writer, &data[self.offset..]) {
            Ok(0) => false,
            Ok(n) => {
                self.offset += n;
                self.offset < data.len()
            }
            Err(Errno::AGAIN | Errno::INTR) => true,
            Err(_) => false,
        }
    }
}

struct Incoming {
    offer: Offer,
    target: DropTarget,
    reader: OwnedFd,
    data: Vec<u8>,
    deadline: Instant,
}

fn read_transfer(
    reader: &OwnedFd,
    data: &mut Vec<u8>,
    kind: TransferKind,
) -> Result<Option<Transfer>, ()> {
    let mut buffer = [0; 16384];
    for _ in 0..4 {
        match read(reader, &mut buffer) {
            Ok(0) => {
                let text = std::str::from_utf8(data).map_err(|_| ())?;
                return Transfer::decode(kind, text).map(Some).ok_or(());
            }
            Ok(n) if data.len() + n <= MAX_TRANSFER_BYTES => data.extend_from_slice(&buffer[..n]),
            Err(Errno::AGAIN | Errno::INTR) => break,
            _ => return Err(()),
        }
    }
    Ok(None)
}

struct Seat {
    device: WlDataDevice,
    press: Option<Press>,
    source: Option<Source>,
    offer: Option<Offer>,
    incoming: Option<Incoming>,
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.device.release();
    }
}

#[derive(Default)]
pub(super) struct Transfers {
    manager: Option<WlDataDeviceManager>,
    seats: HashMap<ObjectId, Seat>,
}

impl Transfers {
    pub(super) fn bind(
        globals: &wayland_client::globals::GlobalList,
        qh: &QueueHandle<State>,
    ) -> Self {
        Self {
            manager: globals.bind(qh, 3..=3, GlobalData).ok(),
            ..Self::default()
        }
    }

    pub(super) fn add_seat(&mut self, seat: &wl_seat::WlSeat, qh: &QueueHandle<State>) {
        if let Some(manager) = &self.manager {
            self.seats.entry(seat.id()).or_insert_with(|| Seat {
                device: manager.get_data_device(seat, qh, seat.id()),
                press: None,
                source: None,
                offer: None,
                incoming: None,
            });
        }
    }

    pub(super) fn remove_seat(&mut self, seat: &ObjectId) {
        self.seats.remove(seat);
    }

    pub(super) fn cancel(&mut self, surface: Option<&str>) {
        let applies = |id: &str| surface.is_none_or(|surface| surface == id);
        for seat in self.seats.values_mut() {
            seat.press.take_if(|p| applies(&p.surface));
            seat.source.take_if(|s| applies(&s.surface));
            seat.offer.take_if(|o| applies(&o.surface));
            seat.incoming.take_if(|i| applies(&i.offer.surface));
        }
    }

    pub(super) fn pointer(&mut self, id: &ObjectId, surface: &Arc<str>, event: &PointerEvent) {
        let Some(seat) = self.seats.get_mut(id) else {
            return;
        };
        let (x, y) = (event.position.0 as f32, event.position.1 as f32);
        match event.kind {
            PointerEventKind::Press {
                button: crate::PRIMARY_POINTER_BUTTON,
                serial,
                ..
            } => {
                seat.press = Some(Press {
                    surface: surface.clone(),
                    serial,
                    x,
                    y,
                    moved: false,
                    payload: None,
                });
            }
            PointerEventKind::Motion { .. } => {
                if let Some(press) = &mut seat.press
                    && press.surface == *surface
                {
                    press.moved |= (press.x - x).hypot(press.y - y) >= 6.;
                }
            }
            PointerEventKind::Release {
                button: crate::PRIMARY_POINTER_BUTTON,
                ..
            }
            | PointerEventKind::Leave { .. } => seat.press = None,
            _ => {}
        }
    }

    /// Keep transfer descriptors in the main poll set only while there is I/O.
    pub(super) fn poll_fds<'a>(
        &'a self,
        fds: &mut Vec<PollFd<'a>>,
        mut timeout: Duration,
    ) -> Duration {
        let now = Instant::now();
        for seat in self.seats.values() {
            if let Some(incoming) = &seat.incoming {
                fds.push(PollFd::new(&incoming.reader, PollFlags::IN));
                timeout = timeout.min(incoming.deadline.saturating_duration_since(now));
            }
            if let Some(source) = &seat.source {
                for pending in &source.writes {
                    fds.push(PollFd::new(&pending.writer, PollFlags::OUT));
                    timeout = timeout.min(pending.deadline.saturating_duration_since(now));
                }
            }
        }
        timeout
    }
}

impl Dispatch<WlDataDeviceManager, GlobalData> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &GlobalData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataOffer, Mutex<MimeTypes>> for State {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        data: &Mutex<MimeTypes>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut types = data.lock().unwrap();
        match event {
            wl_data_offer::Event::Offer { mime_type } => match mime_type.as_str() {
                UTF8 => types.utf8 = true,
                PLAIN => types.plain = true,
                URIS => types.files = true,
                _ => {}
            },
            wl_data_offer::Event::Action { dnd_action } => {
                types.copy = dnd_action == WEnum::Value(DndAction::Copy);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ObjectId> for State {
    event_created_child!(State, WlDataDevice, [
        0 => (WlDataOffer, Mutex::<MimeTypes>::default())
    ]);

    fn event(
        state: &mut Self,
        device: &WlDataDevice,
        event: wl_data_device::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event;
        let seat = state
            .transfers
            .seats
            .get_mut(id)
            .filter(|s| s.device == *device);
        match event {
            Event::Selection { id: Some(proxy) } => proxy.destroy(),
            Event::Enter {
                serial,
                surface,
                x,
                y,
                id: Some(proxy),
            } => {
                let Some(seat) = seat else {
                    proxy.destroy();
                    return;
                };
                let Some(surface) = state.surface_ids_by_wl_id.get(&surface.id()) else {
                    proxy.destroy();
                    return;
                };
                proxy.set_actions(DndAction::Copy, DndAction::Copy);
                seat.offer = Some(Offer {
                    surface: surface.clone(),
                    proxy,
                    serial,
                    x: x as f32,
                    y: y as f32,
                    changed: true,
                    accepted: None,
                });
            }
            Event::Motion { x, y, .. } => {
                if let Some(offer) = seat.and_then(|s| s.offer.as_mut()) {
                    offer.x = x as f32;
                    offer.y = y as f32;
                    offer.changed = true;
                }
            }
            Event::Leave | Event::Enter { id: None, .. } => {
                if let Some(seat) = seat {
                    seat.offer = None;
                }
            }
            Event::Drop => {
                if let Some(seat) = seat {
                    seat.incoming = seat.offer.take().and_then(Offer::receive);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, ObjectId> for State {
    fn event(
        state: &mut Self,
        proxy: &WlDataSource,
        event: wl_data_source::Event,
        id: &ObjectId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_source::Event;
        let Some(seat) = state.transfers.seats.get_mut(id) else {
            return;
        };
        let Some(source) = seat.source.as_mut().filter(|s| s.proxy == *proxy) else {
            return;
        };
        match event {
            Event::Send { mime_type, fd } => {
                let supported = match source.kind {
                    TransferKind::Text => matches!(mime_type.as_str(), UTF8 | PLAIN),
                    TransferKind::Files => mime_type == URIS,
                };
                // The destination chooses this descriptor. Never write into a
                // regular file, a device, or a blocking stream on the UI thread.
                if !supported
                    || source.writes.len() >= 4
                    || !fstat(&fd).is_ok_and(|stat| {
                        matches!(
                            FileType::from_raw_mode(stat.st_mode),
                            FileType::Fifo | FileType::Socket
                        )
                    })
                    || nonblocking(&fd).is_err()
                {
                    return;
                }
                source.writes.push(PendingWrite {
                    writer: fd,
                    offset: 0,
                    deadline: Instant::now() + IO_TIMEOUT,
                });
            }
            Event::Cancelled | Event::DndFinished => seat.source = None,
            Event::DndDropPerformed => {
                if let Some(icon) = source.icon.take() {
                    icon.destroy();
                }
            }
            _ => {}
        }
    }
}

impl State {
    fn drag_events(&mut self, enabled: bool) -> Vec<DragEvent> {
        let mut events = Vec::new();
        if !enabled {
            self.transfers.cancel(None);
            return events;
        }
        let Some(manager) = &self.transfers.manager else {
            return events;
        };
        for (seat_id, seat) in &mut self.transfers.seats {
            if let Some(press) = seat.press.take_if(|p| p.moved && p.payload.is_some())
                && let Some(origin) = self.surfaces.get(press.surface.as_ref())
                && let Some(payload) = press.payload
                && let Some(data) = payload.data.encode()
            {
                let proxy = manager.create_data_source(&self.qh, seat_id.clone());
                let kind = payload.data.kind();
                match kind {
                    TransferKind::Text => {
                        proxy.offer(UTF8.to_owned());
                        proxy.offer(PLAIN.to_owned());
                    }
                    TransferKind::Files => proxy.offer(URIS.to_owned()),
                }
                proxy.set_actions(DndAction::Copy);
                let preview = payload.icon.as_ref().and_then(|icon| {
                    drag_preview(&self.shm, &self.compositor_state, &self.qh, icon)
                });
                seat.device.start_drag(
                    Some(&proxy),
                    origin.wl_surface(),
                    preview.as_ref().map(|(icon, _)| icon),
                    press.serial,
                );
                let icon = preview.map(|(icon, buffer)| {
                    if buffer.attach_to(&icon).is_ok() {
                        icon.damage(0, 0, 32, 32);
                        icon.commit();
                    }
                    icon
                });
                seat.source = Some(Source {
                    surface: press.surface.clone(),
                    proxy,
                    icon,
                    kind,
                    data: data.into_bytes().into(),
                    writes: Vec::new(),
                });
                events.push(DragEvent {
                    surface: press.surface,
                    x: press.x,
                    y: press.y,
                    action: DragAction::Started,
                    seat: seat_id.clone(),
                });
            }
            if let Some(source) = &mut seat.source {
                source.writes.retain_mut(|w| w.pending(&source.data));
            }
            if let Some(offer) = &mut seat.offer
                && std::mem::take(&mut offer.changed)
            {
                events.push(DragEvent {
                    surface: offer.surface.clone(),
                    x: offer.x,
                    y: offer.y,
                    action: DragAction::Probe,
                    seat: seat_id.clone(),
                });
            }
            if let Some(incoming) = &mut seat.incoming {
                if Instant::now() >= incoming.deadline {
                    seat.incoming = None;
                    continue;
                }
                match read_transfer(&incoming.reader, &mut incoming.data, incoming.target.kind) {
                    Ok(Some(data)) => events.push(DragEvent {
                        surface: incoming.offer.surface.clone(),
                        x: incoming.offer.x,
                        y: incoming.offer.y,
                        action: DragAction::Drop(incoming.target.clone(), data),
                        seat: seat_id.clone(),
                    }),
                    Ok(None) => {}
                    Err(()) => seat.incoming = None,
                }
            }
        }
        events
    }
}

fn drag_preview(
    shm: &Shm,
    compositor: &CompositorState,
    qh: &QueueHandle<State>,
    icon: &DragIcon,
) -> Option<(wl_surface::WlSurface, Buffer)> {
    let pixels = mesh_core_render::surface::rasterize_semantic_icon(
        &icon.module_id,
        &icon.name,
        32,
        icon.tint,
    )?;
    let mut pool = SlotPool::new(pixels.data().len(), shm).ok()?;
    let (buffer, bytes) = pool
        .create_buffer(32, 32, 128, wl_shm::Format::Argb8888)
        .ok()?;
    bytes.copy_from_slice(pixels.data());
    Some((compositor.create_surface(qh), buffer))
}

impl crate::PresentationEngine {
    /// A snapshot can arm only the same seat, primary press and surface.
    pub fn arm_drag(
        &mut self,
        surface: &str,
        identity: crate::PointerButtonIdentity,
        data: DragSource,
    ) {
        let crate::Backend::WaylandSurface(bridge) = &mut self.backend else {
            return;
        };
        for (id, seat) in &mut bridge.state.transfers.seats {
            if id.protocol_id() == identity.seat_id
                && let Some(press) = &mut seat.press
                && press.serial == identity.serial
                && press.surface.as_ref() == surface
            {
                press.payload = Some(data);
                break;
            }
        }
    }

    /// Advance nonblocking transfers after routing this turn's pointer events.
    /// Disabling transfers cancels every pending offer, source and pipe.
    pub fn drag_events(&mut self, enabled: bool) -> Vec<DragEvent> {
        match &mut self.backend {
            crate::Backend::WaylandSurface(bridge) => bridge.state.drag_events(enabled),
            _ => Vec::new(),
        }
    }

    pub fn answer_drag(&mut self, event: &DragEvent, target: Option<DropTarget>) {
        let crate::Backend::WaylandSurface(bridge) = &mut self.backend else {
            return;
        };
        let Some(seat) = bridge.state.transfers.seats.get_mut(&event.seat) else {
            return;
        };
        match &event.action {
            DragAction::Probe => {
                if let Some(offer) = &mut seat.offer {
                    offer.respond(target);
                }
            }
            DragAction::Drop(_, _) => {
                if let Some(incoming) = seat.incoming.take()
                    && target.as_ref() == Some(&incoming.target)
                    && incoming.offer.types().copy
                {
                    incoming.offer.proxy.finish();
                }
            }
            DragAction::Started => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_selection_preserves_the_targets_explicit_type() {
        let mut types = MimeTypes {
            plain: true,
            ..Default::default()
        };
        assert_eq!(types.select(TransferKind::Files), None);
        assert_eq!(types.select(TransferKind::Text), Some(PLAIN));
        types.utf8 = true;
        types.files = true;
        assert_eq!(types.select(TransferKind::Text), Some(UTF8));
        assert_eq!(types.select(TransferKind::Files), Some(URIS));
    }

    #[test]
    fn read_waits_for_eof_and_accepts_split_utf8() {
        let (reader, writer) = rustix::pipe::pipe().unwrap();
        nonblocking(&reader).unwrap();
        let mut bytes = Vec::new();
        write(&writer, &[0xc3]).unwrap();
        assert_eq!(
            read_transfer(&reader, &mut bytes, TransferKind::Text),
            Ok(None)
        );
        write(&writer, &[0xa9]).unwrap();
        drop(writer);
        assert_eq!(
            read_transfer(&reader, &mut bytes, TransferKind::Text),
            Ok(Some(Transfer::Text("é".into())))
        );
    }

    #[test]
    fn over_limit_and_invalid_utf8_discard_the_offer() {
        for mut bytes in [vec![0; MAX_TRANSFER_BYTES], Vec::new()] {
            let (reader, writer) = rustix::pipe::pipe().unwrap();
            nonblocking(&reader).unwrap();
            write(&writer, &[0xff]).unwrap();
            drop(writer);
            assert!(read_transfer(&reader, &mut bytes, TransferKind::Text).is_err());
        }
    }
}

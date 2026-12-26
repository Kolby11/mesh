//! Hyprland treats duplicate ids as fatal protocol errors. Keep the optional
//! shortcut connection separate from every surface and the session lock.
use crate::{Backend, PresentationEngine};
use rustix::event::PollFlags;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use wayland_client::{
    ConnectError, Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle,
    backend::{ReadEventsGuard, WaylandError},
    globals::GlobalList,
    protocol::wl_registry::{self, WlRegistry},
};
use wayland_protocols_hyprland::global_shortcuts::v1::client::{
    hyprland_global_shortcut_v1::{self, HyprlandGlobalShortcutV1 as Shortcut},
    hyprland_global_shortcuts_manager_v1::HyprlandGlobalShortcutsManagerV1 as Manager,
};

impl PresentationEngine {
    /// Whether this compositor offers the global shortcut protocol.
    pub fn supports_global_shortcuts(&self) -> bool {
        matches!(&self.backend, Backend::WaylandSurface(bridge) if bridge.shortcuts.supported)
    }

    /// Replace the offered ids and localized descriptions. Pending presses
    /// from old registrations are discarded. The compositor owns all bindings.
    pub fn replace_global_shortcuts(&mut self, names: BTreeMap<String, String>) {
        if let Backend::WaylandSurface(bridge) = &mut self.backend {
            bridge.shortcuts.replace(names);
        }
    }

    /// Return presses in compositor order, excluding releases.
    pub fn take_global_shortcut_presses(&mut self) -> Vec<String> {
        match &mut self.backend {
            Backend::WaylandSurface(bridge) => bridge.shortcuts.take_presses(),
            _ => Vec::new(),
        }
    }
}

const MAX_BACKOFF: Duration = Duration::from_secs(30);

struct Retry {
    at: Instant,
    names: BTreeMap<String, String>,
}

#[derive(Default)]
pub(crate) struct GlobalShortcuts {
    supported: bool,
    client: Option<Client>,
    retry: Option<Retry>,
    failures: u32,
}

impl GlobalShortcuts {
    pub(crate) fn new(globals: &GlobalList, reconnectable: bool) -> Self {
        let supported = reconnectable
            && globals.contents().with_list(|list| {
                list.iter()
                    .any(|g| g.interface == Manager::interface().name && g.version >= 1)
            });
        Self {
            supported,
            ..Self::default()
        }
    }

    fn replace(&mut self, names: BTreeMap<String, String>) {
        if !self.supported {
            return;
        }
        if let Some(client) = &mut self.client {
            client.state.names = names;
            client.state.register(&client.queue.handle());
        } else if names.is_empty() {
            self.retry = None;
            self.failures = 0;
        } else if let Some(retry) = &mut self.retry {
            retry.names = names;
        } else {
            self.connect(names, Instant::now(), Connection::connect_to_env);
        }
    }

    fn connect(
        &mut self,
        names: BTreeMap<String, String>,
        now: Instant,
        open: impl FnOnce() -> Result<Connection, ConnectError>,
    ) {
        match open() {
            Ok(connection) => {
                let mut client = Client::new(connection);
                client.state.names = names;
                self.client = Some(client);
            }
            Err(error) => {
                tracing::warn!("global shortcuts unavailable: {error}");
                if matches!(error, ConnectError::NoCompositor) {
                    self.schedule_retry(names, now);
                }
            }
        }
    }

    fn schedule_retry(&mut self, names: BTreeMap<String, String>, now: Instant) {
        if names.is_empty() {
            return;
        }
        let delay = Duration::from_millis(250 << self.failures.min(7)).min(MAX_BACKOFF);
        self.failures = self.failures.saturating_add(1);
        self.retry = Some(Retry {
            at: now + delay,
            names,
        });
    }

    pub(crate) fn retry_deadline(&self) -> Option<Instant> {
        self.retry.as_ref().map(|retry| retry.at)
    }

    fn reconnect_if_due(
        &mut self,
        now: Instant,
        open: impl FnOnce() -> Result<Connection, ConnectError>,
    ) {
        if self.retry_deadline().is_some_and(|at| at <= now)
            && let Some(retry) = self.retry.take()
        {
            self.connect(retry.names, now, open);
        }
    }

    pub(crate) fn prepare_read(&self) -> Option<(ReadEventsGuard, PollFlags)> {
        let client = self.client.as_ref()?;
        let mut flags = PollFlags::IN;
        if client.flush_blocked {
            flags |= PollFlags::OUT;
        }
        Some((client.queue.prepare_read()?, flags))
    }

    fn take_presses(&mut self) -> Vec<String> {
        if self.retry.is_some() {
            self.reconnect_if_due(Instant::now(), Connection::connect_to_env);
        }
        let Some(client) = &mut self.client else {
            return Vec::new();
        };
        match client.dispatch() {
            Ok(()) => std::mem::take(&mut client.state.presses),
            Err(error) => {
                tracing::warn!("global shortcut connection closed: {error}");
                let names = std::mem::take(&mut client.state.names);
                if client.connected_at.elapsed() >= MAX_BACKOFF {
                    self.failures = 0;
                }
                self.client = None;
                // Duplicate ids and other protocol failures will recur until
                // the registrations change. Only retry transport failures.
                if matches!(error, DispatchError::Backend(WaylandError::Io(_))) {
                    self.schedule_retry(names, Instant::now());
                }
                Vec::new()
            }
        }
    }
}

struct Client {
    connected_at: Instant,
    queue: EventQueue<Registry>,
    state: Registry,
    flush_blocked: bool,
}

impl Client {
    fn new(connection: Connection) -> Self {
        let queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        Self {
            connected_at: Instant::now(),
            queue,
            state: Registry::default(),
            flush_blocked: false,
        }
    }

    fn dispatch(&mut self) -> Result<(), DispatchError> {
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.queue.dispatch_pending(&mut self.state)?;
        self.flush_blocked = match self.queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(error) => return Err(error.into()),
        };
        Ok(())
    }
}

#[derive(Default)]
struct Registry {
    manager: Option<(u32, Manager)>,
    names: BTreeMap<String, String>,
    registrations: Vec<Shortcut>,
    generation: u64,
    presses: Vec<String>,
}

impl Registry {
    fn register(&mut self, qh: &QueueHandle<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.presses.clear();
        for old in self.registrations.drain(..) {
            old.destroy();
        }
        let Some((_, manager)) = &self.manager else {
            return;
        };
        for (id, label) in &self.names {
            if id.contains('\0') || id.len() > 512 {
                continue;
            }
            let description = label
                .chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect();
            self.registrations.push(manager.register_shortcut(
                id.clone(),
                "mesh".into(),
                description,
                String::new(),
                qh,
                (self.generation, id.clone()),
            ));
        }
    }
}

impl Dispatch<WlRegistry, ()> for Registry {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == Manager::interface().name
                && version >= 1
                && state.manager.is_none() =>
            {
                state.manager = Some((name, registry.bind(name, 1, qh, ())));
                state.register(qh);
            }
            wl_registry::Event::GlobalRemove { name }
                if state.manager.as_ref().is_some_and(|(id, _)| *id == name) =>
            {
                if let Some((_, manager)) = state.manager.take() {
                    state.register(qh);
                    manager.destroy();
                }
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(Registry: ignore Manager);

impl Dispatch<Shortcut, (u64, String)> for Registry {
    fn event(
        state: &mut Self,
        _: &Shortcut,
        event: hyprland_global_shortcut_v1::Event,
        data: &(u64, String),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, hyprland_global_shortcut_v1::Event::Pressed { .. })
            && data.0 == state.generation
        {
            state.presses.push(data.1.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn request(server: &mut UnixStream) -> (u32, u32, Vec<u8>) {
        let mut word = || {
            let mut value = [0; 4];
            server.read_exact(&mut value).unwrap();
            u32::from_ne_bytes(value)
        };
        let object = word();
        let header = word();
        let mut payload = vec![0; ((header >> 16) - 8) as usize];
        server.read_exact(&mut payload).unwrap();
        (object, header & 0xffff, payload)
    }

    fn emit(server: &mut UnixStream, object: u32, opcode: u32, payload: &[u8]) {
        let header = ((8 + payload.len() as u32) << 16) | opcode;
        server.write_all(&object.to_ne_bytes()).unwrap();
        server.write_all(&header.to_ne_bytes()).unwrap();
        server.write_all(payload).unwrap();
    }

    fn string(value: &str) -> Vec<u8> {
        let mut bytes = ((value.len() + 1) as u32).to_ne_bytes().to_vec();
        bytes.extend(value.as_bytes());
        bytes.push(0);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
    }

    #[test]
    fn reconnect_uses_latest_names_and_stops_when_no_registrations_remain() {
        let mut shortcuts = GlobalShortcuts {
            supported: true,
            ..Default::default()
        };
        let mut now = Instant::now();
        let names = BTreeMap::from([("search".into(), "Search".into())]);
        shortcuts.connect(names, now, || Err(ConnectError::NoCompositor));
        let latest = BTreeMap::from([("clock".into(), "Clock".into())]);
        shortcuts.replace(latest.clone());
        for millis in [250, 500, 1000, 2000, 4000, 8000, 16000, 30000, 30000] {
            let at = now + Duration::from_millis(millis);
            assert_eq!(shortcuts.retry_deadline(), Some(at));
            shortcuts.reconnect_if_due(now, || panic!("early reconnect"));
            shortcuts.reconnect_if_due(at, || Err(ConnectError::NoCompositor));
            now = at;
        }
        assert_eq!(shortcuts.retry.as_ref().unwrap().names, latest);
        shortcuts.replace(BTreeMap::new());
        assert_eq!(shortcuts.retry_deadline(), None);
        shortcuts.reconnect_if_due(now + MAX_BACKOFF, || panic!("reconnected while locked"));
    }

    #[test]
    fn protocol_errors_do_not_start_a_reconnect_loop() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut shortcuts = GlobalShortcuts {
            supported: true,
            client: Some(Client::new(Connection::from_socket(client).unwrap())),
            ..Default::default()
        };
        shortcuts.replace(BTreeMap::from([("search".into(), "Search".into())]));
        let mut error = 1u32.to_ne_bytes().to_vec();
        error.extend(0u32.to_ne_bytes());
        error.extend(string("duplicate shortcut"));
        emit(&mut server, 1, 0, &error);
        assert!(shortcuts.take_presses().is_empty());
        assert!(shortcuts.client.is_none());
        assert_eq!(shortcuts.retry_deadline(), None);
    }

    #[test]
    fn native_registration_press_replacement_and_disconnect_are_local() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut shortcuts = GlobalShortcuts {
            supported: true,
            client: Some(Client::new(Connection::from_socket(client).unwrap())),
            ..Default::default()
        };
        shortcuts.replace(BTreeMap::from([("search".into(), "Hľadať".into())]));
        assert!(shortcuts.take_presses().is_empty());

        let (display, opcode, registry) = request(&mut server);
        assert_eq!((display, opcode), (1, 1));
        let registry = u32::from_ne_bytes(registry.try_into().unwrap());
        let mut global = 42u32.to_ne_bytes().to_vec();
        global.extend(string(Manager::interface().name));
        global.extend(1u32.to_ne_bytes());
        emit(&mut server, registry, 0, &global);
        assert!(shortcuts.take_presses().is_empty());

        let (target, opcode, bind) = request(&mut server);
        assert_eq!((target, opcode), (registry, 0));
        let manager = u32::from_ne_bytes(bind[bind.len() - 4..].try_into().unwrap());
        let (target, opcode, register) = request(&mut server);
        assert_eq!((target, opcode), (manager, 0));
        let shortcut = u32::from_ne_bytes(register[..4].try_into().unwrap());
        assert_eq!(
            register[4..],
            [
                string("search"),
                string("mesh"),
                string("Hľadať"),
                string("")
            ]
            .concat()
        );
        emit(&mut server, shortcut, 0, &[0; 12]);
        emit(&mut server, shortcut, 1, &[0; 12]);
        assert_eq!(shortcuts.take_presses(), ["search"]);

        emit(&mut server, shortcut, 0, &[0; 12]);
        shortcuts.replace(BTreeMap::from([("search".into(), "Search".into())]));
        assert!(shortcuts.take_presses().is_empty());
        assert_eq!(request(&mut server), (shortcut, 0, vec![]));
        let (_, _, register) = request(&mut server);
        let fresh = u32::from_ne_bytes(register[..4].try_into().unwrap());
        emit(&mut server, fresh, 0, &[0; 12]);
        assert_eq!(shortcuts.take_presses(), ["search"]);
        drop(server);
        assert!(shortcuts.take_presses().is_empty());
        assert!(shortcuts.client.is_none());
        let retry = shortcuts.retry_deadline().expect("transport retry");
        let (client, _server) = UnixStream::pair().unwrap();
        shortcuts.reconnect_if_due(retry, || Connection::from_socket(client));
        assert_eq!(shortcuts.retry_deadline(), None);
        let restored = &shortcuts.client.as_ref().unwrap().state;
        assert_eq!(restored.names["search"], "Search");
        assert!(restored.presses.is_empty());
    }
}

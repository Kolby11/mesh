//! Publishes a shipped widget on an AT-SPI bus and reads it back the way a
//! screen reader does.
//!
//! The test starts two `dbus-daemon`s of its own: one stands in for the
//! session bus and serves `org.a11y.Bus`, the other is the accessibility bus
//! and serves the registry socket. The user's session and accessibility
//! buses are never contacted. One test per process: `accesskit_unix` binds
//! its bus thread to the first address it sees.

use mesh_core_presentation::accessibility::AtSpiAccessibility;
use mesh_core_shell::harness::{ComponentHarness, MountOptions};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
// `AtspiRole` values.
const ROLE_FRAME: u32 = 23;
const ROLE_BUTTON: u32 = 43;
const COORD_SCREEN: u32 = 0;
const COORD_WINDOW: u32 = 1;

struct Daemon {
    child: Child,
    address: String,
}

impl Daemon {
    fn start(directory: &Path) -> Self {
        let mut child = Command::new("dbus-daemon")
            .arg("--session")
            .arg("--nofork")
            .arg("--print-address=1")
            .arg(format!("--address=unix:dir={}", directory.display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon is on PATH (the nix dev shell provides it)");
        let mut address = String::new();
        BufReader::new(child.stdout.take().expect("piped stdout"))
            .read_line(&mut address)
            .expect("dbus-daemon prints its address");
        let address = address.trim().to_string();
        assert!(address.starts_with("unix:"), "unexpected address {address:?}");
        Self { child, address }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct A11yBus {
    address: String,
}

#[zbus::interface(name = "org.a11y.Bus")]
impl A11yBus {
    fn get_address(&self) -> String {
        self.address.clone()
    }
}

struct Status {
    enabled: bool,
}

#[zbus::interface(name = "org.a11y.Status")]
impl Status {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[zbus(property)]
    fn set_is_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    #[zbus(property)]
    fn screen_reader_enabled(&self) -> bool {
        self.enabled
    }
}

/// The registry end of `org.a11y.atspi.Socket`: applications embed their root
/// here, which is how a screen reader learns their bus names.
struct Registry {
    applications: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.a11y.atspi.Socket")]
impl Registry {
    fn embed(
        &self,
        plug: (String, OwnedObjectPath),
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> ((String, OwnedObjectPath),) {
        self.applications.lock().unwrap().push(plug.0);
        let name = connection
            .unique_name()
            .map(|name| name.to_string())
            .unwrap_or_default();
        ((name, OwnedObjectPath::try_from(ROOT_PATH).unwrap()),)
    }
}

/// The screen reader's side: a connection to the accessibility bus.
struct Reader {
    runtime: tokio::runtime::Runtime,
    bus: zbus::Connection,
    session: zbus::Connection,
    applications: Arc<Mutex<Vec<String>>>,
    // Keep the served names alive.
    _services: Vec<zbus::Connection>,
}

type ObjectRef = (String, OwnedObjectPath);

impl Reader {
    fn connect(session_address: &str, a11y_address: &str) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let applications = Arc::new(Mutex::new(Vec::new()));
        let (session, bus, services) = runtime.block_on(async {
            let launcher = zbus::connection::Builder::address(session_address)
                .unwrap()
                .name("org.a11y.Bus")
                .unwrap()
                .serve_at(
                    "/org/a11y/bus",
                    A11yBus {
                        address: a11y_address.to_string(),
                    },
                )
                .unwrap()
                .serve_at("/org/a11y/bus", Status { enabled: false })
                .unwrap()
                .build()
                .await
                .unwrap();
            let registry = zbus::connection::Builder::address(a11y_address)
                .unwrap()
                .name("org.a11y.atspi.Registry")
                .unwrap()
                .serve_at(
                    ROOT_PATH,
                    Registry {
                        applications: Arc::clone(&applications),
                    },
                )
                .unwrap()
                .build()
                .await
                .unwrap();
            let session = zbus::connection::Builder::address(session_address)
                .unwrap()
                .build()
                .await
                .unwrap();
            let bus = zbus::connection::Builder::address(a11y_address)
                .unwrap()
                .build()
                .await
                .unwrap();
            (session, bus, vec![launcher, registry])
        });
        Self {
            runtime,
            bus,
            session,
            applications,
            _services: services,
        }
    }

    /// Turn the desktop's accessibility switch, as a starting screen reader does.
    fn set_enabled(&self, enabled: bool) {
        self.runtime
            .block_on(self.session.call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &("org.a11y.Status", "IsEnabled", Value::from(enabled)),
            ))
            .expect("IsEnabled is writable");
    }

    fn application(&self) -> Option<String> {
        self.applications.lock().unwrap().last().cloned()
    }

    fn call<B, R>(&self, object: &ObjectRef, interface: &str, method: &str, body: &B) -> zbus::Result<R>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'de> serde::Deserialize<'de> + zbus::zvariant::Type,
    {
        self.runtime.block_on(async {
            let reply = tokio::time::timeout(
                Duration::from_secs(5),
                self.bus.call_method(
                    Some(object.0.as_str()),
                    object.1.as_str(),
                    Some(interface),
                    method,
                    body,
                ),
            )
            .await
            .map_err(|_| zbus::Error::Failure(format!("{method} timed out")))??;
            reply.body().deserialize::<R>()
        })
    }

    fn name(&self, object: &ObjectRef) -> String {
        self.call::<_, OwnedValue>(
            object,
            "org.freedesktop.DBus.Properties",
            "Get",
            &(ACCESSIBLE, "Name"),
        )
        .ok()
        .and_then(|value| String::try_from(value).ok())
        .unwrap_or_default()
    }

    fn role(&self, object: &ObjectRef) -> u32 {
        self.call(object, ACCESSIBLE, "GetRole", &()).unwrap_or(0)
    }

    fn children(&self, object: &ObjectRef) -> Vec<ObjectRef> {
        self.call(object, ACCESSIBLE, "GetChildren", &())
            .unwrap_or_default()
    }

    /// Every accessible below the application root, parents first.
    fn tree(&self) -> Vec<(ObjectRef, u32, String)> {
        let Some(application) = self.application() else {
            return Vec::new();
        };
        let root = (application, OwnedObjectPath::try_from(ROOT_PATH).unwrap());
        let mut pending = self.children(&root);
        pending.reverse();
        let mut found = Vec::new();
        while let Some(object) = pending.pop() {
            let mut children = self.children(&object);
            children.reverse();
            pending.extend(children);
            found.push((object.clone(), self.role(&object), self.name(&object)));
        }
        found
    }

    /// The deepest match: a surface root can share its control's role and name.
    fn find(&self, role: u32, name: &str) -> Option<ObjectRef> {
        self.tree()
            .into_iter()
            .rfind(|(_, found_role, found_name)| *found_role == role && found_name.contains(name))
            .map(|(object, _, _)| object)
    }
}

/// Run shell turns until `done` holds, as the event loop would keep turning.
fn turn_until(
    harness: &mut ComponentHarness,
    what: &str,
    mut done: impl FnMut(&mut ComponentHarness) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        harness.accessibility_turn().unwrap();
        if done(harness) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_screen_reader_reads_a_widget_and_activates_its_button() {
    let sockets = tempfile::tempdir().unwrap();
    let session_daemon = Daemon::start(sockets.path());
    let a11y_daemon = Daemon::start(sockets.path());
    let reader = Reader::connect(&session_daemon.address, &a11y_daemon.address);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let mut state = serde_json::Map::new();
    state.insert("percent".into(), serde_json::json!(30));
    state.insert("muted".into(), serde_json::json!(false));
    let mut harness = ComponentHarness::mount(
        &root.join("config/module.json"),
        &root.join("modules/frontend/volume-widget"),
        "@mesh/volume-widget",
        &MountOptions {
            services: BTreeMap::from([("mesh.audio".to_string(), state)]),
            ..MountOptions::default()
        },
    )
    .unwrap();

    // SAFETY: the only test of this process, and the accessibility thread
    // that reads these does not exist yet.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &session_daemon.address);
        std::env::remove_var("AT_SPI_BUS_ADDRESS");
    }
    harness.publish_accessibility_to(Box::new(AtSpiAccessibility::new(|| {})));

    // Nothing listens: the shell does not even join the accessibility bus.
    let quiet_until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < quiet_until {
        harness.accessibility_turn().unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(reader.application(), None);

    reader.set_enabled(true);
    turn_until(&mut harness, "the volume button is published", |_| {
        reader.find(ROLE_BUTTON, "Volume").is_some()
    });
    let tree = reader.tree();
    assert_eq!(tree[0].1, ROLE_FRAME, "{tree:#?}");
    let button = reader.find(ROLE_BUTTON, "Volume").unwrap();
    assert!(reader.name(&button).contains("30"), "{tree:#?}");

    // The widget's manifest gives its surface root the button role too, and
    // the root is named by its text. It runs nothing when pressed, so it
    // offers no action and a press on it is refused.
    let surface_root = tree
        .iter()
        .find(|(_, role, name)| *role == ROLE_BUTTON && name.contains("Volume"))
        .map(|(object, _, _)| object.clone())
        .unwrap();
    assert_ne!(surface_root, button);
    assert!(
        reader
            .call::<_, bool>(&surface_root, "org.a11y.atspi.Action", "DoAction", &(0i32,))
            .is_err(),
        "a node without a handler has no action interface"
    );

    // Bounds are relative to the surface; a Wayland client has no screen
    // position, so screen coordinates say the same.
    let window: (i32, i32, i32, i32) = reader
        .call(&button, "org.a11y.atspi.Component", "GetExtents", &(COORD_WINDOW,))
        .unwrap();
    let screen: (i32, i32, i32, i32) = reader
        .call(&button, "org.a11y.atspi.Component", "GetExtents", &(COORD_SCREEN,))
        .unwrap();
    assert!(window.2 > 0 && window.3 > 0, "{window:?}");
    assert_eq!(window, screen);

    let actions: i32 = reader
        .call::<_, OwnedValue>(
            &button,
            "org.freedesktop.DBus.Properties",
            "Get",
            &("org.a11y.atspi.Action", "NActions"),
        )
        .ok()
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(0);
    assert_eq!(actions, 1);
    let done: bool = reader
        .call(&button, "org.a11y.atspi.Action", "DoAction", &(0i32,))
        .unwrap();
    assert!(done);
    turn_until(&mut harness, "the click reached the audio service", |harness| {
        !harness.calls().is_empty()
    });
    let calls = harness.calls();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    assert_eq!(calls[0].method, "set_muted");
    assert_eq!(calls[0].source_module_id, "@mesh/volume-widget");
    assert_eq!(calls[0].status, "completed");

    let mut state = serde_json::Map::new();
    state.insert("percent".into(), serde_json::json!(31));
    harness.set_service_state("mesh.audio", state).unwrap();
    turn_until(&mut harness, "the new level is in the button's name", |_| {
        reader.name(&button).contains("31")
    });

    reader.set_enabled(false);
    turn_until(&mut harness, "the tree is withdrawn", |_| {
        reader.find(ROLE_BUTTON, "Volume").is_none()
    });

    // A screen reader that starts again gets the tree again.
    reader.set_enabled(true);
    turn_until(&mut harness, "the tree is published again", |_| {
        reader.find(ROLE_BUTTON, "Volume").is_some()
    });
}

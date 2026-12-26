//! The agent on a private message bus with a stand-in polkitd and logind.
//! The system bus of the machine running the tests is never contacted.

use super::super::bus::{AgentBus, BusAddress, BusEvent, Wanted};
use super::super::{AgentReply, AgentStatus, AuthRequest};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const AGENT_PATH: &str = "/org/freedesktop/PolicyKit1/AuthenticationAgent";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";

struct Daemon {
    child: Child,
    address: String,
    _dir: tempfile::TempDir,
}

impl Daemon {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address=unix:dir={}", dir.path().display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon is on PATH (the nix dev shell provides it)");
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Self {
            child,
            address: address.trim().to_owned(),
            _dir: dir,
        }
    }

    async fn connect(&self) -> Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Slot {
    /// Bus name of the session's agent.
    agent: Option<String>,
    taken_elsewhere: bool,
    /// `(session, locale, object path)` of each accepted registration.
    accepted: Vec<(String, String, String)>,
}

struct Authority(Arc<Mutex<Slot>>);

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum PolkitError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    fn register_authentication_agent(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        subject: (String, HashMap<String, OwnedValue>),
        locale: String,
        object_path: String,
    ) -> Result<(), PolkitError> {
        let mut slot = self.0.lock().unwrap();
        if slot.taken_elsewhere || slot.agent.is_some() {
            return Err(PolkitError::Failed(
                "An authentication agent already exists for the given subject".into(),
            ));
        }
        assert_eq!(subject.0, "unix-session");
        let session = String::try_from(subject.1["session-id"].try_clone().unwrap()).unwrap();
        slot.agent = header.sender().map(ToString::to_string);
        slot.accepted.push((session, locale, object_path));
        Ok(())
    }
}

struct Logind;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    #[zbus(name = "GetSessionByPID")]
    fn get_session_by_pid(&self, _pid: u32) -> Result<OwnedObjectPath, PolkitError> {
        Err(PolkitError::Failed("a user service has no session".into()))
    }

    fn get_user(&self, _uid: u32) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/org/freedesktop/login1/user/self").unwrap()
    }
}

struct LogindUser;

#[zbus::interface(name = "org.freedesktop.login1.User")]
impl LogindUser {
    #[zbus(property)]
    fn display(&self) -> (String, OwnedObjectPath) {
        (
            "c7".into(),
            OwnedObjectPath::try_from("/org/freedesktop/login1/session/c7").unwrap(),
        )
    }
}

/// Serve polkitd's name from a new connection.
async fn polkitd(daemon: &Daemon, slot: &Arc<Mutex<Slot>>) -> Connection {
    let connection = daemon.connect().await;
    let server = connection.object_server();
    server
        .at(
            "/org/freedesktop/PolicyKit1/Authority",
            Authority(slot.clone()),
        )
        .await
        .unwrap();
    connection
        .request_name("org.freedesktop.PolicyKit1")
        .await
        .unwrap();
    connection
}

async fn logind(daemon: &Daemon) -> Connection {
    let connection = daemon.connect().await;
    let server = connection.object_server();
    server.at("/org/freedesktop/login1", Logind).await.unwrap();
    server
        .at("/org/freedesktop/login1/user/self", LogindUser)
        .await
        .unwrap();
    connection
        .request_name("org.freedesktop.login1")
        .await
        .unwrap();
    connection
}

async fn event(bus: &mut AgentBus) -> BusEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(event) = bus.next_event() {
            return event;
        }
        assert!(Instant::now() < deadline, "no event from the bus task");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn status(bus: &mut AgentBus, wanted: AgentStatus) -> Option<String> {
    loop {
        if let BusEvent::Status(status, reason) = event(bus).await
            && status == wanted
        {
            return reason;
        }
    }
}

fn start(daemon: &Daemon) -> AgentBus {
    let bus = AgentBus::start(
        &tokio::runtime::Handle::current(),
        BusAddress::Address(daemon.address.clone()),
        Arc::new(|| {}),
    );
    bus.want(Wanted {
        registered: true,
        locale: "sk_SK.UTF-8".into(),
    });
    bus
}

/// Call `BeginAuthentication` on the agent, as `caller`.
async fn begin(caller: Connection, agent: String, cookie: &str) -> zbus::Result<()> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let identities = vec![
        ("unix-user", HashMap::from([("uid", Value::from(uid))])),
        ("unix-user", HashMap::from([("uid", Value::from(0_u32))])),
        ("unix-group", HashMap::from([("gid", Value::from(1_u32))])),
    ];
    let pid = std::process::id().to_string();
    let details = HashMap::from([
        ("polkit.subject-pid", pid.as_str()),
        ("polkit.caller-pid", "1"),
        ("command_line", "/bin/true\n\u{202e}x"),
    ]);
    caller
        .call_method(
            Some(agent.as_str()),
            AGENT_PATH,
            Some(AGENT),
            "BeginAuthentication",
            &(
                "org.example.run",
                "Authentication is needed",
                "dialog-password",
                details,
                cookie,
                identities,
            ),
        )
        .await
        .map(|_| ())
}

async fn begun(bus: &mut AgentBus) -> AuthRequest {
    loop {
        if let BusEvent::Begin(request) = event(bus).await {
            return request;
        }
    }
}

fn error_name(result: zbus::Result<()>) -> String {
    match result {
        Err(zbus::Error::MethodError(name, _, _)) => name.to_string(),
        other => panic!("expected a method error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkitd_gets_one_answer_per_request_and_nobody_else_gets_any() {
    let daemon = Daemon::start();
    let slot = Arc::new(Mutex::new(Slot::default()));
    let polkit = polkitd(&daemon, &slot).await;
    let _logind = logind(&daemon).await;
    let mut bus = start(&daemon);
    status(&mut bus, AgentStatus::Registered).await;
    assert_eq!(
        slot.lock().unwrap().accepted,
        [(
            "c7".to_owned(),
            "sk_SK.UTF-8".to_owned(),
            AGENT_PATH.to_owned()
        )]
    );
    let agent = slot.lock().unwrap().agent.clone().unwrap();

    let stranger = daemon.connect().await;
    assert_eq!(
        error_name(begin(stranger.clone(), agent.clone(), "forged").await),
        "org.freedesktop.PolicyKit1.Error.NotAuthorized"
    );
    let withdrawn = stranger
        .call_method(
            Some(agent.as_str()),
            AGENT_PATH,
            Some(AGENT),
            "CancelAuthentication",
            &"cookie-1",
        )
        .await;
    assert_eq!(
        error_name(withdrawn.map(|_| ())),
        "org.freedesktop.PolicyKit1.Error.NotAuthorized"
    );
    assert!(bus.next_event().is_none(), "a stranger reaches nothing");

    for (cookie, reply, expected) in [
        ("cookie-1", Some(AgentReply::Completed), None),
        ("cookie-2", Some(AgentReply::Cancelled), Some("Cancelled")),
        (
            "cookie-3",
            Some(AgentReply::Failed("no".into())),
            Some("Failed"),
        ),
        ("cookie-4", None, Some("Failed")),
    ] {
        let call = tokio::spawn(begin(polkit.clone(), agent.clone(), cookie));
        let request = begun(&mut bus).await;
        assert_eq!(request.cookie.as_bytes(), cookie.as_bytes());
        assert_eq!(request.action_id, "org.example.run");
        assert_eq!(request.requester.pid, Some(std::process::id()));
        assert!(!request.requester.name.is_empty());
        assert_eq!(
            request.details.len(),
            1,
            "polkit's own entries are not details"
        );
        assert_eq!(request.details["command_line"], "/bin/true x");
        // SAFETY: getuid has no preconditions and cannot fail.
        assert_eq!(request.identities[0].uid, unsafe { libc::getuid() });
        assert!(request.identities.len() <= 2, "groups are not users");
        match reply {
            Some(reply) => request.reply.send(reply).unwrap(),
            None => drop(request),
        }
        let result = tokio::time::timeout(Duration::from_secs(10), call)
            .await
            .expect("the caller is never left hanging")
            .unwrap();
        match expected {
            None => result.unwrap(),
            Some(name) => assert_eq!(
                error_name(result),
                format!("org.freedesktop.PolicyKit1.Error.{name}")
            ),
        }
    }

    // polkitd can withdraw a request while it waits.
    let call = tokio::spawn(begin(polkit.clone(), agent.clone(), "cookie-5"));
    let request = begun(&mut bus).await;
    polkit
        .call_method(
            Some(agent.as_str()),
            AGENT_PATH,
            Some(AGENT),
            "CancelAuthentication",
            &"cookie-5",
        )
        .await
        .unwrap();
    match event(&mut bus).await {
        BusEvent::Withdraw(cookie) => assert_eq!(cookie.as_bytes(), b"cookie-5"),
        _ => panic!("expected the withdrawal"),
    }
    request.reply.send(AgentReply::Cancelled).unwrap();
    assert!(call.await.unwrap().is_err());

    // Turning the agent off gives the session back.
    bus.want(Wanted::default());
    let names = zbus::fdo::DBusProxy::new(&stranger).await.unwrap();
    let agent = zbus::names::BusName::try_from(agent).unwrap();
    for _ in 0..1000 {
        if !names.name_has_owner(agent.clone()).await.unwrap() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the agent stayed on the bus");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_agent_keeps_the_session_until_it_leaves() {
    let daemon = Daemon::start();
    let slot = Arc::new(Mutex::new(Slot {
        taken_elsewhere: true,
        ..Slot::default()
    }));
    let polkit = polkitd(&daemon, &slot).await;
    let _logind = logind(&daemon).await;
    let mut bus = start(&daemon);
    let reason = status(&mut bus, AgentStatus::OtherAgent).await;
    assert!(reason.unwrap().contains("already exists"));
    assert!(slot.lock().unwrap().accepted.is_empty());

    slot.lock().unwrap().taken_elsewhere = false;
    polkit
        .emit_signal(
            None::<&str>,
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
            "Changed",
            &(),
        )
        .await
        .unwrap();
    status(&mut bus, AgentStatus::Registered).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_polkitd_is_joined_again_and_its_predecessor_is_a_stranger() {
    let daemon = Daemon::start();
    let slot = Arc::new(Mutex::new(Slot::default()));
    let old = polkitd(&daemon, &slot).await;
    let _logind = logind(&daemon).await;
    let mut bus = start(&daemon);
    status(&mut bus, AgentStatus::Registered).await;
    let agent = slot.lock().unwrap().agent.take().unwrap();

    old.release_name("org.freedesktop.PolicyKit1")
        .await
        .unwrap();
    loop {
        if matches!(event(&mut bus).await, BusEvent::AuthorityLost) {
            break;
        }
    }
    status(&mut bus, AgentStatus::NoPolkit).await;
    assert_eq!(
        error_name(begin(old, agent, "late").await),
        "org.freedesktop.PolicyKit1.Error.NotAuthorized"
    );

    let _new = polkitd(&daemon, &slot).await;
    status(&mut bus, AgentStatus::Registered).await;
    assert_eq!(slot.lock().unwrap().accepted.len(), 2);
}

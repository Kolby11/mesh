//! The system-bus side of the authentication agent: registration with
//! polkitd and the `org.freedesktop.PolicyKit1.AuthenticationAgent` object.

use super::text::{self, clean};
use super::{AgentReply, AgentStatus, AuthRequest, Identity, Requester};
use mesh_core_frontend_shell_adapter::SessionSecret;
use std::collections::{BTreeMap, HashMap};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use zbus::export::futures_core::Stream;
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream};

const POLKIT_NAME: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT_PATH: &str = "/org/freedesktop/PolicyKit1/AuthenticationAgent";
const LOGIND_NAME: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";
/// polkitd announces nothing when an agent leaves, so a refused shell asks
/// again this often.
const RETRY_INTERVAL: Duration = Duration::from_secs(60);
/// polkitd's `Changed` signal comes in bursts.
const CHANGED_SETTLE: Duration = Duration::from_secs(1);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// polkit limits a cookie to 4096 bytes.
const MAX_COOKIE_BYTES: usize = 4096;
const MAX_IDENTITIES: usize = 32;
const MAX_DETAILS: usize = 32;

/// What the shell wants from the bus task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Wanted {
    pub(super) registered: bool,
    /// Language polkitd should word its messages in, as `sk_SK.UTF-8`.
    pub(super) locale: String,
}

pub(super) enum BusEvent {
    Status(AgentStatus, Option<String>),
    Begin(AuthRequest),
    Withdraw(SessionSecret),
    /// polkitd went away or restarted: its requests are void.
    AuthorityLost,
}

/// The running bus task. Dropping it ends the registration, because polkitd
/// forgets an agent whose connection closes.
pub(in crate::shell) struct AgentBus {
    wanted: watch::Sender<Wanted>,
    events: mpsc::UnboundedReceiver<BusEvent>,
    task: tokio::task::AbortHandle,
}

impl AgentBus {
    pub(in crate::shell) fn start(
        handle: &tokio::runtime::Handle,
        address: BusAddress,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (wanted, wanted_changes) = watch::channel(Wanted::default());
        let (sender, events) = mpsc::unbounded_channel();
        let outbox = Outbox { sender, wake };
        let task = handle
            .spawn(serve(address, wanted_changes, outbox))
            .abort_handle();
        Self {
            wanted,
            events,
            task,
        }
    }

    pub(super) fn want(&self, wanted: Wanted) {
        self.wanted.send_if_modified(|current| {
            let changed = *current != wanted;
            if changed {
                *current = wanted;
            }
            changed
        });
    }

    pub(super) fn next_event(&mut self) -> Option<BusEvent> {
        self.events.try_recv().ok()
    }
}

impl Drop for AgentBus {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Debug, Clone)]
pub(in crate::shell) enum BusAddress {
    System,
    #[cfg(test)]
    Address(String),
}

impl BusAddress {
    async fn connect(&self) -> zbus::Result<Connection> {
        match self {
            Self::System => Connection::system().await,
            #[cfg(test)]
            Self::Address(address) => {
                zbus::connection::Builder::address(address.as_str())?
                    .build()
                    .await
            }
        }
    }
}

#[derive(Clone)]
struct Outbox {
    sender: mpsc::UnboundedSender<BusEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Outbox {
    /// Whether the shell is still there to take the event.
    fn send(&self, event: BusEvent) -> bool {
        let sent = self.sender.send(event).is_ok();
        (self.wake)();
        sent
    }
}

async fn serve(address: BusAddress, mut wanted: watch::Receiver<Wanted>, outbox: Outbox) {
    loop {
        if wanted.wait_for(|wanted| wanted.registered).await.is_err() {
            return;
        }
        let request = wanted.borrow_and_update().clone();
        outbox.send(BusEvent::Status(AgentStatus::Registering, None));
        let ended = tokio::select! {
            ended = hold_registration(&address, &request, &outbox) => ended,
            changed = wanted.changed() => {
                // Dropping the connection withdraws the registration.
                outbox.send(BusEvent::AuthorityLost);
                if changed.is_err() {
                    return;
                }
                continue;
            }
        };
        outbox.send(BusEvent::AuthorityLost);
        outbox.send(BusEvent::Status(
            AgentStatus::NoPolkit,
            Some(clean(&ended.to_string(), text::MESSAGE_CHARS)),
        ));
        tokio::select! {
            () = tokio::time::sleep(RETRY_INTERVAL) => {}
            changed = wanted.changed() => if changed.is_err() { return },
        }
    }
}

/// Stay registered, or keep trying while another agent holds the session.
/// Returns only when the bus connection is unusable.
async fn hold_registration(address: &BusAddress, wanted: &Wanted, outbox: &Outbox) -> zbus::Error {
    match try_hold_registration(address, wanted, outbox).await {
        Ok(()) => zbus::Error::Failure("the system bus closed the connection".into()),
        Err(error) => error,
    }
}

async fn try_hold_registration(
    address: &BusAddress,
    wanted: &Wanted,
    outbox: &Outbox,
) -> zbus::Result<()> {
    let connection = tokio::time::timeout(CALL_TIMEOUT, address.connect())
        .await
        .map_err(|_| zbus::Error::Failure("the system bus did not answer".into()))??;
    let authority = Arc::new(Mutex::new(None));
    connection
        .object_server()
        .at(
            AGENT_PATH,
            Agent {
                authority: Arc::clone(&authority),
                outbox: outbox.clone(),
            },
        )
        .await?;
    let owner_rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, POLKIT_NAME)?
        .build();
    let mut owners = MessageStream::for_match_rule(owner_rule, &connection, None).await?;
    let changed_rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(POLKIT_NAME)?
        .interface(AUTHORITY_INTERFACE)?
        .member("Changed")?
        .build();
    let mut changes = MessageStream::for_match_rule(changed_rule, &connection, None).await?;

    loop {
        let (status, reason) = register(&connection, wanted, &authority).await;
        let registered = status == AgentStatus::Registered;
        outbox.send(BusEvent::Status(status, reason));
        let retry = tokio::time::sleep(RETRY_INTERVAL);
        tokio::pin!(retry);
        // Both streams are read in every state: an unread one would stall
        // the connection once its queue fills.
        loop {
            tokio::select! {
                changed = next(&mut owners) => {
                    let Some(message) = changed else { return Ok(()) };
                    let (_, _, owner) = message?
                        .body()
                        .deserialize::<(String, String, String)>()?;
                    // The start that `register` itself asked for.
                    if lock(&authority).as_deref() == Some(owner.as_str()) {
                        continue;
                    }
                    *lock(&authority) = None;
                    outbox.send(BusEvent::AuthorityLost);
                    break;
                }
                changed = next(&mut changes) => {
                    let Some(message) = changed else { return Ok(()) };
                    message?;
                    if !registered {
                        retry
                            .as_mut()
                            .reset(tokio::time::Instant::now() + CHANGED_SETTLE);
                    }
                }
                () = &mut retry, if !registered => break,
            }
        }
    }
}

async fn next(stream: &mut MessageStream) -> Option<zbus::Result<zbus::Message>> {
    std::future::poll_fn(|context| Pin::new(&mut *stream).poll_next(context)).await
}

fn lock(authority: &Mutex<Option<String>>) -> std::sync::MutexGuard<'_, Option<String>> {
    authority
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Register once. The authority's bus name is recorded first, so a request
/// that follows at once already has a caller to match.
async fn register(
    connection: &Connection,
    wanted: &Wanted,
    authority: &Mutex<Option<String>>,
) -> (AgentStatus, Option<String>) {
    let failed = |status, reason: String| (status, Some(clean(&reason, text::MESSAGE_CHARS)));
    let owner = match authority_owner(connection).await {
        Ok(owner) => owner,
        Err(error) => return failed(AgentStatus::NoPolkit, describe(&error)),
    };
    *lock(authority) = Some(owner.clone());
    let Some(session) = session_id(connection).await else {
        return failed(
            AgentStatus::NoSession,
            "the shell does not belong to a login session".into(),
        );
    };
    let subject = (
        "unix-session",
        HashMap::from([("session-id", Value::from(session.as_str()))]),
    );
    match call(
        connection,
        &owner,
        AUTHORITY_PATH,
        AUTHORITY_INTERFACE,
        "RegisterAuthenticationAgent",
        &(subject, wanted.locale.as_str(), AGENT_PATH),
    )
    .await
    {
        Ok(_) => (AgentStatus::Registered, None),
        Err(error) => {
            let reason = describe(&error);
            // polkit has no error name of its own for a taken session.
            let status = if reason.contains("already exists") {
                AgentStatus::OtherAgent
            } else {
                AgentStatus::NoPolkit
            };
            failed(status, reason)
        }
    }
}

fn describe(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(_, Some(detail), _) => detail.clone(),
        other => other.to_string(),
    }
}

async fn call<B: serde::Serialize + zbus::zvariant::DynamicType>(
    connection: &Connection,
    destination: &str,
    path: &str,
    interface: &str,
    method: &str,
    body: &B,
) -> zbus::Result<zbus::Message> {
    tokio::time::timeout(
        CALL_TIMEOUT,
        connection.call_method(Some(destination), path, Some(interface), method, body),
    )
    .await
    .map_err(|_| zbus::Error::Failure(format!("{method} did not answer")))?
}

/// The unique name polkitd has now, starting it if needed.
async fn authority_owner(connection: &Connection) -> zbus::Result<String> {
    let bus = "org.freedesktop.DBus";
    let path = "/org/freedesktop/DBus";
    // Fails when polkit is not installed; the lookup below then reports it.
    let _ = call(
        connection,
        bus,
        path,
        bus,
        "StartServiceByName",
        &(POLKIT_NAME, 0_u32),
    )
    .await;
    call(connection, bus, path, bus, "GetNameOwner", &POLKIT_NAME)
        .await?
        .body()
        .deserialize::<String>()
}

/// The logind session polkit files this process under: its own, or the
/// user's graphical one when it runs as a user service.
async fn session_id(connection: &Connection) -> Option<String> {
    let own = async {
        let reply = call(
            connection,
            LOGIND_NAME,
            LOGIND_PATH,
            LOGIND_MANAGER,
            "GetSessionByPID",
            &std::process::id(),
        )
        .await
        .ok()?;
        let path = reply.body().deserialize::<OwnedObjectPath>().ok()?;
        let id = property(
            connection,
            path.as_str(),
            "org.freedesktop.login1.Session",
            "Id",
        )
        .await?;
        String::try_from(id).ok()
    };
    let display = async {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let reply = call(
            connection,
            LOGIND_NAME,
            LOGIND_PATH,
            LOGIND_MANAGER,
            "GetUser",
            &uid,
        )
        .await
        .ok()?;
        let path = reply.body().deserialize::<OwnedObjectPath>().ok()?;
        let display = property(
            connection,
            path.as_str(),
            "org.freedesktop.login1.User",
            "Display",
        )
        .await?;
        let (id, _) = <(String, OwnedObjectPath)>::try_from(display).ok()?;
        Some(id)
    };
    if let Some(id) = own.await.filter(|id| !id.is_empty()) {
        return Some(id);
    }
    if let Some(id) = display.await.filter(|id| !id.is_empty()) {
        return Some(id);
    }
    std::env::var("XDG_SESSION_ID")
        .ok()
        .filter(|id| !id.is_empty())
}

async fn property(
    connection: &Connection,
    path: &str,
    interface: &str,
    name: &str,
) -> Option<OwnedValue> {
    call(
        connection,
        LOGIND_NAME,
        path,
        "org.freedesktop.DBus.Properties",
        "Get",
        &(interface, name),
    )
    .await
    .ok()?
    .body()
    .deserialize::<OwnedValue>()
    .ok()
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    /// polkit reports this one to the program as "dismissed".
    Cancelled(String),
    NotAuthorized(String),
}

struct Agent {
    /// polkitd's unique bus name; only root can own its well-known one.
    authority: Arc<Mutex<Option<String>>>,
    outbox: Outbox,
}

impl Agent {
    fn check_caller(&self, header: &Header<'_>) -> Result<(), AgentError> {
        let authority = lock(&self.authority);
        match (header.sender(), authority.as_deref()) {
            (Some(sender), Some(authority)) if sender.as_str() == authority => Ok(()),
            (sender, _) => {
                tracing::warn!(
                    sender = sender.map(|sender| sender.as_str()),
                    "refused an authentication call that did not come from polkitd"
                );
                Err(AgentError::NotAuthorized(
                    "only polkitd may call this agent".into(),
                ))
            }
        }
    }
}

type SubjectDetails = HashMap<String, OwnedValue>;

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    #[allow(clippy::too_many_arguments)]
    async fn begin_authentication(
        &self,
        #[zbus(header)] header: Header<'_>,
        action_id: String,
        message: String,
        icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, SubjectDetails)>,
    ) -> Result<(), AgentError> {
        let cookie = SessionSecret::from_string(cookie);
        self.check_caller(&header)?;
        if cookie.is_empty()
            || cookie.as_bytes().len() > MAX_COOKIE_BYTES
            || cookie.as_bytes().contains(&b'\n')
        {
            return Err(AgentError::Failed(
                "the request has no usable cookie".into(),
            ));
        }
        let (reply, outcome) = oneshot::channel();
        let request = AuthRequest {
            action_id: clean(&action_id, text::DETAIL_CHARS),
            message: clean(&message, text::MESSAGE_CHARS),
            icon: clean(&icon_name, text::NAME_CHARS),
            requester: requester(&details),
            details: shown_details(details),
            identities: unix_users(&identities),
            cookie,
            reply,
        };
        if !self.outbox.send(BusEvent::Begin(request)) {
            return Err(AgentError::Failed("the shell is shutting down".into()));
        }
        match outcome.await {
            Ok(AgentReply::Completed) => Ok(()),
            Ok(AgentReply::Cancelled) => {
                Err(AgentError::Cancelled("the request was dismissed".into()))
            }
            Ok(AgentReply::Failed(reason)) => Err(AgentError::Failed(reason)),
            Err(_) => Err(AgentError::Failed("the shell dropped the request".into())),
        }
    }

    async fn cancel_authentication(
        &self,
        #[zbus(header)] header: Header<'_>,
        cookie: String,
    ) -> Result<(), AgentError> {
        let cookie = SessionSecret::from_string(cookie);
        self.check_caller(&header)?;
        self.outbox.send(BusEvent::Withdraw(cookie));
        Ok(())
    }
}

/// What the program told polkit about the request. polkit's own `polkit.`
/// entries become [`Requester`].
fn shown_details(details: HashMap<String, String>) -> BTreeMap<String, String> {
    let details = details
        .into_iter()
        .filter(|(key, _)| !key.starts_with("polkit."))
        .collect::<BTreeMap<_, _>>();
    details
        .into_iter()
        .take(MAX_DETAILS)
        .map(|(key, value)| {
            (
                clean(&key, text::NAME_CHARS),
                clean(&value, text::DETAIL_CHARS),
            )
        })
        .collect()
}

fn requester(details: &HashMap<String, String>) -> Requester {
    let pid = ["polkit.subject-pid", "polkit.caller-pid"]
        .iter()
        .find_map(|key| details.get(*key)?.parse::<u32>().ok())
        .filter(|pid| *pid > 0);
    let Some(pid) = pid else {
        return Requester::default();
    };
    // Another user's `exe` link is unreadable; `comm` always is, though a
    // process can choose it.
    let path = std::fs::read_link(format!("/proc/{pid}/exe"))
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = std::path::Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok())
        .unwrap_or_default();
    Requester {
        pid: Some(pid),
        name: clean(&name, text::NAME_CHARS),
        path: clean(&path, text::DETAIL_CHARS),
    }
}

/// polkitd expands groups into users before it asks an agent.
fn unix_users(identities: &[(String, SubjectDetails)]) -> Vec<Identity> {
    let mut users = Vec::<Identity>::new();
    for (kind, details) in identities {
        if kind != "unix-user" || users.len() >= MAX_IDENTITIES {
            continue;
        }
        let Some(uid) = details.get("uid").and_then(|uid| u32::try_from(uid).ok()) else {
            continue;
        };
        if users.iter().any(|user| user.uid == uid) {
            continue;
        }
        if let Some((name, real_name)) = user_names(uid) {
            users.push(Identity {
                uid,
                name,
                real_name: clean(&real_name, text::NAME_CHARS),
            });
        }
    }
    users
}

fn user_names(uid: u32) -> Option<(String, String)> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0; 16 * 1024];
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call, and the length is the
    // buffer's own.
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut found,
        )
    };
    if status != 0 || found.is_null() {
        return None;
    }
    let read = |field: *const libc::c_char| {
        if field.is_null() {
            return String::new();
        }
        // SAFETY: non-null passwd fields are NUL-terminated strings inside
        // `buffer`, which outlives this read.
        unsafe { std::ffi::CStr::from_ptr(field) }
            .to_string_lossy()
            .into_owned()
    };
    // SAFETY: a non-null `found` points at the entry the call filled in.
    let (name, gecos) = unsafe { (read((*found).pw_name), read((*found).pw_gecos)) };
    let real_name = gecos
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    (!name.is_empty()).then_some((name, real_name))
}

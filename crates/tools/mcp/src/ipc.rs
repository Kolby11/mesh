//! A blocking client of the automation socket
//! (docs/spec/11-automation-ipc.md).

use crate::token;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PROTOCOL: &str = "1.0";
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const CONSENT_POLL: Duration = Duration::from_millis(400);

/// Where the shell serves automation, as the shell itself computes it.
pub fn default_socket_path() -> PathBuf {
    let from_env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(path) = from_env("MESH_AUTOMATION_SOCKET") {
        return path;
    }
    from_env("XDG_RUNTIME_DIR")
        .map(|runtime| runtime.join("mesh"))
        .unwrap_or_else(|| PathBuf::from("/tmp").join(format!("mesh-{}", uid())))
        .join("automation.sock")
}

fn uid() -> u32 {
    unsafe extern "C" {
        safe fn getuid() -> u32;
    }
    getuid()
}

/// Why a call failed, in words for the person or agent that made it.
#[derive(Debug, Clone, PartialEq)]
pub struct CallError {
    /// The IPC's `data.kind`, or `not_running`, `no_grant`, `connection`.
    pub kind: String,
    pub message: String,
}

impl CallError {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.to_string(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Read,
    Act,
}

impl Need {
    fn scope(self) -> &'static str {
        match self {
            Self::Read => "automation.read",
            Self::Act => "automation.act",
        }
    }
}

pub struct Client {
    pub name: String,
    pub socket: PathBuf,
    /// Never ask for `automation.act`.
    pub read_only: bool,
    /// How long one call waits for the user to answer the consent prompt.
    pub consent_wait: Duration,
    connection: Option<Connection>,
}

struct Connection {
    reader: BufReader<UnixStream>,
    next_id: u64,
    granted: Vec<String>,
}

impl Client {
    pub fn new(name: String, socket: PathBuf, read_only: bool, consent_wait: Duration) -> Self {
        Self {
            name,
            socket,
            read_only,
            consent_wait,
            connection: None,
        }
    }

    /// Call `method`, connecting and asking for consent first when needed.
    pub fn call(&mut self, need: Need, method: &str, params: Value) -> Result<Value, CallError> {
        self.ensure_granted(need)?;
        let result = self.exchange(method, &params);
        match &result {
            // The shell restarted since the last call; nothing was run yet.
            Err(error) if error.kind == "unsent" => {
                self.ensure_granted(need)?;
                self.exchange(method, &params)
            }
            Err(error) if error.kind == "unauthorized" => {
                // Revoked since the last hello. The next call asks again.
                self.connection = None;
                result
            }
            _ => result,
        }
        .map_err(|error| match error.kind.as_str() {
            "unsent" => CallError::new("connection", error.message),
            _ => error,
        })
    }

    fn ensure_granted(&mut self, need: Need) -> Result<(), CallError> {
        if self.connection.is_none() {
            self.connection = Some(Connection::open(&self.socket)?);
            // A held grant is used as it is; only a call that needs more asks.
            if token::load(&self.name).is_some() {
                self.hello(false)?;
            }
        }
        if self.holds(need) {
            return Ok(());
        }
        let deadline = Instant::now() + self.consent_wait;
        let mut answer = self.hello(true)?;
        loop {
            if self.holds(need) {
                return Ok(());
            }
            let waiting = answer["status"] == "pending" || answer["consent"]["waiting"] == true;
            if !waiting || Instant::now() >= deadline {
                return Err(self.no_grant(need, &answer));
            }
            std::thread::sleep(CONSENT_POLL.min(self.consent_wait));
            // The token may have been stored by `mesh-shell automation grant`
            // or by another session of this client.
            answer = self.hello(true)?;
        }
    }

    fn holds(&self, need: Need) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|connection| connection.granted.iter().any(|scope| scope == need.scope()))
    }

    fn hello(&mut self, ask: bool) -> Result<Value, CallError> {
        let mut scopes = vec![Need::Read.scope()];
        if !self.read_only {
            scopes.push(Need::Act.scope());
        }
        let mut params = json!({
            "client": self.name,
            "protocol": PROTOCOL,
            "scopes": scopes,
            "ask": ask,
        });
        if let Some(token) = token::load(&self.name) {
            params["token"] = token.into();
        }
        let answer = self
            .exchange("automation.hello", &params)
            .map_err(|error| match error.kind.as_str() {
                "unsent" => CallError::new("connection", error.message),
                _ => error,
            })?;
        if let Some(token) = answer["token"].as_str()
            && let Err(error) = token::save(&self.name, token)
        {
            eprintln!(
                "mesh-mcp: the grant works for this session only; cannot store its token: {error}"
            );
        }
        if let Some(connection) = self.connection.as_mut() {
            connection.granted = answer["granted"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|scope| scope.as_str().map(str::to_string))
                .collect();
        }
        Ok(answer)
    }

    fn no_grant(&self, need: Need, answer: &Value) -> CallError {
        let command = answer["consent"]["command"]
            .as_str()
            .unwrap_or("mesh-shell automation grant");
        let name = &self.name;
        let message = match answer["status"].as_str() {
            Some("locked") => {
                return CallError::new(
                    "session_locked",
                    "The desktop is locked. Access can be granted once the user unlocks it.",
                );
            }
            Some("denied") => format!(
                "The user denied \"{name}\" access to the MESH desktop shell. Do not retry; \
                 the user can change this with `{command}`."
            ),
            _ if answer["consent"]["waiting"] != true && answer["status"] == "partial" => format!(
                "\"{name}\" may read the MESH desktop shell but was not allowed {} ({}). \
                 The user can allow it with `{command}`.",
                "to act on it",
                need.scope()
            ),
            _ if answer["consent"]["prompt"] == true => format!(
                "The user has not yet answered whether \"{name}\" may use the MESH desktop shell. \
                 Ask them to answer the prompt on their desktop, then call this tool again."
            ),
            _ => format!(
                "\"{name}\" needs the user's permission to use the MESH desktop shell, and this \
                 shell shows no prompt for it. Ask the user to run `{command}` in a terminal, \
                 then call this tool again."
            ),
        };
        CallError::new("no_grant", message)
    }

    fn exchange(&mut self, method: &str, params: &Value) -> Result<Value, CallError> {
        let Some(connection) = self.connection.as_mut() else {
            return Err(CallError::new("unsent", "not connected to the shell"));
        };
        let result = connection.exchange(method, params);
        if matches!(&result, Err(error) if matches!(error.kind.as_str(), "unsent" | "connection")) {
            self.connection = None;
        }
        result
    }
}

impl Connection {
    fn open(socket: &Path) -> Result<Self, CallError> {
        let stream = UnixStream::connect(socket).map_err(|error| {
            let reason = match error.kind() {
                ErrorKind::NotFound | ErrorKind::ConnectionRefused => {
                    "The MESH shell is not running, or it is a build without automation"
                }
                _ => "The MESH shell cannot be reached",
            };
            CallError::new(
                "not_running",
                format!("{reason} ({}: {error}).", socket.display()),
            )
        })?;
        stream
            .set_read_timeout(Some(READ_TIMEOUT))
            .and_then(|()| stream.set_write_timeout(Some(READ_TIMEOUT)))
            .map_err(|error| CallError::new("connection", error.to_string()))?;
        Ok(Self {
            reader: BufReader::new(stream),
            next_id: 1,
            granted: Vec::new(),
        })
    }

    fn exchange(&mut self, method: &str, params: &Value) -> Result<Value, CallError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.reader
            .get_mut()
            .write_all(format!("{request}\n").as_bytes())
            .map_err(|error| {
                CallError::new("unsent", format!("The MESH shell went away: {error}."))
            })?;
        let lost = |detail: String| {
            CallError::new(
                "connection",
                format!(
                    "The MESH shell did not answer ({detail}). Whether the call took effect is unknown."
                ),
            )
        };
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Err(lost("the connection closed".into())),
                Ok(_) => {}
                Err(error) => return Err(lost(error.to_string())),
            }
            let mut message: Value =
                serde_json::from_str(&line).map_err(|error| lost(error.to_string()))?;
            // Notifications carry no id; an answer to a call that timed out
            // carries an older one.
            if message["id"] != id {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(CallError::new(
                    error["data"]["kind"].as_str().unwrap_or("error"),
                    error["message"]
                        .as_str()
                        .unwrap_or("the shell refused the call"),
                ));
            }
            return Ok(message["result"].take());
        }
    }
}

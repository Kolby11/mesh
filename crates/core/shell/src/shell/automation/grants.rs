//! Who may use the automation socket, and who is asking
//! (docs/spec/11-automation-ipc.md §2).
//!
//! A grant is bound to a random token handed to the client once. Only its
//! digest is stored, so reading the settings does not reveal a usable one.

use super::protocol::RpcError;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Section of `shell` in the shared settings document that holds the grants.
pub(in crate::shell) const SETTINGS_SECTION: &str = "automation";
pub(super) const CLIENTS_FIELD: &str = "clients";

const MAX_PENDING: usize = 4;
const PENDING_LIFETIME: Duration = Duration::from_secs(5 * 60);
/// How long a denied client is answered `denied` without asking the user again.
const DENIAL_COOLDOWN: Duration = Duration::from_secs(10 * 60);
const MAX_DENIALS: usize = 64;
/// The prompt must have been on screen this long before it can be approved, so
/// a click or key meant for what it covered does not approve it.
pub(super) const APPROVAL_DELAY: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::shell) struct Scopes {
    pub(super) read: bool,
    pub(super) act: bool,
}

impl Scopes {
    pub(super) const NONE: Self = Self {
        read: false,
        act: false,
    };
    pub(in crate::shell) const READ: Self = Self {
        read: true,
        act: false,
    };
    pub(in crate::shell) const ALL: Self = Self {
        read: true,
        act: true,
    };

    pub(super) fn is_empty(self) -> bool {
        self == Self::NONE
    }

    pub(super) fn intersect(self, other: Self) -> Self {
        Self {
            read: self.read && other.read,
            act: self.act && other.act,
        }
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            read: self.read || other.read,
            act: self.act || other.act,
        }
    }

    pub(super) fn to_json(self) -> Value {
        let mut names = Vec::new();
        if self.read {
            names.push("automation.read");
        }
        if self.act {
            names.push("automation.act");
        }
        json!(names)
    }

    /// `None` when `value` is not a list of known scope names.
    pub(super) fn from_json(value: &Value) -> Option<Self> {
        value
            .as_array()?
            .iter()
            .try_fold(Self::NONE, |scopes, name| match name.as_str()? {
                "automation.read" => Some(scopes.union(Self::READ)),
                "automation.act" => Some(Self {
                    act: true,
                    ..scopes
                }),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Grant {
    pub(super) scopes: Scopes,
    pub(super) token_digest: String,
    pub(super) granted_at: u64,
}

impl Grant {
    fn from_json(value: &Value) -> Option<Self> {
        let token_digest = value.get("token_sha256")?.as_str()?;
        let digest_is_valid =
            token_digest.len() == 64 && token_digest.bytes().all(|byte| byte.is_ascii_hexdigit());
        Some(Self {
            scopes: Scopes::from_json(value.get("scopes")?).filter(|scopes| !scopes.is_empty())?,
            token_digest: digest_is_valid.then(|| token_digest.to_ascii_lowercase())?,
            granted_at: value.get("granted_at").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "scopes": self.scopes.to_json(),
            "token_sha256": self.token_digest,
            "granted_at": self.granted_at,
        })
    }
}

/// The grants a `shell` settings namespace holds. A malformed entry grants
/// nothing.
pub(super) fn grants_from_shell_settings(shell: &Value) -> BTreeMap<String, Grant> {
    shell
        .get(SETTINGS_SECTION)
        .and_then(|section| section.get(CLIENTS_FIELD))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, _)| valid_client_name(name))
        .filter_map(|(name, grant)| Some((name.clone(), Grant::from_json(grant)?)))
        .collect()
}

/// Client names are shown to the user, name a settings key and a token file.
pub(in crate::shell) fn valid_client_name(name: &str) -> bool {
    name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// 256 random bits as hexadecimal text.
pub(super) fn new_token() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

pub(super) fn token_digest(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// One client waiting for the user's decision.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub(super) id: u64,
    pub(super) connection: u64,
    pub(super) client: String,
    pub(super) scopes: Scopes,
    pub(super) process: Option<String>,
    /// A grant for this name exists that the client could not prove it holds.
    pub(super) name_taken: bool,
    /// The client holds a valid, narrower grant and asks for more.
    pub(super) widens: bool,
    created: Instant,
    requested_at: u64,
    /// When the prompt for this request was first on screen.
    presented: Option<Instant>,
}

impl Pending {
    pub(super) fn to_json(&self) -> Value {
        json!({
            "id": self.id.to_string(),
            "client": self.client,
            "scopes": self.scopes.to_json(),
            "process": self.process,
            "name_taken": self.name_taken,
            "widens": self.widens,
            "requested_at": self.requested_at,
            "expires_at": self.requested_at + PENDING_LIFETIME.as_secs(),
        })
    }
}

/// Requests in the order they arrived; only the first can be decided.
#[derive(Debug, Default)]
pub(super) struct ConsentQueue {
    pending: Vec<Pending>,
    denials: Vec<(String, Instant)>,
    last_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    Pending,
    /// Another connection already asks under this name.
    PendingElsewhere,
    Denied,
}

pub(super) struct NewRequest<'a> {
    pub(super) connection: u64,
    pub(super) client: &'a str,
    pub(super) scopes: Scopes,
    pub(super) process: Option<String>,
    pub(super) name_taken: bool,
    pub(super) widens: bool,
}

impl ConsentQueue {
    pub(super) fn ask(&mut self, request: NewRequest<'_>, now: Instant) -> Result<Ask, RpcError> {
        if let Some(pending) = self
            .pending
            .iter_mut()
            .find(|pending| pending.client == request.client)
        {
            if pending.connection != request.connection {
                return Ok(Ask::PendingElsewhere);
            }
            // What the user is being shown never changes under them.
            if pending.scopes == request.scopes {
                return Ok(Ask::Pending);
            }
            let id = pending.id;
            self.pending.retain(|pending| pending.id != id);
        }
        if self
            .denials
            .iter()
            .any(|(client, until)| client == request.client && *until > now)
        {
            return Ok(Ask::Denied);
        }
        if self.pending.len() >= MAX_PENDING {
            return Err(RpcError::refused(
                "busy",
                "too many clients are waiting for the user's decision",
            ));
        }
        self.last_id += 1;
        self.pending.push(Pending {
            id: self.last_id,
            connection: request.connection,
            client: request.client.to_string(),
            scopes: request.scopes,
            process: request.process,
            name_taken: request.name_taken,
            widens: request.widens,
            created: now,
            requested_at: unix_now(),
            presented: None,
        });
        Ok(Ask::Pending)
    }

    pub(super) fn all(&self) -> &[Pending] {
        &self.pending
    }

    /// Record whether the prompt is on screen now. It shows the first request.
    pub(super) fn present(&mut self, shown: bool, now: Instant) {
        for (index, pending) in self.pending.iter_mut().enumerate() {
            if shown && index == 0 {
                pending.presented.get_or_insert(now);
            } else {
                pending.presented = None;
            }
        }
    }

    /// Take the request the user approved in the prompt.
    pub(super) fn approve(&mut self, id: &str, now: Instant) -> Result<Pending, &'static str> {
        let first = self
            .pending
            .first()
            .filter(|pending| pending.id.to_string() == id)
            .ok_or("this request is no longer waiting")?;
        match first.presented {
            Some(presented) if now.duration_since(presented) >= APPROVAL_DELAY => {
                Ok(self.pending.remove(0))
            }
            _ => Err("the request has not been on screen long enough"),
        }
    }

    pub(super) fn take_client(&mut self, client: &str) -> Option<Pending> {
        let index = self
            .pending
            .iter()
            .position(|pending| pending.client == client)?;
        Some(self.pending.remove(index))
    }

    pub(super) fn deny(&mut self, id: &str, now: Instant) -> Option<Pending> {
        let index = self
            .pending
            .iter()
            .position(|pending| pending.id.to_string() == id)?;
        let denied = self.pending.remove(index);
        self.remember_denial(&denied.client, now);
        Some(denied)
    }

    /// Do not ask about `client` again for a while.
    pub(super) fn remember_denial(&mut self, client: &str, now: Instant) {
        self.denials.retain(|(_, until)| *until > now);
        if self.denials.len() >= MAX_DENIALS {
            self.denials.remove(0);
        }
        self.denials
            .push((client.to_string(), now + DENIAL_COOLDOWN));
    }

    pub(super) fn forget_denial(&mut self, client: &str) {
        self.denials.retain(|(denied, _)| denied != client);
    }

    pub(super) fn withdraw(&mut self, connection: u64) -> bool {
        let before = self.pending.len();
        self.pending
            .retain(|pending| pending.connection != connection);
        self.pending.len() != before
    }

    pub(super) fn expire(&mut self, now: Instant) -> bool {
        let before = self.pending.len();
        self.pending
            .retain(|pending| now.duration_since(pending.created) < PENDING_LIFETIME);
        self.pending.len() != before
    }

    pub(super) fn next_expiry(&self) -> Option<Instant> {
        self.pending
            .iter()
            .map(|pending| pending.created + PENDING_LIFETIME)
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(connection: u64, client: &str) -> NewRequest<'_> {
        NewRequest {
            connection,
            client,
            scopes: Scopes::ALL,
            process: None,
            name_taken: false,
            widens: false,
        }
    }

    #[test]
    fn grants_read_back_and_malformed_ones_grant_nothing() {
        let grant = Grant {
            scopes: Scopes::READ,
            token_digest: token_digest("secret"),
            granted_at: 5,
        };
        let shell = json!({ "automation": { "clients": {
            "good": grant.to_json(),
            "no-digest": { "scopes": ["automation.act"] },
            "unknown-scope": { "scopes": ["automation.root"], "token_sha256": grant.token_digest },
            "no-scope": { "scopes": [], "token_sha256": grant.token_digest },
            "../bad": grant.to_json(),
        } } });
        let grants = grants_from_shell_settings(&shell);
        assert_eq!(grants.keys().collect::<Vec<_>>(), ["good"]);
        assert_eq!(grants["good"], grant);
    }

    #[test]
    fn tokens_are_random_and_only_the_digest_is_stored() {
        let (first, second) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert_ne!(token_digest(&first), first);
    }

    #[test]
    fn names_cannot_escape_a_file_or_settings_key() {
        assert!(valid_client_name("claude-code_1.2"));
        for name in [
            "",
            ".hidden",
            "-flag",
            "a/b",
            "a b",
            "a\u{202e}b",
            &"x".repeat(65),
        ] {
            assert!(!valid_client_name(name), "{name:?}");
        }
    }

    #[test]
    fn only_the_first_request_shown_long_enough_is_approved() {
        let now = Instant::now();
        let mut queue = ConsentQueue::default();
        assert!(matches!(queue.ask(request(1, "a"), now), Ok(Ask::Pending)));
        assert!(matches!(queue.ask(request(2, "b"), now), Ok(Ask::Pending)));
        assert!(queue.approve("1", now + APPROVAL_DELAY).is_err());
        queue.present(true, now);
        assert!(queue.approve("1", now).is_err());
        assert!(queue.approve("2", now + APPROVAL_DELAY).is_err());
        assert_eq!(
            queue.approve("1", now + APPROVAL_DELAY).unwrap().client,
            "a"
        );
        // The next request starts its own delay.
        queue.present(true, now + APPROVAL_DELAY);
        assert!(queue.approve("2", now + APPROVAL_DELAY).is_err());
    }

    #[test]
    fn a_denied_client_is_not_asked_about_again_until_the_cooldown_ends() {
        let now = Instant::now();
        let mut queue = ConsentQueue::default();
        queue.ask(request(1, "a"), now).unwrap();
        assert!(queue.deny("1", now).is_some());
        assert!(matches!(queue.ask(request(9, "a"), now), Ok(Ask::Denied)));
        assert!(matches!(
            queue.ask(request(9, "a"), now + DENIAL_COOLDOWN),
            Ok(Ask::Pending)
        ));
    }

    #[test]
    fn the_queue_is_bounded_and_empties_with_its_clients_and_time() {
        let now = Instant::now();
        let mut queue = ConsentQueue::default();
        for connection in 0..MAX_PENDING as u64 {
            queue
                .ask(request(connection, &format!("c{connection}")), now)
                .unwrap();
        }
        assert!(queue.ask(request(9, "extra"), now).is_err());
        assert!(matches!(
            queue.ask(request(9, "c0"), now),
            Ok(Ask::PendingElsewhere)
        ));
        assert!(queue.withdraw(0));
        assert_eq!(queue.all().len(), MAX_PENDING - 1);
        assert!(queue.expire(now + PENDING_LIFETIME));
        assert!(queue.all().is_empty());
    }
}

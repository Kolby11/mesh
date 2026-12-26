//! The automation authority: JSON-RPC access for external programs to the
//! semantic tree, element actions, surfaces and settings
//! (docs/spec/11-automation-ipc.md).
//!
//! Connection tasks only frame messages. Every decision is taken here on the
//! shell thread, once per loop turn, after the session lock was synchronised.
//! A request is authorized when it runs, so a revoked grant, a lock or a
//! consent prompt that appeared meanwhile applies to it.

mod act;
mod consent;
mod events;
mod grants;
mod protocol;
mod read;
mod server;
mod settings;
mod tree;

pub(in crate::shell) use consent::GrantOutcome;
pub(in crate::shell) use grants::{SETTINGS_SECTION, Scopes, valid_client_name};
#[cfg(test)]
pub(in crate::shell) use server::Outbox;
pub(in crate::shell) use server::{Inbound, spawn_automation_server};

use super::Shell;
use super::session_lock::LockPhase;
use super::types::{ComponentRuntime, SourcedRequest};
use consent::GrantWrite;
use grants::{ConsentQueue, Grant};
use mesh_core_elements::WidgetNode;
use mesh_core_frontend_shell_adapter::{
    AUTH_AGENT_RESPOND_CAPABILITY, AUTOMATION_CONSENT_CAPABILITY, AUTOMATION_INTERFACE,
    ChildSurfaceKind, SESSION_LOCK_AUTHENTICATE_CAPABILITY,
};
use mesh_core_wayland::SurfaceRole;
use protocol::{METHOD_NOT_FOUND, RpcError, RpcResult};
use serde_json::{Value, json};
use settings::PendingSetting;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::oneshot;

const MAX_MASKED_KEYS: usize = 1024;

type Respond = oneshot::Sender<RpcResult>;

/// Where the shell serves automation clients.
pub fn default_automation_socket_path() -> PathBuf {
    if let Some(path) = super::non_empty_env_path(std::env::var_os("MESH_AUTOMATION_SOCKET")) {
        return path;
    }
    match super::non_empty_env_path(std::env::var_os("XDG_RUNTIME_DIR")) {
        Some(runtime_dir) => runtime_dir.join("mesh"),
        None => PathBuf::from("/tmp").join(format!("mesh-{}", super::ipc::current_uid())),
    }
    .join("automation.sock")
}

#[derive(Default)]
pub(in crate::shell) struct AutomationAuthority {
    inbox: VecDeque<Inbound>,
    connections: BTreeMap<u64, Connection>,
    grants: BTreeMap<String, Grant>,
    /// What a client may still do after a revocation that is not yet stored.
    restricted: BTreeMap<String, Scopes>,
    queue: ConsentQueue,
    writes: VecDeque<GrantWrite>,
    write_in_flight: Option<(u64, GrantWrite)>,
    settings_writes: HashMap<u64, PendingSetting>,
    /// Answers held until this turn's effects ran and rendered.
    after_render: Vec<(Respond, RpcResult)>,
    settings_seen: Option<Arc<mesh_core_config::SettingsStore>>,
    /// Fields seen masked. A client's own click on a "show password" control
    /// must not turn a password into readable text.
    masked: HashSet<(String, String)>,
    published: Option<Value>,
    revision: u64,
    /// A client acted since the user last pressed anything.
    client_drives: bool,
    /// Whether clients can connect at all.
    pub(in crate::shell) socket_active: bool,
    events: events::EventState,
}

struct Connection {
    process: Option<String>,
    outbox: server::Outbox,
    /// Set by `automation.hello`.
    client: Option<String>,
    requested: Scopes,
    /// Digest of the token the client proved to hold.
    token_digest: Option<String>,
    /// A token granted to this connection and not yet collected by its hello.
    ready_token: Option<String>,
    channels: BTreeSet<String>,
}

/// How a request that was accepted is answered.
enum Reply {
    Now(Value),
    /// Once this turn's effects ran and were rendered, so a snapshot that
    /// follows the answer shows their result.
    AfterRender(Value),
    /// When the settings write with this call id settles.
    Setting(u64, PendingSetting),
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    Read,
    Act,
}

fn access_for(method: &str) -> Option<Access> {
    Some(match method {
        "tree.snapshot" | "tree.find" | "surfaces.list" | "settings.get" | "modules.graph"
        | "action.list" | "subscribe" | "unsubscribe" => Access::Read,
        "element.click"
        | "element.focus"
        | "element.blur"
        | "element.set_value"
        | "element.scroll_into_view"
        | "element.scroll_to"
        | "surface.show"
        | "surface.hide"
        | "surface.toggle"
        | "settings.set"
        | "settings.unset"
        | "action.run" => Access::Act,
        _ => return None,
    })
}

impl AutomationAuthority {
    fn grant_for(&self, connection: &Connection) -> Scopes {
        let (Some(client), Some(digest)) = (&connection.client, &connection.token_digest) else {
            return Scopes::NONE;
        };
        let granted = self
            .grants
            .get(client)
            .filter(|grant| grant.token_digest == *digest)
            .map_or(Scopes::NONE, |grant| grant.scopes);
        match self.restricted.get(client) {
            Some(limit) => granted.intersect(*limit),
            None => granted,
        }
    }

    /// What `connection` may do now: never more than its hello asked for.
    fn scopes_of(&self, connection: &Connection) -> Scopes {
        self.grant_for(connection).intersect(connection.requested)
    }

    fn is_idle(&self) -> bool {
        self.connections.is_empty()
            && self.inbox.is_empty()
            && self.writes.is_empty()
            && self.write_in_flight.is_none()
            && self.after_render.is_empty()
    }
}

impl Shell {
    pub(in crate::shell) fn receive_automation(&mut self, inbound: Inbound) {
        self.automation.inbox.push_back(inbound);
    }

    /// Run what automation clients asked for since the last turn and return
    /// the requests their actions produced.
    pub(in crate::shell) fn process_automation(&mut self) -> VecDeque<SourcedRequest> {
        let mut requests = VecDeque::new();
        self.refresh_automation_grants();
        let now = Instant::now();
        if self.automation.queue.expire(now) {
            tracing::info!("an automation request expired unanswered");
        }
        if !self.automation.queue.all().is_empty() {
            let prompt_shown = !self.automation_is_locked() && self.consent_prompt_is_shown();
            self.automation.queue.present(prompt_shown, now);
        }

        for inbound in std::mem::take(&mut self.automation.inbox) {
            match inbound {
                Inbound::Connected {
                    connection,
                    process,
                    outbox,
                } => {
                    self.automation.connections.insert(
                        connection,
                        Connection {
                            process,
                            outbox,
                            client: None,
                            requested: Scopes::NONE,
                            token_digest: None,
                            ready_token: None,
                            channels: BTreeSet::new(),
                        },
                    );
                }
                Inbound::Disconnected { connection } => {
                    self.automation.connections.remove(&connection);
                    self.automation.queue.withdraw(connection);
                }
                Inbound::Request {
                    connection,
                    method,
                    params,
                    respond,
                } => {
                    match self.run_automation_method(connection, &method, &params, &mut requests) {
                        Ok(Reply::Now(result)) => {
                            let _ = respond.send(Ok(result));
                        }
                        Ok(Reply::AfterRender(result)) => {
                            self.automation.after_render.push((respond, Ok(result)));
                        }
                        Ok(Reply::Setting(call_id, mut pending)) => {
                            pending.respond = Some(respond);
                            self.automation.settings_writes.insert(call_id, pending);
                        }
                        Err(error) => {
                            let _ = respond.send(Err(error));
                        }
                    }
                }
            }
        }
        requests.extend(self.pump_grant_writes());
        requests.extend(self.publish_automation_state());
        requests
    }

    /// Answer the actions this turn's frame carried out and tell subscribers
    /// what changed in it.
    pub(in crate::shell) fn finish_automation_turn(&mut self) {
        for (respond, result) in std::mem::take(&mut self.automation.after_render) {
            let _ = respond.send(result);
        }
        self.emit_automation_events(Instant::now());
    }

    pub(in crate::shell) fn automation_deadline(&self) -> Option<Instant> {
        self.automation
            .queue
            .next_expiry()
            .into_iter()
            .chain(self.automation.events.deadline())
            .min()
    }

    /// Whether the session is locked or on its way there. The lock covers the
    /// screen only once confirmed, but the user already walked away.
    fn automation_is_locked(&self) -> bool {
        self.session_lock.phase() != LockPhase::Unlocked
    }

    fn run_automation_method(
        &mut self,
        connection: u64,
        method: &str,
        params: &Value,
        requests: &mut VecDeque<SourcedRequest>,
    ) -> Result<Reply, RpcError> {
        if method == "automation.hello" {
            return self.automation_hello(connection, params).map(Reply::Now);
        }
        let state = self
            .automation
            .connections
            .get(&connection)
            .ok_or_else(RpcError::shutting_down)?;
        let Some(client) = state.client.clone() else {
            return Err(RpcError::refused(
                "hello_required",
                "the first request must be automation.hello",
            ));
        };
        let scopes = self.automation.scopes_of(state);
        if scopes.is_empty() {
            return Err(RpcError::refused(
                "unauthorized",
                format!("\"{client}\" has no grant; only automation.hello is available"),
            ));
        }
        let access = access_for(method).ok_or_else(|| {
            RpcError::new(
                METHOD_NOT_FOUND,
                "method_not_found",
                format!("unknown method \"{method}\""),
            )
        })?;
        let (allowed, scope) = match access {
            Access::Read => (scopes.read, "automation.read"),
            Access::Act => (scopes.act, "automation.act"),
        };
        if !allowed {
            return Err(RpcError::refused(
                "unauthorized",
                format!("\"{client}\" was not granted {scope}"),
            ));
        }
        if self.automation_is_locked() {
            return Err(RpcError::refused(
                "session_locked",
                "the session is locked; nothing can be read or done until it is unlocked",
            ));
        }
        match access {
            Access::Read => self
                .run_automation_read(connection, method, params)
                .map(Reply::Now),
            Access::Act => {
                let result = self.run_automation_act(&client, method, params, requests);
                self.record_automation_act(&client, method, params, result.as_ref().err());
                result
            }
        }
    }

    /// Whether automation is kept away from the component at `index`: it is
    /// where the user proves or grants something, so nothing but the user may
    /// read or operate it.
    ///
    /// This is the one list of such surfaces. A new security-critical surface
    /// role or capability belongs here.
    pub(in crate::shell) fn is_protected_surface(&self, index: usize) -> bool {
        let runtime = &self.components[index];
        runtime.component.surface_role() == SurfaceRole::Lock
            || runtime.component.is_auth_prompt()
            || [
                AUTH_AGENT_RESPOND_CAPABILITY,
                AUTOMATION_CONSENT_CAPABILITY,
                SESSION_LOCK_AUTHENTICATE_CAPABILITY,
            ]
            .iter()
            .any(|capability| self.module_holds_capability(runtime.component.id(), capability))
    }

    /// Whether the component at `index` is a dialog that only pointer, key and
    /// touch input may answer: any process of the session can send
    /// accessibility actions.
    pub(in crate::shell) fn answers_only_to_input(&self, index: usize) -> bool {
        let component = &self.components[index].component;
        component.is_auth_prompt()
            || self.module_holds_capability(component.id(), AUTOMATION_CONSENT_CAPABILITY)
    }

    /// The user pressed a key, a button or the touch screen.
    pub(in crate::shell) fn note_user_gesture(&mut self) {
        self.automation.client_drives = false;
    }

    /// Whether a module's call that changes who may use the shell, or that is
    /// reserved for the user, must be refused because it follows from a client's
    /// act rather than from the user. A handler may run the call later than the
    /// act that caused it, so this holds until the next user input.
    pub(in crate::shell) fn automation_drives(&self, interface: &str, command: &str) -> bool {
        self.automation.client_drives
            && (interface == AUTOMATION_INTERFACE
                || matches!(
                    (interface, command),
                    ("mesh.capture", "start")
                        | ("mesh.settings", "set_auth_agent_enabled")
                        // Installing can approve the module's capabilities.
                        | ("mesh.packages", "install" | "restart_shell")
                ))
    }

    fn module_holds_capability(&self, module_id: &str, capability: &str) -> bool {
        self.effective_capabilities
            .get(module_id)
            .is_some_and(|granted| granted.granted_ids().any(|id| id == capability))
    }

    fn automation_sees(&self, index: usize) -> bool {
        self.accessibility_publishes(index) && !self.is_protected_surface(index)
    }

    /// Remember every masked field on screen, so it stays masked if its owner
    /// later shows it in clear text.
    fn remember_masked_fields(&mut self) {
        let mut found = Vec::new();
        for index in 0..self.components.len() {
            if !self.automation_sees(index) {
                continue;
            }
            let runtime = &self.components[index];
            if let Some(root) = runtime.component.last_widget_tree() {
                collect_masked_keys(root, &mut |key| {
                    found.push((runtime.surface_id.clone(), key.to_string()));
                });
            }
        }
        let live: HashSet<&str> = self
            .components
            .iter()
            .map(|runtime| runtime.surface_id.as_str())
            .collect();
        let masked = &mut self.automation.masked;
        if masked.len() + found.len() > MAX_MASKED_KEYS {
            masked.retain(|(surface, _)| live.contains(surface.as_str()));
        }
        masked.extend(found);
    }

    fn surface_tree(&self, index: usize) -> Option<tree::SurfaceTree> {
        let runtime = &self.components[index];
        let root = runtime.component.last_widget_tree()?;
        let surface = runtime.surface_id.as_str();
        Some(tree::SurfaceTree::build(
            surface,
            runtime.component.id(),
            root,
            &promoted_nodes(runtime, root),
            |key| {
                self.automation
                    .masked
                    .contains(&(surface.to_string(), key.to_string()))
            },
        ))
    }
}

/// The open popovers and promoted windows of `runtime` in its live tree.
fn promoted_nodes<'a>(runtime: &ComponentRuntime, root: &'a WidgetNode) -> Vec<&'a WidgetNode> {
    runtime
        .children
        .iter()
        .filter(|child| {
            matches!(
                child.kind,
                ChildSurfaceKind::Popover | ChildSurfaceKind::Window
            )
        })
        .filter_map(|child| find_by_key(root, &child.node_key))
        .collect()
}

fn find_by_key<'a>(node: &'a WidgetNode, key: &str) -> Option<&'a WidgetNode> {
    if node.mesh_key() == Some(key) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_by_key(child, key))
}

fn collect_masked_keys(node: &WidgetNode, found: &mut impl FnMut(&str)) {
    if tree::is_masked(node)
        && let Some(key) = node.mesh_key()
    {
        found(key);
    }
    for child in node.children.iter() {
        collect_masked_keys(child, found);
    }
}

fn applied() -> Value {
    json!({ "ok": true })
}

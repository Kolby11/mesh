//! Handshake, consent and grants
//! (docs/spec/11-automation-ipc.md §2).

use super::grants::{
    Ask, CLIENTS_FIELD, Grant, NewRequest, Pending, SETTINGS_SECTION, Scopes,
    grants_from_shell_settings, new_token, token_digest, unix_now, valid_client_name,
};
use super::protocol::{self, PROTOCOL_VERSION, RpcError};
use crate::shell::types::{ServiceEvent, SourcedRequest};
use crate::shell::{Shell, ShellRunError};
use mesh_core_config::SHELL_NAMESPACE;
use mesh_core_frontend_shell_adapter::{AUTOMATION_CONSENT_CAPABILITY, AUTOMATION_INTERFACE};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::oneshot;

const GRANT_NOTIFICATION: &str = "automation.grant";

/// Answer to `shell:automation:grant` on the private control socket.
#[derive(Clone, PartialEq)]
pub(in crate::shell) enum GrantOutcome {
    /// A connected client was waiting and received its token itself.
    Approved {
        scopes: Value,
    },
    /// Nobody was waiting; the caller stores the token for the client.
    Created {
        scopes: Value,
        token: String,
    },
    Revoked,
    Refused {
        reason: String,
    },
}

/// Never prints the token.
impl std::fmt::Debug for GrantOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Approved { .. } => "Approved",
            Self::Created { .. } => "Created",
            Self::Revoked => "Revoked",
            Self::Refused { .. } => "Refused",
        })
    }
}

/// One change of `shell.automation.clients` on its way to disk.
pub(super) struct GrantWrite {
    client: String,
    /// `None` removes the client.
    grant: Option<Grant>,
    /// The connection that receives the token once the grant is stored.
    deliver: Option<(u64, String)>,
    reply: Option<(oneshot::Sender<GrantOutcome>, GrantOutcome)>,
}

impl Shell {
    pub(super) fn automation_hello(
        &mut self,
        connection: u64,
        params: &Value,
    ) -> Result<Value, RpcError> {
        protocol::only(params, &["client", "protocol", "scopes", "token", "ask"])?;
        let client = protocol::text(params, "client")?;
        if !valid_client_name(client) {
            return Err(RpcError::params(
                "\"client\" must be 1 to 64 letters, digits, '.', '_' or '-', starting with a letter or digit",
            ));
        }
        let version = protocol::text(params, "protocol")?;
        if !protocol::supports_protocol(version) {
            return Err(RpcError::refused(
                "unsupported_protocol",
                format!(
                    "protocol {version} is not supported; this shell speaks {PROTOCOL_VERSION}"
                ),
            ));
        }
        let requested = params
            .get("scopes")
            .and_then(Scopes::from_json)
            .filter(|scopes| !scopes.is_empty())
            .ok_or_else(|| {
                RpcError::params(
                    "\"scopes\" must list \"automation.read\", \"automation.act\" or both",
                )
            })?;
        let digest = protocol::optional_text(params, "token")?.map(token_digest);
        let ask = !matches!(params.get("ask"), Some(Value::Bool(false)));

        let state = self
            .automation
            .connections
            .get_mut(&connection)
            .ok_or_else(RpcError::shutting_down)?;
        if state.client.as_deref().is_some_and(|known| known != client) {
            return Err(RpcError::params(
                "a connection keeps the client name of its first hello",
            ));
        }
        state.client = Some(client.to_string());
        state.requested = requested;
        if state.ready_token.is_none() && digest.is_some() {
            state.token_digest = digest;
        }

        let state = &self.automation.connections[&connection];
        let process = state.process.clone();
        let granted = self.automation.scopes_of(state);
        let (status, waiting) = if granted == requested {
            ("granted", false)
        } else if self.automation_is_locked() {
            ("locked", false)
        } else if !ask {
            ("not_granted", false)
        } else {
            let known = self.automation.grants.contains_key(client);
            let repeated =
                (self.automation.queue.all().iter()).any(|pending| pending.client == client);
            let asked = self.automation.queue.ask(
                NewRequest {
                    connection,
                    client,
                    scopes: requested.union(granted),
                    process,
                    name_taken: known && granted.is_empty(),
                    widens: !granted.is_empty(),
                },
                Instant::now(),
            );
            let asked = asked?;
            if !repeated && asked == Ask::Pending {
                tracing::info!(client, "an automation client asks for access");
            }
            match asked {
                Ask::Pending => ("pending", true),
                Ask::PendingElsewhere => ("pending", false),
                Ask::Denied => ("denied", false),
            }
        };
        let status = if status != "granted" && !granted.is_empty() {
            "partial"
        } else {
            status
        };
        let mut answer = json!({
            "protocol": PROTOCOL_VERSION,
            "client": client,
            "status": status,
            "granted": granted.to_json(),
            "requested": requested.to_json(),
            "consent": {
                "waiting": waiting,
                "prompt": self.has_consent_prompt(),
                "command": format!("mesh-shell automation grant {client}"),
            },
        });
        // Taken only by a hello that is answered: the token is handed out
        // once, and one lost to a refused hello leaves the grant unusable.
        let token = (self.automation.connections.get_mut(&connection))
            .and_then(|state| state.ready_token.take());
        if let Some(token) = token {
            answer["token"] = token.into();
        }
        Ok(answer)
    }

    /// Read the grants again when the settings changed. Only the shared
    /// document counts: a profile or composition is module-supplied data and
    /// must not be able to grant access.
    pub(super) fn refresh_automation_grants(&mut self) {
        if self
            .automation
            .settings_seen
            .as_ref()
            .is_some_and(|seen| Arc::ptr_eq(seen, &self.settings_store))
        {
            return;
        }
        self.automation.settings_seen = Some(self.settings_store.clone());
        let shell = if self.active_profile_id.is_some() {
            match mesh_core_config::SettingsStore::load_from(&self.settings_watch.path) {
                Ok(shared) => shared.namespace(SHELL_NAMESPACE),
                Err(error) => {
                    tracing::warn!("automation grants are unavailable: {error}");
                    Value::Null
                }
            }
        } else {
            self.settings_store.namespace(SHELL_NAMESPACE)
        };
        self.automation.grants = grants_from_shell_settings(&shell);
        self.automation.events.settings_changed();
    }

    /// The mounted root components that may answer consent requests.
    fn consent_prompts(&self) -> impl Iterator<Item = usize> {
        self.components
            .iter()
            .enumerate()
            .filter(|(_, runtime)| {
                runtime.mounted
                    && !runtime.quarantined
                    && self.module_holds_capability(
                        runtime.component.id(),
                        AUTOMATION_CONSENT_CAPABILITY,
                    )
            })
            .map(|(index, _)| index)
    }

    fn has_consent_prompt(&self) -> bool {
        self.consent_prompts().next().is_some()
    }

    pub(super) fn consent_prompt_is_shown(&self) -> bool {
        self.consent_prompts()
            .any(|index| self.consent_prompt_is_on_screen(index))
    }

    fn consent_prompt_is_on_screen(&self, index: usize) -> bool {
        self.surface_is_effectively_visible(&self.components[index].surface_id)
            && self.components[index].painted
    }

    /// Answer a `mesh.automation` method. The contract already checked the
    /// caller's capability; approving also needs its prompt on screen.
    pub(in crate::shell) fn apply_automation_command(
        &mut self,
        command: &str,
        payload: &Value,
        source_module_id: &str,
    ) -> Value {
        let text = |name: &str| {
            payload
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let result = match command {
            "approve" => {
                self.approve_automation_request(text("id"), text("scope"), source_module_id)
            }
            "deny" => {
                let denied = self.automation.queue.deny(text("id"), Instant::now());
                if let Some(denied) = &denied {
                    self.tell_connection(
                        denied.connection,
                        json!({ "status": "denied", "granted": [] }),
                    );
                    tracing::info!(client = denied.client, "automation access denied");
                }
                denied
                    .map(drop)
                    .ok_or("this request is no longer waiting".into())
            }
            "revoke" => self.revoke_automation_client(text("client"), None),
            "make_read_only" => self.restrict_automation_client(text("client")),
            _ => Err("unsupported_service_command".into()),
        };
        match result {
            Ok(()) => json!({ "ok": true, "status": "applied" }),
            Err(error) => json!({ "ok": false, "error": error, "status": "refused" }),
        }
    }

    fn approve_automation_request(
        &mut self,
        id: &str,
        scope: &str,
        source_module_id: &str,
    ) -> Result<(), String> {
        if self.automation_is_locked() {
            return Err("the session is locked".into());
        }
        let limit = match scope {
            "read" => Scopes::READ,
            "all" => Scopes::ALL,
            _ => return Err("scope must be \"read\" or \"all\"".into()),
        };
        let asked_by_shown_prompt = self.consent_prompts().any(|index| {
            self.components[index].component.id() == source_module_id
                && self.consent_prompt_is_on_screen(index)
        });
        if !asked_by_shown_prompt {
            return Err("only a visible consent prompt can approve a request".into());
        }
        let pending = self
            .automation
            .queue
            .approve(id, Instant::now())
            .map_err(str::to_string)?;
        let scopes = pending.scopes.intersect(limit);
        if scopes.is_empty() {
            return Err("nothing was approved".into());
        }
        if scopes != pending.scopes {
            self.automation
                .queue
                .remember_denial(&pending.client, Instant::now());
        }
        self.grant_pending(pending, scopes, None)
            .map_err(|error| error.to_string())
    }

    fn grant_pending(
        &mut self,
        pending: Pending,
        scopes: Scopes,
        reply: Option<oneshot::Sender<GrantOutcome>>,
    ) -> std::io::Result<()> {
        // A client that proved its grant keeps its token: other sessions of it
        // hold the same one.
        let proven = self
            .automation
            .connections
            .get(&pending.connection)
            .and_then(|connection| connection.token_digest.as_ref());
        let kept = pending
            .widens
            .then(|| self.automation.grants.get(&pending.client))
            .flatten()
            .filter(|grant| proven == Some(&grant.token_digest))
            .map(|grant| grant.token_digest.clone());
        let (digest, deliver) = match kept {
            Some(digest) => (digest, None),
            None => {
                let token = new_token()?;
                (token_digest(&token), Some((pending.connection, token)))
            }
        };
        self.automation.writes.push_back(GrantWrite {
            client: pending.client,
            grant: Some(Grant {
                scopes,
                token_digest: digest,
                granted_at: unix_now(),
            }),
            deliver,
            reply: reply.map(|reply| {
                let scopes = scopes.to_json();
                (reply, GrantOutcome::Approved { scopes })
            }),
        });
        Ok(())
    }

    /// `mesh-shell automation grant <client>`: approve the waiting client of
    /// that name, or create its grant ahead of its first connection.
    pub(in crate::shell) fn grant_automation_client(
        &mut self,
        client: &str,
        scopes: Scopes,
        reply: oneshot::Sender<GrantOutcome>,
    ) {
        let refuse = |reply: oneshot::Sender<GrantOutcome>, reason: String| {
            let _ = reply.send(GrantOutcome::Refused { reason });
        };
        if self.automation_is_locked() {
            return refuse(reply, "the session is locked".into());
        }
        if !valid_client_name(client) {
            return refuse(reply, format!("'{client}' is not a valid client name"));
        }
        self.automation.queue.forget_denial(client);
        if let Some(pending) = self.automation.queue.take_client(client) {
            let granted = pending.scopes.intersect(scopes);
            if granted.is_empty() {
                return refuse(reply, format!("'{client}' did not ask for these scopes"));
            }
            if let Err(error) = self.grant_pending(pending, granted, Some(reply)) {
                tracing::warn!("cannot create an automation token: {error}");
            }
            return;
        }
        let token = match new_token() {
            Ok(token) => token,
            Err(error) => return refuse(reply, format!("cannot create a token: {error}")),
        };
        self.automation.writes.push_back(GrantWrite {
            client: client.to_string(),
            grant: Some(Grant {
                scopes,
                token_digest: token_digest(&token),
                granted_at: unix_now(),
            }),
            deliver: None,
            reply: Some((
                reply,
                GrantOutcome::Created {
                    scopes: scopes.to_json(),
                    token,
                },
            )),
        });
    }

    /// Withdraw a client's access. It takes effect at once; storing it follows.
    pub(in crate::shell) fn revoke_automation_client(
        &mut self,
        client: &str,
        reply: Option<oneshot::Sender<GrantOutcome>>,
    ) -> Result<(), String> {
        let unknown = !self.automation.grants.contains_key(client)
            && !self
                .automation
                .writes
                .iter()
                .any(|write| write.client == client)
            && self
                .automation
                .write_in_flight
                .as_ref()
                .is_none_or(|(_, write)| write.client != client);
        if unknown {
            let reason = format!("'{client}' has no grant");
            if let Some(reply) = reply {
                let _ = reply.send(GrantOutcome::Refused {
                    reason: reason.clone(),
                });
            }
            return Err(reason);
        }
        self.restrict_at_once(client, Scopes::NONE);
        self.automation.writes.push_back(GrantWrite {
            client: client.to_string(),
            grant: None,
            deliver: None,
            reply: reply.map(|reply| (reply, GrantOutcome::Revoked)),
        });
        Ok(())
    }

    fn restrict_automation_client(&mut self, client: &str) -> Result<(), String> {
        let grant = self
            .automation
            .grants
            .get(client)
            .filter(|grant| grant.scopes.read)
            .cloned()
            .ok_or_else(|| format!("'{client}' has no grant to read"))?;
        if self.automation.restricted.get(client) == Some(&Scopes::NONE) {
            return Err(format!("'{client}' has no grant"));
        }
        self.restrict_at_once(client, Scopes::READ);
        self.automation.writes.push_back(GrantWrite {
            client: client.to_string(),
            grant: Some(Grant {
                scopes: Scopes::READ,
                ..grant
            }),
            deliver: None,
            reply: None,
        });
        Ok(())
    }

    fn restrict_at_once(&mut self, client: &str, scopes: Scopes) {
        self.automation
            .restricted
            .insert(client.to_string(), scopes);
        let connections: Vec<(u64, Value)> = self
            .automation
            .connections
            .iter()
            .filter(|(_, connection)| connection.client.as_deref() == Some(client))
            .map(|(id, connection)| (*id, self.automation.scopes_of(connection).to_json()))
            .collect();
        for (connection, granted) in connections {
            self.tell_connection(
                connection,
                json!({ "status": "revoked", "granted": granted }),
            );
        }
        tracing::info!(client, ?scopes, "automation access reduced");
    }

    fn tell_connection(&self, connection: u64, params: Value) {
        if let Some(connection) = self.automation.connections.get(&connection) {
            connection.outbox.notify(GRANT_NOTIFICATION, params);
        }
    }

    /// Store the next grant change once no other settings write is running.
    pub(super) fn pump_grant_writes(&mut self) -> VecDeque<SourcedRequest> {
        if self.automation.write_in_flight.is_some() || self.durable_write_pending() {
            return VecDeque::new();
        }
        let Some(write) = self.automation.writes.pop_front() else {
            return VecDeque::new();
        };
        match self.store_grant(&write) {
            Ok(requests) => {
                if self.durable_write_pending() {
                    let call_id = mesh_core_backend::CallId::next().raw();
                    self.await_durable_write(call_id);
                    self.automation.write_in_flight = Some((call_id, write));
                } else {
                    self.settle_grant_write(write, Ok(()));
                }
                requests
            }
            Err(error) => {
                self.settle_grant_write(write, Err(error.to_string()));
                VecDeque::new()
            }
        }
    }

    fn store_grant(
        &mut self,
        write: &GrantWrite,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let candidate = self.prepare_control_plane_settings(|shared, _| {
            let mut section = shared
                .namespace(SHELL_NAMESPACE)
                .get(SETTINGS_SECTION)
                .filter(|section| section.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !section[CLIENTS_FIELD].is_object() {
                section[CLIENTS_FIELD] = json!({});
            }
            if let Some(clients) = section[CLIENTS_FIELD].as_object_mut() {
                match &write.grant {
                    Some(grant) => {
                        clients.insert(write.client.clone(), grant.to_json());
                    }
                    None => {
                        clients.remove(&write.client);
                    }
                }
            }
            shared.set_namespace_field(SHELL_NAMESPACE, SETTINGS_SECTION, section);
            Ok(())
        })?;
        self.commit_control_plane_settings(candidate, None, None, false, false)
    }

    /// Whether `call_id` was a write of this authority, which it settles.
    pub(in crate::shell) fn settle_automation_call(
        &mut self,
        call_id: u64,
        outcome: Result<(), String>,
    ) -> bool {
        if self
            .automation
            .write_in_flight
            .as_ref()
            .is_some_and(|(pending, _)| *pending == call_id)
            && let Some((_, write)) = self.automation.write_in_flight.take()
        {
            self.settle_grant_write(write, outcome);
            return true;
        }
        self.settle_automation_setting(call_id, outcome)
    }

    fn settle_grant_write(&mut self, write: GrantWrite, outcome: Result<(), String>) {
        self.automation.settings_seen = None;
        self.refresh_automation_grants();
        // The settings read back are the proof; a grant that did not reach
        // them is never handed out.
        let stored = self.automation.grants.get(&write.client) == write.grant.as_ref();
        let outcome = outcome.and_then(|()| {
            stored
                .then_some(())
                .ok_or_else(|| "the grant could not be read back".to_string())
        });
        if let Err(error) = outcome {
            let message = format!(
                "automation access of '{}' was not saved: {error}",
                write.client
            );
            tracing::warn!("{message}");
            self.diagnostics.record_lifecycle_error(
                "@mesh/shell",
                "automation_grant_not_saved",
                message,
            );
            if let Some((connection, _)) = write.deliver {
                self.tell_connection(connection, json!({ "status": "denied", "granted": [] }));
            }
            if let Some((reply, _)) = write.reply {
                let _ = reply.send(GrantOutcome::Refused { reason: error });
            }
            return;
        }
        self.diagnostics
            .resolve_lifecycle_error("@mesh/shell", "automation_grant_not_saved");
        let more_to_store = self
            .automation
            .writes
            .iter()
            .any(|later| later.client == write.client);
        if !more_to_store {
            self.automation.restricted.remove(&write.client);
        }
        if let Some((connection, token)) = write.deliver
            && let Some(connection) = self.automation.connections.get_mut(&connection)
        {
            connection.token_digest = Some(token_digest(&token));
            connection.ready_token = Some(token);
        }
        if write.grant.is_some() {
            tracing::info!(client = write.client, "automation access granted");
            for connection in self.automation.connections.values() {
                let granted = self.automation.scopes_of(connection);
                if connection.client.as_deref() == Some(write.client.as_str())
                    && !granted.is_empty()
                {
                    connection.outbox.notify(
                        GRANT_NOTIFICATION,
                        json!({ "status": "granted", "granted": granted.to_json() }),
                    );
                }
            }
        }
        if let Some((reply, outcome)) = write.reply {
            let _ = reply.send(outcome);
        }
    }

    /// Clients with a grant or a waiting request, without token digests.
    pub(in crate::shell) fn automation_clients(&self) -> (Value, Value) {
        let clients: Vec<Value> = self
            .automation
            .grants
            .iter()
            .filter_map(|(name, grant)| {
                let scopes = match self.automation.restricted.get(name) {
                    Some(limit) => grant.scopes.intersect(*limit),
                    None => grant.scopes,
                };
                (!scopes.is_empty()).then(|| {
                    let connected = self.automation.connections.values().any(|connection| {
                        connection.client.as_ref() == Some(name)
                            && !self.automation.scopes_of(connection).is_empty()
                    });
                    json!({
                        "name": name,
                        "scopes": scopes.to_json(),
                        "can_act": scopes.act,
                        "granted_at": grant.granted_at,
                        "connected": connected,
                    })
                })
            })
            .collect();
        let requests: Vec<Value> = self
            .automation
            .queue
            .all()
            .iter()
            .map(Pending::to_json)
            .collect();
        (clients.into(), requests.into())
    }

    /// Publish `mesh.automation` when its state changed.
    pub(super) fn publish_automation_state(&mut self) -> VecDeque<SourcedRequest> {
        if self.automation.published.is_some()
            && self.automation.is_idle()
            && !self.automation.events.take_state_check()
        {
            return VecDeque::new();
        }
        let (clients, requests) = self.automation_clients();
        let state = json!({
            "available": self.automation.socket_active,
            "clients": clients,
            "requests": requests,
            "prompt": self.has_consent_prompt(),
        });
        if self.automation.published.as_ref() == Some(&state) {
            return VecDeque::new();
        }
        self.automation.revision += 1;
        let mut payload = state.clone();
        payload["revision"] = self.automation.revision.to_string().into();
        self.automation.published = Some(state);
        self.broadcast_service_event(ServiceEvent::Updated {
            service: AUTOMATION_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload,
        })
        .unwrap_or_else(|error| {
            tracing::warn!("failed to publish automation state: {error}");
            VecDeque::new()
        })
    }
}

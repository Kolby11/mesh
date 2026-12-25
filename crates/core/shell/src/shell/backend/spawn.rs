use super::super::*;
use super::candidates::backend_launch_candidates_from_graph_with_capabilities;
use super::{BackendLaunchCandidate, BackendLifecycleStatusRecord, BackendRuntimeStatus};

/// `__shell` key holding the resolved theme tokens for `theme.read` providers.
const AMBIENT_THEME_TOKENS: &str = "theme_tokens";

/// The theme and locale every backend sees as `__shell`, with the token map
/// only for `theme.read` providers.
fn ambient_shell_context(
    theme: &mesh_core_theme::ThemeEngine,
    locale: &str,
    reads_theme: bool,
) -> serde_json::Value {
    let snapshot = theme.active_snapshot();
    // Keep the ambient context generic and scalar. Providers receive the same
    // explicit render metadata as the renderer, without being allowed to
    // author the committed theme snapshot.
    let mut ambient = serde_json::json!({
        "theme": theme.active().id,
        "locale": locale,
        "theme_mode": snapshot.mode,
        "theme_color_scheme": snapshot.color_scheme,
        "theme_contrast": snapshot.contrast,
        "theme_is_dark": snapshot.color_scheme.eq_ignore_ascii_case("dark"),
    });
    if reads_theme && let Some(fields) = ambient.as_object_mut() {
        fields.insert(AMBIENT_THEME_TOKENS.into(), serde_json::json!(snapshot.tokens));
    }
    ambient
}

impl Shell {
    pub(in crate::shell) fn next_backend_identity(
        &mut self,
        interface: &str,
        activation_generation: u64,
    ) -> mesh_core_backend::BackendIdentity {
        let epoch = self
            .backend_provider_epochs
            .entry(interface.to_string())
            .and_modify(|epoch| *epoch = epoch.saturating_add(1).max(1))
            .or_insert(1);
        mesh_core_backend::BackendIdentity::new(activation_generation, *epoch)
    }

    pub(in crate::shell) fn spawn_backend_modules(
        &mut self,
        runtime: &tokio::runtime::Handle,
        tx: mpsc::UnboundedSender<ShellMessage>,
        wake: WakeHandle,
    ) {
        if self.composition_mode.is_recovery() {
            tracing::warn!(
                "configured shell graph/profile is invalid; recovery mode starts without backend modules"
            );
            return;
        }
        let graph_path = self.installed_module_graph_path();
        match self.load_installed_module_graph_cached() {
            Ok(graph) => {
                let graph = graph.clone();
                let (candidates, statuses) = backend_launch_candidates_from_graph_with_capabilities(
                    &graph,
                    &self.modules,
                    &self.settings_store,
                    self.interfaces.snapshot().as_ref(),
                    &self.effective_capabilities,
                );
                for status in statuses {
                    self.record_backend_runtime_status(
                        status.interface.clone(),
                        status
                            .provider_id
                            .clone()
                            .unwrap_or_else(|| "<none>".to_string()),
                        BackendRuntimeStatus::from_str(status.status),
                        status.message.clone(),
                    );
                    if matches!(
                        status.status,
                        "optional_backend_unavailable" | "optional_backend_inactive"
                    ) {
                        tracing::debug!(
                            interface = status.interface,
                            provider_id = status.provider_id.as_deref().unwrap_or("<none>"),
                            status = status.status,
                            "{}",
                            status.message
                        );
                    } else {
                        tracing::warn!(
                            interface = status.interface,
                            provider_id = status.provider_id.as_deref().unwrap_or("<none>"),
                            status = status.status,
                            "{}",
                            status.message
                        );
                    }
                }
                for mut candidate in candidates {
                    self.apply_shell_runtime_settings(&mut candidate);
                    self.spawn_backend_candidate(runtime, tx.clone(), candidate, wake.clone());
                }
            }
            Err(err) => {
                let message = format!(
                    "failed to load installed module graph from {}; no backend services started: {err}",
                    graph_path.display()
                );
                tracing::error!("{message}");
                self.diagnostics.record_lifecycle_error(
                    "@mesh/shell".to_string(),
                    "module_graph_load_failed",
                    message,
                );
            }
        }
    }

    /// Inject the generic `__shell` context into every backend's settings:
    /// ambient shell-owned state (active theme, locale) any provider may read
    /// via `mesh.config().__shell`. This is deliberately service-agnostic —
    /// core never injects per-interface values. A provider granted
    /// `theme.read` also receives the resolved theme tokens as
    /// `__shell.theme_tokens`.
    pub(in crate::shell) fn apply_shell_runtime_settings(
        &self,
        candidate: &mut BackendLaunchCandidate,
    ) {
        Self::apply_ambient_settings(candidate, &self.theme, self.locale.current());
    }

    /// [`Self::apply_shell_runtime_settings`] for a candidate activation,
    /// whose theme and locale are not committed yet.
    pub(in crate::shell) fn apply_ambient_settings(
        candidate: &mut BackendLaunchCandidate,
        theme: &mesh_core_theme::ThemeEngine,
        locale: &str,
    ) {
        let reads_theme = candidate
            .capabilities
            .is_granted(&mesh_core_capability::Capability::new("theme.read"));
        let ambient = ambient_shell_context(theme, locale, reads_theme);
        if let Some(settings) = candidate.settings.as_object_mut() {
            settings.insert("__shell".to_string(), ambient);
        } else {
            candidate.settings = serde_json::json!({ "__shell": ambient });
        }
    }

    /// Hands running backends the committed ambient context after a profile
    /// switch kept them or the theme changed. A generation keeps the token
    /// projection it was granted at launch.
    pub(in crate::shell) fn refresh_backend_ambient_context(&self) {
        let locale = self.locale.current();
        let base = ambient_shell_context(&self.theme, locale, false);
        let with_tokens =
            std::cell::LazyCell::new(|| ambient_shell_context(&self.theme, locale, true));
        for slot in self.backend_runtimes.values() {
            slot.settings_tx.send_if_modified(|current| {
                let reads_theme = current
                    .get("__shell")
                    .is_some_and(|shell| shell.get(AMBIENT_THEME_TOKENS).is_some());
                let ambient = if reads_theme { &*with_tokens } else { &base };
                if current.get("__shell") == Some(ambient) {
                    return false;
                }
                match current.as_object_mut() {
                    Some(fields) => {
                        fields.insert("__shell".into(), ambient.clone());
                    }
                    None => *current = serde_json::json!({ "__shell": ambient.clone() }),
                }
                true
            });
        }
    }

    pub(in crate::shell) fn apply_committed_backend_settings(&self) {
        for slot in self.backend_runtimes.values().chain(
            self.pending_backend_runtimes.values().map(|pending| &pending.slot),
        ) {
            let mut fields = match self.settings_store.namespace(&slot.provider_id) {
                serde_json::Value::Object(fields) => fields,
                _ => serde_json::Map::new(),
            };
            fields.remove("__shell");
            slot.settings_tx.send_if_modified(|current| {
                // A namespace edit cannot replace the generation's ambient host context.
                if let Some(ambient) = current.get("__shell") {
                    fields.insert("__shell".into(), ambient.clone());
                }
                let namespace = serde_json::Value::Object(fields);
                if *current == namespace {
                    return false;
                }
                *current = namespace;
                true
            });
        }
    }

    /// Keep a provider whose update waits for a newer runtime
    /// ([`InstalledModuleGraph::runtime_hold`]) off the script on disk: it
    /// starts from the script this process last started it with, or not at
    /// all. `graph` is the graph the candidate was built from.
    pub(in crate::shell) fn hold_backend_source(
        &self,
        graph: &InstalledModuleGraph,
        candidate: &mut BackendLaunchCandidate,
    ) -> Result<(), BackendLifecycleStatusRecord> {
        if graph.runtime_hold(&candidate.module_id).is_none() {
            return Ok(());
        }
        match self.started_backend_sources.get(&candidate.module_id) {
            Some(source) => {
                candidate.script_source.clone_from(source);
                Ok(())
            }
            None => Err(BackendLifecycleStatusRecord {
                interface: candidate.interface.clone(),
                provider_id: Some(candidate.module_id.clone()),
                status: "runtime_held",
                message: format!(
                    "backend provider {} was updated for a newer MESH runtime and cannot start until MESH restarts",
                    candidate.module_id
                ),
            }),
        }
    }

    pub(in crate::shell) fn spawn_backend_candidate(
        &mut self,
        runtime: &tokio::runtime::Handle,
        tx: mpsc::UnboundedSender<ShellMessage>,
        candidate: BackendLaunchCandidate,
        wake: WakeHandle,
    ) {
        let interface = candidate.interface.clone();
        let slot = self.start_backend_candidate(runtime, tx, candidate, wake);
        self.stage_backend_runtime_activation(interface, slot);
    }

    /// Start a backend without publishing it as the active command handler.
    /// Provider switches use this to keep the old runtime serving until the
    /// candidate has completed its script initialization.
    pub(in crate::shell) fn start_backend_candidate(
        &mut self,
        runtime: &tokio::runtime::Handle,
        tx: mpsc::UnboundedSender<ShellMessage>,
        candidate: BackendLaunchCandidate,
        wake: WakeHandle,
    ) -> BackendRuntimeSlot {
        let event_provider_id = candidate.module_id.clone();
        let identity = self.next_backend_identity(&candidate.interface, self.activation_generation);
        self.start_backend_candidate_with_event_id(
            runtime,
            tx,
            candidate,
            wake,
            event_provider_id,
            identity,
        )
    }

    pub(in crate::shell) fn start_backend_candidate_with_event_id(
        &mut self,
        runtime: &tokio::runtime::Handle,
        tx: mpsc::UnboundedSender<ShellMessage>,
        candidate: BackendLaunchCandidate,
        wake: WakeHandle,
        initial_event_provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
    ) -> BackendRuntimeSlot {
        let generation = mesh_core_backend::next_runtime_generation();
        let (cmd_tx, cmd_rx) = mpsc::channel(mesh_core_backend::BACKEND_COMMAND_QUEUE_CAPACITY);
        self.started_backend_sources
            .insert(candidate.module_id.clone(), candidate.script_source.clone());

        let shell_tx = tx.clone();
        let ingress = self.backend_ingress.clone();
        let interface = candidate.interface.clone();
        let provider_id = candidate.module_id.clone();
        let event_provider_id = Arc::new(std::sync::RwLock::new(initial_event_provider_id));
        let bridge_event_provider_id = event_provider_id.clone();
        let identity_handle = Arc::new(RwLock::new(identity));
        let bridge_identity_handle = identity_handle.clone();
        let (backend_tx, mut backend_rx) =
            mpsc::channel::<BackendServiceEvent>(mesh_core_backend::BACKEND_EVENT_QUEUE_CAPACITY);
        let bridge_interface = interface.clone();
        let bridge_provider_id = provider_id.clone();
        let bridge_wake = wake;
        let bridge_task = runtime.spawn(async move {
            while let Some(event) = backend_rx.recv().await {
                let current_event_provider_id = bridge_event_provider_id
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                let message = match event {
                    BackendServiceEvent::Update(update) => {
                        ShellMessage::BackendServiceUpdate {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id,
                            identity: update.identity,
                            event: ServiceEvent::Updated {
                                service: update.service.to_string(),
                                source_module: update.source_module.to_string(),
                                payload: update.payload,
                            },
                        }
                    }
                    BackendServiceEvent::CommandResult(result) => {
                        let call_id = result.call_id;
                        let command = result.command;
                        let payload = result.result;
                        let outcome = result.outcome;
                        let generation = result.generation;
                        let identity = result.identity;
                        tracing::debug!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            command = command.as_str(),
                            result = %payload,
                            "backend command result"
                        );
                        ShellMessage::BackendCommandResult {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            generation,
                            call_id,
                            command,
                            result: payload,
                            outcome,
                        }
                    }
                    BackendServiceEvent::InterfaceEvent(event) => {
                        let name = event.name;
                        let payload = event.payload;
                        let generation = event.generation;
                        let identity = event.identity;
                        tracing::debug!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            event = name.as_str(),
                            payload = %payload,
                            "backend interface event"
                        );
                        ShellMessage::BackendInterfaceEvent {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            name,
                            payload,
                            generation,
                        }
                    }
                    BackendServiceEvent::Started { identity, .. } => {
                        tracing::info!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            "backend runtime started"
                        );
                        ShellMessage::BackendLifecycle {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            stage: "runtime".to_string(),
                            status: "running".to_string(),
                            message: "backend runtime started".to_string(),
                        }
                    }
                    BackendServiceEvent::InitFailed {
                        message, identity, ..
                    } => {
                        tracing::warn!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            "{message}"
                        );
                        ShellMessage::BackendLifecycle {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            stage: "init".to_string(),
                            status: "init_failed".to_string(),
                            message: message.clone(),
                        }
                    }
                    BackendServiceEvent::CallbackFailed {
                        stage,
                        message,
                        identity,
                        ..
                    } => {
                        tracing::warn!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            "{message}"
                        );
                        ShellMessage::BackendLifecycle {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            stage,
                            status: "callback_failed".to_string(),
                            message: message.clone(),
                        }
                    }
                    BackendServiceEvent::Failed {
                        stage,
                        message,
                        identity,
                        ..
                    } => {
                        tracing::warn!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            "{message}"
                        );
                        ShellMessage::BackendLifecycle {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            stage,
                            status: "failed".to_string(),
                            message: message.clone(),
                        }
                    }
                    BackendServiceEvent::Stopped { identity, .. } => {
                        tracing::info!(
                            interface = bridge_interface.as_str(),
                            provider_id = bridge_provider_id.as_str(),
                            "backend runtime stopped"
                        );
                        ShellMessage::BackendLifecycle {
                            interface: bridge_interface.clone(),
                            provider_id: current_event_provider_id.clone(),
                            identity,
                            stage: "runtime".to_string(),
                            status: "stopped".to_string(),
                            message: "backend runtime stopped".to_string(),
                        }
                    }
                };
                if !ingress.send(&shell_tx, &bridge_wake, message).await {
                    break;
                }
            }
        });
        let (settings_tx, settings_rx) = tokio::sync::watch::channel(candidate.settings);
        let demand = (candidate.demand == mesh_core_module::manifest::ProviderDemand::Consumers)
            .then(|| self.service_demand_receiver(&interface));
        let task = runtime.spawn(
            mesh_core_backend::spawn_backend_service_with_demand(
                candidate.module_id,
                candidate.service_name,
                candidate.capabilities,
                mesh_core_backend::BackendSettings::Live(settings_rx),
                candidate.script_source,
                Some(candidate.script_name),
                backend_tx,
                cmd_rx,
                candidate.command_registry,
                candidate.event_registry,
                generation,
                identity,
                identity_handle,
                demand,
            ),
        );
        BackendRuntimeSlot {
            interface,
            provider_id,
            event_provider_id,
            identity: bridge_identity_handle,
            generation,
            command_tx: cmd_tx,
            settings_tx,
            task: task.abort_handle(),
            tasks: Some(BackendRuntimeTasks::new(task, bridge_task)),
        }
    }
}

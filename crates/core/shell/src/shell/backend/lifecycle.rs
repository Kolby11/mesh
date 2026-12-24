use super::super::*;
use super::{BackendRuntimeStatus, BackendRuntimeStatusEntry};
use mesh_core_module::manifest::ModuleType;
use std::time::Duration;
use tokio::task::JoinHandle;

const BACKEND_STOP_DEADLINE: Duration = Duration::from_secs(2);
/// How long a staged provider may take to start and publish its first
/// snapshot. Generous, because providers start while the session is still
/// coming up; its purpose is to bound how long a hung one blocks the shell.
const BACKEND_READY_DEADLINE: Duration = Duration::from_secs(30);

impl Shell {
    pub(in crate::shell) fn reap_completed_backend_tasks(&mut self) {
        self.retiring_backend_runtimes.retain(|tasks| !tasks.is_finished());
        self.backend_restart_tasks.retain(|task| !task.is_finished());
    }

    /// Request every live backend to stop through its command channel and
    /// synchronously join the service and bridge tasks. The command sender is
    /// dropped before waiting so the backend guard can invoke authored `stop`,
    /// flush storage, and publish its terminal lifecycle event.
    pub(in crate::shell) fn shutdown_backend_runtimes(&mut self, runtime: &Runtime) {
        self.service_handlers.clear();

        let active_modules = self
            .backend_runtimes
            .values()
            .map(|slot| {
                let identity = *slot
                    .identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (slot.interface.clone(), slot.provider_id.clone(), identity)
            })
            .collect::<Vec<_>>();
        let mut slots = self
            .backend_runtimes
            .drain()
            .map(|(_, slot)| slot)
            .collect::<Vec<_>>();
        slots.extend(
            self.pending_backend_runtimes
                .drain()
                .map(|(_, pending)| pending.slot),
        );
        self.pending_profile_switch = None;
        if let Some(backends) = self.profile_candidates.take() {
            slots.extend(backends.slots.into_values());
        }
        for (interface, provider_id, identity) in active_modules {
            self.record_backend_runtime_status_with_identity_and_lifecycle(
                interface.clone(),
                provider_id.clone(),
                identity,
                BackendRuntimeStatus::Stopped,
                "shell runtime stopped".to_string(),
                false,
                true,
                false,
            );
            self.retire_backend_provider_generation(&interface, &provider_id, identity);
        }
        for slot in slots {
            self.settle_stopped_backend_generation(&slot);
            self.retire_backend_runtime_slot(slot);
        }

        let tasks = std::mem::take(&mut self.retiring_backend_runtimes);
        runtime.block_on(async move {
            for tasks in tasks {
                if let Some(service) = tasks.take_service() {
                    await_backend_task(service, "service").await;
                }
                if let Some(bridge) = tasks.take_bridge() {
                    await_backend_task(bridge, "event bridge").await;
                }
            }
        });
    }

    pub(in crate::shell) fn backend_identity_for_interface(
        &self,
        interface: &str,
    ) -> mesh_core_backend::BackendIdentity {
        self.backend_runtimes
            .get(interface)
            .map(|slot| {
                *slot
                    .identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            })
            .or_else(|| {
                self.pending_backend_runtimes.get(interface).map(|pending| {
                    *pending
                        .slot
                        .identity
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                })
            })
            .unwrap_or_default()
    }

    pub(in crate::shell) fn backend_provider_is_active_at_identity(
        &self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
    ) -> bool {
        self.backend_runtimes.get(interface).is_some_and(|slot| {
            *slot
                .event_provider_id
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                == provider_id
                && *slot
                    .identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    == identity
                && !self
                    .backend_runtime_status(interface, provider_id)
                    .is_some_and(|entry| {
                        entry.identity == identity && entry.status.rejects_provider_messages()
                    })
        })
    }

    /// Routes a state snapshot queued by the active runtime under an older tag.
    ///
    /// A profile candidate sends under its candidate event id, and committing an
    /// activation retags every kept runtime's activation generation. Snapshots
    /// the bridge queued before either change still come from the same
    /// incarnation (same provider epoch), so they are routed to the current tag
    /// rather than dropped as obsolete; the last one may be the only update the
    /// provider ever sends.
    pub(in crate::shell) fn current_incarnation_update_route(
        &self,
        interface: &str,
        provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
    ) -> (String, mesh_core_backend::BackendIdentity) {
        let Some(slot) = self.backend_runtimes.get(interface) else {
            return (provider_id, identity);
        };
        let current_identity = *slot
            .identity
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current_event_id = slot
            .event_provider_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if current_identity.provider_epoch != identity.provider_epoch
            || identity.activation_generation > current_identity.activation_generation
        {
            return (provider_id, identity);
        }
        let same_runtime = provider_id == current_event_id
            || provider_id
                .strip_prefix(crate::shell::profile::PROFILE_CANDIDATE_EVENT_PREFIX)
                .and_then(|rest| rest.rsplit_once(&format!("/{interface}/")))
                .is_some_and(|(_, module_id)| module_id == slot.provider_id);
        if same_runtime {
            (current_event_id, current_identity)
        } else {
            (provider_id, identity)
        }
    }

    pub(in crate::shell) fn backend_runtime_status(
        &self,
        interface: &str,
        provider_id: &str,
    ) -> Option<&BackendRuntimeStatusEntry> {
        self.backend_runtime_statuses
            .get(interface)
            .and_then(|providers| providers.get(provider_id))
    }

    pub(in crate::shell) fn record_backend_runtime_status(
        &mut self,
        interface: String,
        provider_id: String,
        status: BackendRuntimeStatus,
        message: String,
    ) {
        self.record_backend_runtime_status_with_health(
            interface,
            provider_id,
            status,
            message,
            true,
        );
    }

    pub(in crate::shell) fn record_backend_runtime_status_at_identity(
        &mut self,
        interface: String,
        provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: String,
    ) {
        self.record_backend_runtime_status_with_identity(
            interface,
            provider_id,
            identity,
            status,
            message,
            true,
        );
    }

    fn record_backend_runtime_status_with_health(
        &mut self,
        interface: String,
        provider_id: String,
        status: BackendRuntimeStatus,
        message: String,
        publish_health: bool,
    ) {
        let identity = self.backend_identity_for_interface(&interface);
        self.record_backend_runtime_status_with_identity_and_lifecycle(
            interface,
            provider_id,
            identity,
            status,
            message,
            publish_health,
            true,
            true,
        );
    }

    fn record_backend_runtime_status_with_identity(
        &mut self,
        interface: String,
        provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: String,
        publish_health: bool,
    ) {
        self.record_backend_runtime_status_with_identity_and_lifecycle(
            interface,
            provider_id,
            identity,
            status,
            message,
            publish_health,
            true,
            false,
        );
    }

    pub(super) fn record_supervised_backend_status(
        &mut self,
        interface: String,
        provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: String,
    ) {
        self.record_backend_runtime_status_with_identity_and_lifecycle(
            interface,
            provider_id,
            identity,
            status,
            message,
            true,
            true,
            true,
        );
    }

    fn record_backend_runtime_status_with_identity_and_lifecycle(
        &mut self,
        interface: String,
        provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: String,
        publish_health: bool,
        update_module_lifecycle: bool,
        shell_owned: bool,
    ) {
        self.invalidate_debug_snapshot_cache();
        let is_failure = matches!(
            status,
            BackendRuntimeStatus::InvalidManifest
                | BackendRuntimeStatus::MissingEntrypoint
                | BackendRuntimeStatus::MissingBinary
                | BackendRuntimeStatus::InitFailed
                | BackendRuntimeStatus::CallbackFailed
                | BackendRuntimeStatus::Failed
                | BackendRuntimeStatus::Quarantined
        );
        if is_failure {
            self.diagnostics.record_lifecycle_error(
                provider_id.clone(),
                status.as_str(),
                message.clone(),
            );
        } else if status == BackendRuntimeStatus::Running {
            self.diagnostics.resolve_lifecycle_errors(&provider_id);
        }
        let prev_failure_count = self
            .backend_runtime_status(&interface, &provider_id)
            .map(|entry| entry.failure_count)
            .unwrap_or(0);
        let failure_count = if is_failure {
            prev_failure_count + 1
        } else {
            prev_failure_count
        };
        self.backend_runtime_statuses
            .entry(interface.clone())
            .or_default()
            .insert(
                provider_id.clone(),
                BackendRuntimeStatusEntry {
                    interface: interface.clone(),
                    provider_id: provider_id.clone(),
                    status,
                    message: message.clone(),
                    identity,
                    failure_count,
                },
            );
        if update_module_lifecycle
            && (shell_owned
                || self.backend_runtime_status_is_authoritative(
                    &interface,
                    &provider_id,
                    identity,
                    status,
                ))
        {
            self.update_module_runtime_lifecycle(&provider_id, status, &message);
        }
        self.publish_backend_health_with_authority(
            &interface,
            &provider_id,
            identity,
            status,
            &message,
            publish_health,
            shell_owned,
        );
    }

    pub(in crate::shell) fn update_module_runtime_lifecycle(
        &mut self,
        provider_id: &str,
        status: BackendRuntimeStatus,
        message: &str,
    ) {
        let Some(module) = self.modules.get_mut(provider_id) else {
            return;
        };
        if module.manifest.package.module_type != ModuleType::Backend {
            return;
        }
        let result = match status {
            BackendRuntimeStatus::Running => module.mark_running(),
            BackendRuntimeStatus::CallbackFailed => {
                module.mark_degraded(message.to_string());
                Ok(())
            }
            BackendRuntimeStatus::Stopped => module.mark_unloaded(),
            BackendRuntimeStatus::Quarantined => module.mark_quarantined(message.to_string()),
            BackendRuntimeStatus::OptionalBackendUnavailable
            | BackendRuntimeStatus::OptionalBackendInactive => {
                module.mark_degraded(message.to_string());
                Ok(())
            }
            BackendRuntimeStatus::InvalidManifest
            | BackendRuntimeStatus::MissingCapability
            | BackendRuntimeStatus::MissingEntrypoint
            | BackendRuntimeStatus::MissingBinary
            | BackendRuntimeStatus::InitFailed
            | BackendRuntimeStatus::Failed
            | BackendRuntimeStatus::NoActiveProvider
            | BackendRuntimeStatus::UnmetBackendRequirement => {
                module.mark_failed(message.to_string())
            }
        };
        if let Err(error) = result {
            tracing::debug!(
                provider_id,
                "module lifecycle state did not accept backend status: {error}"
            );
        }
    }

    fn backend_runtime_status_is_authoritative(
        &self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
    ) -> bool {
        let pending_candidate =
            self.pending_backend_runtimes
                .get(interface)
                .is_some_and(|pending| {
                    pending.slot.provider_id == provider_id
                        && *pending
                            .slot
                            .identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            == identity
                })
                || self.profile_candidate_is_pending_at_identity(interface, provider_id, identity);
        if pending_candidate {
            return false;
        }

        self.backend_runtimes.get(interface).is_some_and(|slot| {
            slot.provider_id == provider_id
                && *slot
                    .identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    == identity
        }) || self.committed_provider_generation_matches(
            interface,
            provider_id,
            identity,
            matches!(
                status,
                BackendRuntimeStatus::Stopped | BackendRuntimeStatus::Quarantined
            ),
        )
    }

    fn committed_provider_generation_matches(
        &self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        include_retired: bool,
    ) -> bool {
        self.committed_provider_generations
            .get(interface)
            .is_some_and(|generation| {
                generation.provider_id == provider_id
                    && generation.identity == identity
                    && (include_retired || !generation.retired)
            })
    }

    fn commit_backend_provider_generation(&mut self, slot: &BackendRuntimeSlot) {
        let identity = *slot
            .identity
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.committed_provider_generations.insert(
            slot.interface.clone(),
            CommittedProviderGeneration {
                provider_id: slot.provider_id.clone(),
                identity,
                retired: false,
            },
        );
    }

    fn retire_backend_provider_generation(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
    ) {
        if let Some(generation) = self.committed_provider_generations.get_mut(interface)
            && generation.provider_id == provider_id
            && generation.identity == identity
        {
            generation.retired = true;
        }
    }

    #[cfg(test)]
    pub(in crate::shell) fn publish_backend_health_at_identity(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: &str,
        deliver: bool,
    ) {
        self.publish_backend_health_with_authority(
            interface,
            provider_id,
            identity,
            status,
            message,
            deliver,
            false,
        );
    }

    fn publish_backend_health_with_authority(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: &str,
        deliver: bool,
        shell_owned: bool,
    ) {
        let active_identity_matches = self.backend_runtimes.get(interface).is_some_and(|slot| {
            slot.provider_id == provider_id
                && *slot
                    .identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    == identity
        });
        let pending_identity_matches =
            self.pending_backend_runtimes
                .get(interface)
                .is_some_and(|pending| {
                    pending.slot.provider_id == provider_id
                        && *pending
                            .slot
                            .identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            == identity
                });
        let profile_candidate_is_pending =
            self.profile_candidate_is_pending_at_identity(interface, provider_id, identity);
        if pending_identity_matches || profile_candidate_is_pending {
            tracing::debug!(
                interface,
                provider_id,
                "kept candidate provider health private until activation commit"
            );
            return;
        }
        let retired_stop_matches = status == BackendRuntimeStatus::Stopped
            && self.committed_provider_generation_matches(interface, provider_id, identity, true);
        let committed_identity_matches =
            self.committed_provider_generation_matches(interface, provider_id, identity, false);
        if !shell_owned
            && !active_identity_matches
            && !committed_identity_matches
            && !retired_stop_matches
        {
            tracing::debug!(
                interface,
                provider_id,
                "ignored health transition from an inactive backend identity"
            );
            return;
        }
        let current_provider = self
            .backend_runtimes
            .get(interface)
            .map(|slot| slot.provider_id.as_str())
            .or_else(|| {
                self.pending_backend_runtimes
                    .get(interface)
                    .map(|pending| pending.slot.provider_id.as_str())
            });
        if current_provider.is_some_and(|current| current != provider_id)
            || !shell_owned
                && current_provider.is_none()
                && provider_id != "<none>"
                && !retired_stop_matches
        {
            tracing::debug!(
                interface,
                provider_id,
                "ignored health transition from an inactive provider"
            );
            return;
        }
        let (health_state, recoverable, available) = match status {
            BackendRuntimeStatus::Running => ("healthy", true, Some(true)),
            BackendRuntimeStatus::CallbackFailed => ("degraded", true, None),
            BackendRuntimeStatus::Quarantined => ("unavailable", false, Some(false)),
            BackendRuntimeStatus::NoActiveProvider
            | BackendRuntimeStatus::UnmetBackendRequirement
            | BackendRuntimeStatus::OptionalBackendUnavailable
            | BackendRuntimeStatus::OptionalBackendInactive
            | BackendRuntimeStatus::InvalidManifest
            | BackendRuntimeStatus::MissingCapability
            | BackendRuntimeStatus::MissingEntrypoint
            | BackendRuntimeStatus::MissingBinary
            | BackendRuntimeStatus::InitFailed
            | BackendRuntimeStatus::Failed
            | BackendRuntimeStatus::Stopped => ("unavailable", true, Some(false)),
        };

        if let Some(available) = available {
            let mut payload = self
                .latest_service_state
                .get(interface)
                .map(|latest| latest.state.as_ref().clone())
                .unwrap_or_else(|| serde_json::json!({}));
            if !payload.is_object() {
                payload = serde_json::json!({});
            }
            // A running backend is not an available service: a provider that
            // published `available: false` itself (lifecycle-written values
            // carry a reason) keeps it until it says otherwise.
            let provider_declined = available
                && payload.get("available") == Some(&serde_json::Value::Bool(false))
                && payload.get("availability_reason").is_none();
            if let Some(object) = payload.as_object_mut()
                && !provider_declined
            {
                object.insert("available".to_string(), serde_json::Value::Bool(available));
                if !available {
                    object.insert(
                        "availability_reason".to_string(),
                        serde_json::Value::String(message.to_string()),
                    );
                } else {
                    object.remove("availability_reason");
                }
            }
            let state_changed = self
                .latest_service_state
                .get(interface)
                .is_none_or(|latest| latest.provider_id != provider_id || *latest.state != payload);
            let event = ServiceEvent::Updated {
                service: interface.to_string(),
                source_module: provider_id.to_string(),
                payload: payload.clone(),
            };
            let generation = self
                .latest_service_state
                .get(interface)
                .map_or(1, |latest| latest.generation.saturating_add(1));
            let mut latest = LatestServiceState::new_with_identity(
                interface.to_string(),
                provider_id.to_string(),
                generation,
                identity,
                payload,
            );
            if available
                && let Some(previous) = self.latest_service_state.get(interface)
                && previous.provider_id == provider_id
                && previous.identity == identity
            {
                latest.layer_origins = previous.layer_origins.clone();
            }
            self.latest_service_state
                .insert(interface.to_string(), latest);
            if deliver && state_changed {
                match self.deliver_service_event(&event) {
                    Ok(requests) => self.enqueue_effects(requests),
                    Err(error) => tracing::warn!(
                        interface,
                        provider_id,
                        "failed to deliver backend availability transition: {error}"
                    ),
                }
            }
        }

        let health_event = ServiceEvent::InterfaceEvent {
            service: interface.to_string(),
            source_module: provider_id.to_string(),
            name: "health".to_string(),
            payload: serde_json::json!({
                "interface": interface,
                "provider_id": provider_id,
                "state": health_state,
                "reason": message,
                "recoverable": recoverable,
            }),
        };
        let health_transition_changed =
            self.latest_service_health
                .get(interface)
                .is_none_or(|previous| {
                    self.latest_service_health_identities
                        .get(interface)
                        .is_none_or(|previous_identity| *previous_identity != identity)
                        || backend_health_transition_changed(previous, &health_event)
                });
        self.latest_service_health
            .insert(interface.to_string(), health_event.clone());
        self.latest_service_health_identities
            .insert(interface.to_string(), identity);
        if deliver && health_transition_changed {
            match self.deliver_service_event(&health_event) {
                Ok(requests) => self.enqueue_effects(requests),
                Err(error) => tracing::warn!(
                    interface,
                    provider_id,
                    "failed to deliver backend health transition: {error}"
                ),
            }
        }
    }

    pub(in crate::shell) fn stop_backend_runtime(&mut self, interface: &str) {
        self.stop_backend_runtime_with_health(interface, true);
    }

    /// Close a backend's command ingress and retain both runtime task handles
    /// until completion or the shutdown join. Closing the command channel lets the backend
    /// lifecycle guard run the authored stop hook and flush durable storage;
    /// abort is reserved for the bounded final cleanup path.
    pub(in crate::shell) fn retire_backend_runtime_slot(&mut self, slot: BackendRuntimeSlot) {
        if slot.tasks.is_none() {
            // Test and legacy slots may not carry retained join handles; do
            // not leave their synthetic task detached after the sender closes.
            slot.task.abort();
        }
        let tasks = slot.tasks;
        drop(slot.command_tx);
        if let Some(tasks) = tasks {
            self.retiring_backend_runtimes.push(tasks);
        }
    }

    fn stop_backend_runtime_with_health(&mut self, interface: &str, publish_health: bool) {
        self.service_handlers.remove(interface);
        if let Some(slot) = self.backend_runtimes.remove(interface) {
            let identity = *slot
                .identity
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.settle_stopped_backend_generation(&slot);
            let interface_name = slot.interface.clone();
            let provider_id = slot.provider_id.clone();
            self.retire_backend_runtime_slot(slot);
            self.rollback_bound_service_states_for_provider(&interface_name, &provider_id);
            let terminal_failure_already_recorded = self
                .backend_runtime_status(&interface_name, &provider_id)
                .map(|entry| {
                    matches!(
                        entry.status,
                        BackendRuntimeStatus::InitFailed | BackendRuntimeStatus::Failed
                    )
                })
                .unwrap_or(false);
            if !terminal_failure_already_recorded {
                self.record_backend_runtime_status_with_identity(
                    interface_name.clone(),
                    provider_id.clone(),
                    identity,
                    BackendRuntimeStatus::Stopped,
                    "runtime stopped".to_string(),
                    publish_health,
                );
            }
            self.retire_backend_provider_generation(&interface_name, &provider_id, identity);
        }
    }

    fn settle_stopped_backend_generation(&mut self, slot: &BackendRuntimeSlot) {
        let stale_calls = self
            .pending_service_call_routes
            .iter()
            .filter(|(_, route)| {
                route.interface == slot.interface && route.generation == slot.generation
            })
            .map(|(call_id, _)| *call_id)
            .collect::<Vec<_>>();

        for call_id in stale_calls {
            for state in self.command_throttle.values_mut() {
                if state
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.call_id.raw() == call_id)
                {
                    state.pending = None;
                }
            }
            let call = mesh_core_backend::CallId::from_raw(call_id);
            mesh_core_backend::finish_call(call);
            self.complete_service_call_route(
                call,
                "stale_generation",
                &serde_json::json!({
                    "ok": false,
                    "status": "stale_generation",
                    "error": "backend runtime stopped before command settlement",
                }),
            );
        }
    }

    pub(in crate::shell) fn replace_backend_runtime(
        &mut self,
        interface: String,
        slot: BackendRuntimeSlot,
    ) {
        self.invalidate_debug_snapshot_cache();
        if let Some(state) = self.backend_supervision.get_mut(&interface) {
            state.invalidate_pending_restart();
        }
        // A ready replacement takes over without an observable unavailable
        // gap between the old and new provider.
        self.stop_backend_runtime_with_health(&interface, false);
        self.service_handlers
            .insert(interface.clone(), slot.command_tx.clone());
        self.commit_backend_provider_generation(&slot);
        self.backend_runtimes.insert(interface, slot);
    }

    pub(in crate::shell) fn retag_backend_runtimes_for_activation(
        &mut self,
        activation_generation: u64,
    ) {
        for state in self.backend_supervision.values_mut() {
            if state.restart_pending
                && state.pending_identity.activation_generation != activation_generation
            {
                state.invalidate_pending_restart();
            }
        }
        let identities = self
            .backend_runtimes
            .iter()
            .map(|(interface, slot)| {
                let mut identity = slot
                    .identity
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                identity.activation_generation = activation_generation;
                (interface.clone(), *identity, slot.provider_id.clone())
            })
            .collect::<Vec<_>>();
        for (interface, identity, provider_id) in identities {
            if let Some(entry) = self
                .backend_runtime_statuses
                .get_mut(&interface)
                .and_then(|providers| providers.get_mut(&provider_id))
            {
                entry.identity = identity;
            }
            if let Some(latest) = self.latest_service_state.get_mut(&interface)
                && latest.provider_id == provider_id
            {
                latest.identity = identity;
            }
            if let Some(ServiceEvent::InterfaceEvent { source_module, .. }) =
                self.latest_service_health.get(&interface)
                && source_module == &provider_id
            {
                self.latest_service_health_identities
                    .insert(interface.clone(), identity);
            }
            if let Some(generation) = self.committed_provider_generations.get_mut(&interface)
                && generation.provider_id == provider_id
            {
                generation.identity = identity;
                generation.retired = false;
            }
        }
    }

    /// Keep a newly spawned runtime private until it has reported a lifecycle
    /// start and, for stateful contracts, a valid initial snapshot.
    pub(in crate::shell) fn stage_backend_runtime_activation(
        &mut self,
        interface: String,
        slot: BackendRuntimeSlot,
    ) {
        self.stage_pending_backend_runtime(interface, slot, PendingBackendPurpose::Startup);
    }

    pub(in crate::shell) fn stage_backend_runtime_switch(
        &mut self,
        interface: String,
        slot: BackendRuntimeSlot,
        graph_path: PathBuf,
    ) {
        self.stage_pending_backend_runtime(
            interface,
            slot,
            PendingBackendPurpose::ProviderSelection(graph_path),
        );
    }

    pub(super) fn stage_pending_backend_runtime(
        &mut self,
        interface: String,
        slot: BackendRuntimeSlot,
        purpose: PendingBackendPurpose,
    ) {
        if let Some(previous) = self.pending_backend_runtimes.remove(&interface) {
            let identity = *previous
                .slot
                .identity
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let previous_interface = previous.slot.interface.clone();
            let previous_provider = previous.slot.provider_id.clone();
            let abandons_start = matches!(previous.purpose, PendingBackendPurpose::Startup)
                && matches!(purpose, PendingBackendPurpose::ProviderSelection(_))
                && !self.backend_runtimes.contains_key(&interface);
            if abandons_start
                || matches!(previous.purpose, PendingBackendPurpose::SupervisedRestart)
            {
                // A failed explicit selection must leave the pending recovery attempt available.
                self.defer_backend_restart(&interface, &previous_provider, identity);
            }
            self.retire_backend_runtime_slot(previous.slot);
            self.record_backend_runtime_status_with_identity_and_lifecycle(
                previous_interface,
                previous_provider,
                identity,
                BackendRuntimeStatus::Stopped,
                "superseded by a newer provider switch".to_string(),
                true,
                false,
                false,
            );
        }
        self.pending_backend_runtimes.insert(
            interface,
            PendingBackendRuntime {
                slot,
                purpose,
                staged_at: std::time::Instant::now(),
                started: false,
                initial_state: None,
            },
        );
    }

    fn complete_backend_runtime_switch(&mut self, interface: &str, provider_id: &str) {
        let Some(pending) = self.pending_backend_runtimes.get(interface) else {
            return;
        };
        if pending.slot.provider_id != provider_id {
            return;
        }

        let PendingBackendPurpose::ProviderSelection(graph_path) = pending.purpose.clone() else {
            let pending = self
                .pending_backend_runtimes
                .remove(interface)
                .expect("pending backend runtime was just observed");
            self.finish_backend_runtime_switch(interface, provider_id, pending);
            return;
        };

        // Durable writes run one at a time. The ready provider stays staged,
        // buffering its newer snapshots, until the one in flight finishes;
        // that may be the write of this very selection.
        if self.durable_write_pending() {
            return;
        }

        if self.file_watcher_tx.is_some() {
            let operation = ProfileWriteOperation::BackendProviderSelection {
                interface: interface.to_string(),
                provider_id: provider_id.to_string(),
            };
            let write_interface = interface.to_string();
            let write_provider_id = provider_id.to_string();
            let write_path = graph_path.clone();
            if let Err(error) = self.start_profile_write(operation, move || {
                crate::shell::module_config::write_composed_provider_selection(
                    &write_path,
                    &write_interface,
                    &write_provider_id,
                )
                .map(|()| DurableProfileWriteResult::Complete)
                .map_err(|error| error.to_string())
            }) {
                self.fail_backend_runtime_switch(
                    interface,
                    provider_id,
                    format!(
                        "provider {provider_id} became ready for {interface}, but its selection worker could not start: {error}"
                    ),
                );
            }
            return;
        }

        let pending = self
            .pending_backend_runtimes
            .remove(interface)
            .expect("pending backend runtime was just observed");
        if let Err(error) = crate::shell::module_config::write_composed_provider_selection(
            &graph_path,
            interface,
            provider_id,
        ) {
            self.fail_pending_backend_runtime_switch(
                interface,
                provider_id,
                pending,
                format!(
                    "provider {provider_id} became ready for {interface}, but its selection could not be saved: {error}"
                ),
            );
            return;
        }
        self.finish_backend_runtime_switch(interface, provider_id, pending);
    }

    /// Save the selection of a provider that became ready while another
    /// durable write was in flight. One per finished write: each save is a
    /// durable write itself.
    pub(in crate::shell) fn resume_ready_provider_selection(&mut self) {
        if self.durable_write_pending() {
            return;
        }
        let ready = self
            .pending_backend_runtimes
            .iter()
            .find(|(interface, pending)| {
                matches!(pending.purpose, PendingBackendPurpose::ProviderSelection(_))
                    && pending.started
                    && (pending.initial_state.is_some()
                        || !self.service_requires_initial_state(interface))
            })
            .map(|(interface, pending)| (interface.clone(), pending.slot.provider_id.clone()));
        if let Some((interface, provider_id)) = ready {
            self.complete_backend_runtime_switch(&interface, &provider_id);
        }
    }

    pub(in crate::shell) fn complete_backend_runtime_switch_after_persistence(
        &mut self,
        interface: &str,
        provider_id: &str,
    ) {
        let Some(pending) = self.pending_backend_runtimes.remove(interface) else {
            self.diagnostics.record_lifecycle_error(
                "@mesh/settings",
                "provider_selection_pending_runtime_missing",
                format!(
                    "provider {provider_id} became ready for {interface}, but its pending runtime was missing"
                ),
            );
            return;
        };
        if pending.slot.provider_id != provider_id
            || !matches!(pending.purpose, PendingBackendPurpose::ProviderSelection(_))
        {
            self.pending_backend_runtimes
                .insert(interface.to_string(), pending);
            return;
        }

        let candidate_graph = match self.load_installed_module_graph_candidate() {
            Ok(graph) => graph,
            Err(error) => {
                self.fail_pending_backend_runtime_switch(
                    interface,
                    provider_id,
                    pending,
                    format!(
                        "provider selection was saved but the candidate graph could not be refreshed: {error}"
                    ),
                );
                return;
            }
        };
        if let Err(error) = self.commit_installed_module_graph(candidate_graph) {
            self.fail_pending_backend_runtime_switch(
                interface,
                provider_id,
                pending,
                format!(
                    "provider selection was saved but locale catalogs could not be committed: {error}"
                ),
            );
            return;
        }
        self.finish_backend_runtime_switch(interface, provider_id, pending);
    }

    fn finish_backend_runtime_switch(
        &mut self,
        interface: &str,
        provider_id: &str,
        pending: PendingBackendRuntime,
    ) {
        if !matches!(pending.purpose, PendingBackendPurpose::SupervisedRestart) {
            self.backend_supervision.remove(interface);
        }
        let identity = *pending
            .slot
            .identity
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let initial_state = pending.initial_state;
        self.replace_backend_runtime(interface.to_string(), pending.slot);
        self.note_backend_running(interface);
        if let Some(payload) = initial_state {
            self.publish_prepared_backend_state(interface, provider_id, payload);
        }
        if let Some(module) = self.modules.get_mut(provider_id) {
            module.clear_quarantine();
        }
        self.record_backend_runtime_status_at_identity(
            interface.to_string(),
            provider_id.to_string(),
            identity,
            BackendRuntimeStatus::Running,
            "backend runtime ready".to_string(),
        );
        self.play_due_startup_sound(interface);
        tracing::info!(
            interface,
            provider_id,
            "switched active backend provider live"
        );
    }

    pub(in crate::shell) fn fail_pending_backend_runtime_switch(
        &mut self,
        interface: &str,
        provider_id: &str,
        pending: PendingBackendRuntime,
        message: String,
    ) {
        let identity = *pending
            .slot
            .identity
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.retire_backend_runtime_slot(pending.slot);
        self.record_backend_runtime_status_with_identity_and_lifecycle(
            interface.to_string(),
            provider_id.to_string(),
            identity,
            BackendRuntimeStatus::Failed,
            message.clone(),
            true,
            false,
            false,
        );
        self.diagnostics.record_lifecycle_error(
            "@mesh/settings",
            "provider_selection_write_failed",
            message.clone(),
        );
        tracing::warn!(interface, provider_id, "{message}");
    }

    pub(in crate::shell) fn fail_backend_runtime_switch(
        &mut self,
        interface: &str,
        provider_id: &str,
        message: String,
    ) {
        let Some(pending) = self.pending_backend_runtimes.remove(interface) else {
            return;
        };
        if pending.slot.provider_id != provider_id
            || !matches!(pending.purpose, PendingBackendPurpose::ProviderSelection(_))
        {
            self.pending_backend_runtimes
                .insert(interface.to_string(), pending);
            return;
        }
        self.fail_pending_backend_runtime_switch(interface, provider_id, pending, message);
    }

    #[cfg(test)]
    pub(in crate::shell) fn handle_backend_lifecycle(
        &mut self,
        interface: String,
        provider_id: String,
        stage: String,
        status: String,
        message: String,
    ) {
        let identity = self.backend_identity_for_interface(&interface);
        self.handle_backend_lifecycle_at_identity(
            interface,
            provider_id,
            identity,
            stage,
            status,
            message,
        );
    }

    pub(in crate::shell) fn handle_backend_lifecycle_at_identity(
        &mut self,
        interface: String,
        provider_id: String,
        identity: mesh_core_backend::BackendIdentity,
        stage: String,
        status: String,
        message: String,
    ) {
        // A provider adopted by a profile commit while still starting may
        // have queued its readiness or failure under the candidate tag.
        let (provider_id, identity) = if provider_id
            .starts_with(crate::shell::profile::PROFILE_CANDIDATE_EVENT_PREFIX)
            && !self.profile_candidate_is_pending_at_identity(&interface, &provider_id, identity)
        {
            self.current_incarnation_update_route(&interface, provider_id, identity)
        } else {
            (provider_id, identity)
        };
        let runtime_status = BackendRuntimeStatus::from_str(&status);
        let is_prepared_provider =
            self.pending_backend_runtimes
                .get(&interface)
                .is_some_and(|pending| {
                    pending.slot.provider_id == provider_id
                        && *pending
                            .slot
                            .identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            == identity
                })
                || self.profile_candidate_is_pending_at_identity(
                    &interface,
                    &provider_id,
                    identity,
                );
        let is_active_provider =
            self.backend_provider_is_active_at_identity(&interface, &provider_id, identity);
        if !is_prepared_provider && !is_active_provider {
            tracing::debug!(
                interface,
                provider_id,
                status = runtime_status.as_str(),
                "ignored lifecycle transition from an inactive backend identity"
            );
            return;
        }
        self.record_backend_runtime_status_with_identity_and_lifecycle(
            interface.clone(),
            provider_id.clone(),
            identity,
            runtime_status,
            message.clone(),
            true,
            !is_prepared_provider,
            false,
        );
        if self.handle_profile_backend_lifecycle_at_identity(
            &interface,
            &provider_id,
            identity,
            runtime_status,
        ) {
            return;
        }
        let event_provider_is_pending =
            self.pending_backend_runtimes
                .get(&interface)
                .is_some_and(|pending| {
                    pending.slot.provider_id == provider_id
                        && *pending
                            .slot
                            .identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            == identity
                });
        if event_provider_is_pending {
            if runtime_status == BackendRuntimeStatus::Running {
                if let Some(pending) = self.pending_backend_runtimes.get_mut(&interface) {
                    pending.started = true;
                }
                let needs_initial_state = self.service_requires_initial_state(&interface)
                    && self
                        .pending_backend_runtimes
                        .get(&interface)
                        .is_some_and(|pending| pending.initial_state.is_none());
                if needs_initial_state {
                    tracing::info!(
                        interface,
                        provider_id,
                        "provider started; waiting for a valid initial service snapshot"
                    );
                } else {
                    self.complete_backend_runtime_switch(&interface, &provider_id);
                }
            } else if matches!(
                runtime_status,
                BackendRuntimeStatus::InitFailed
                    | BackendRuntimeStatus::Failed
                    | BackendRuntimeStatus::Stopped
            ) && let Some(pending) = self.pending_backend_runtimes.remove(&interface)
            {
                self.retire_failed_backend_candidate(pending, identity, runtime_status, &message);
                tracing::warn!(
                    interface,
                    provider_id,
                    stage,
                    "backend candidate failed before readiness: {message}"
                );
            }
            return;
        }
        let event_provider_is_current = self.backend_runtimes.get(&interface).is_some_and(|slot| {
            slot.provider_id == provider_id
                && *slot
                    .identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    == identity
        });
        if runtime_status == BackendRuntimeStatus::Running && event_provider_is_current {
            self.note_backend_running(&interface);
        }
        if matches!(
            runtime_status,
            BackendRuntimeStatus::InitFailed
                | BackendRuntimeStatus::Failed
                | BackendRuntimeStatus::Stopped
        ) && event_provider_is_current
        {
            tracing::debug!(
                interface = interface,
                stage = stage,
                "cleaning backend runtime slot"
            );
            self.stop_backend_runtime_with_health(&interface, false);
            self.supervise_backend_failure_at_identity(&interface, &provider_id, identity);
        }
    }

    pub(in crate::shell) fn capture_pending_backend_update_at_identity(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        event: &ServiceEvent,
    ) -> bool {
        let matches_pending = self
            .pending_backend_runtimes
            .get(interface)
            .is_some_and(|pending| {
                pending.slot.provider_id == provider_id
                    && *pending
                        .slot
                        .identity
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        == identity
            });
        if !matches_pending {
            return false;
        }
        let ServiceEvent::Updated {
            service,
            source_module: _,
            payload,
        } = self.normalize_service_event(event.clone())
        else {
            return true;
        };
        if !self.validate_service_state_shape(interface, provider_id, &payload) {
            self.abort_pending_backend_runtime(
                interface,
                provider_id,
                BackendRuntimeStatus::Failed,
                "provider emitted an invalid initial service snapshot",
            );
            return true;
        }
        let should_commit = if let Some(pending) = self.pending_backend_runtimes.get_mut(interface)
        {
            pending.initial_state = Some(payload);
            pending.started
        } else {
            false
        };
        if should_commit {
            self.complete_backend_runtime_switch(interface, provider_id);
        }
        tracing::debug!(
            interface,
            provider_id,
            service,
            "buffered prepared provider snapshot"
        );
        true
    }

    /// Stop waiting for every staged provider that is not ready
    /// [`BACKEND_READY_DEADLINE`] after it was launched, because a staged
    /// provider blocks profile switches, graph reconciliation and restarts.
    /// A provider started with the shell that is running and only lacks its
    /// first snapshot is adopted as it is, like a late profile candidate; any
    /// other one is retired as a failed candidate.
    pub(in crate::shell) fn expire_pending_backend_runtimes(&mut self, now: std::time::Instant) {
        if self.next_pending_backend_deadline().is_none_or(|deadline| deadline > now) {
            return;
        }
        let expired: Vec<(String, String)> = self
            .pending_backend_runtimes
            .iter()
            .filter(|(_, pending)| pending.staged_at + BACKEND_READY_DEADLINE <= now)
            .map(|(interface, pending)| (interface.clone(), pending.slot.provider_id.clone()))
            .collect();
        for (interface, provider_id) in expired {
            if !self.backend_runtimes.contains_key(&interface)
                && let Some(pending) = self.pending_backend_runtimes.get(&interface)
                && matches!(pending.purpose, PendingBackendPurpose::Startup)
                && pending.started
            {
                tracing::warn!(
                    interface,
                    provider_id,
                    "provider published no snapshot in time; serving contract defaults"
                );
                self.complete_backend_runtime_switch(&interface, &provider_id);
                continue;
            }
            self.abort_pending_backend_runtime(
                &interface,
                &provider_id,
                BackendRuntimeStatus::InitFailed,
                &format!(
                    "provider was not ready within {} s of starting",
                    BACKEND_READY_DEADLINE.as_secs()
                ),
            );
        }
    }

    /// When the earliest staged provider runs out of time to become ready.
    /// `None` while a durable write is in flight: a selected provider that is
    /// already ready stays staged until its selection is saved.
    pub(in crate::shell) fn next_pending_backend_deadline(&self) -> Option<std::time::Instant> {
        if self.durable_write_pending() {
            return None;
        }
        self.pending_backend_runtimes
            .values()
            .map(|pending| pending.staged_at + BACKEND_READY_DEADLINE)
            .min()
    }

    fn abort_pending_backend_runtime(
        &mut self,
        interface: &str,
        provider_id: &str,
        status: BackendRuntimeStatus,
        message: &str,
    ) {
        let Some(pending) = self.pending_backend_runtimes.remove(interface) else {
            return;
        };
        let identity = *pending
            .slot
            .identity
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.record_backend_runtime_status_with_identity_and_lifecycle(
            interface.to_string(),
            provider_id.to_string(),
            identity,
            status,
            message.to_string(),
            true,
            false,
            false,
        );
        self.retire_failed_backend_candidate(pending, identity, status, message);
        tracing::warn!(interface, provider_id, "{message}");
    }

    fn retire_failed_backend_candidate(
        &mut self,
        pending: PendingBackendRuntime,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
        message: &str,
    ) {
        let interface = pending.slot.interface.clone();
        let provider_id = pending.slot.provider_id.clone();
        self.retire_backend_runtime_slot(pending.slot);
        if self.backend_runtimes.contains_key(&interface) {
            return;
        }
        self.update_module_runtime_lifecycle(&provider_id, status, message);
        // Nothing else serves the interface, so a provider that fails while
        // starting gets the retries and failover a running one would. A failed
        // explicit selection leaves recovery to the attempt it replaced.
        if !matches!(pending.purpose, PendingBackendPurpose::ProviderSelection(_)) {
            self.supervise_backend_failure_at_identity(&interface, &provider_id, identity);
        }
    }

    fn publish_prepared_backend_state(
        &mut self,
        interface: &str,
        provider_id: &str,
        payload: serde_json::Value,
    ) {
        let event = ServiceEvent::Updated {
            service: interface.to_string(),
            source_module: provider_id.to_string(),
            payload,
        };
        if self.record_shell_service_state(&event) {
            match self.deliver_service_event(&event) {
                Ok(requests) => self.enqueue_effects(requests),
                Err(error) => tracing::warn!(
                    interface,
                    provider_id,
                    "failed to deliver prepared provider snapshot: {error}"
                ),
            }
        }
    }
}

fn backend_health_transition_changed(previous: &ServiceEvent, next: &ServiceEvent) -> bool {
    let (
        ServiceEvent::InterfaceEvent {
            service: previous_service,
            source_module: previous_source,
            name: previous_name,
            payload: previous_payload,
        },
        ServiceEvent::InterfaceEvent {
            service: next_service,
            source_module: next_source,
            name: next_name,
            payload: next_payload,
        },
    ) = (previous, next)
    else {
        return true;
    };

    previous_service != next_service
        || previous_source != next_source
        || previous_name != next_name
        || previous_payload.get("state") != next_payload.get("state")
        || previous_payload.get("recoverable") != next_payload.get("recoverable")
}

async fn await_backend_task(task: JoinHandle<()>, role: &str) {
    let mut task = task;
    tokio::select! {
        result = &mut task => {
            if let Err(error) = result {
                tracing::debug!(role, "backend {role} task ended during shutdown: {error}");
            }
        }
        _ = tokio::time::sleep(BACKEND_STOP_DEADLINE) => {
            tracing::warn!(role, "backend {role} task exceeded shutdown deadline; aborting");
            task.abort();
            let _ = task.await;
        }
    }
}

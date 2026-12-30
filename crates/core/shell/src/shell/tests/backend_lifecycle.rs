use super::common::*;
use super::*;
use crate::shell::backend::BackendSupervisionState;
use mesh_core_backend::BackendIdentity;
use mesh_core_module::{ModuleHealthState, ModuleState};

pub(super) const AUDIO_INTERFACE: &str = "mesh.audio";
pub(super) const AUDIO_PRIMARY: &str = "@mesh/pipewire-audio";
const AUDIO_FALLBACK: &str = "@mesh/pulseaudio-audio";
const AUDIO_SCRIPT: &str = "function start(self)
    state = { available = true, percent = 65, muted = false }
end";

#[test]
fn test_shells_present_into_memory_instead_of_a_compositor() {
    let shell = Shell::new();

    assert!(shell.presentation_engine.is_testing_backend());
}

#[test]
fn kept_backends_receive_the_committed_ambient_context_without_restarting() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _) = backend_runtime_slot(&runtime, AUDIO_INTERFACE, AUDIO_PRIMARY);
    slot.settings_tx.send_replace(serde_json::json!({
        "unit": "F",
        "__shell": {"theme": "previous-profile-theme", "locale": "sk"}
    }));
    let mut settings = slot.settings_tx.subscribe();
    shell.backend_runtimes.insert(AUDIO_INTERFACE.into(), slot);
    shell.refresh_backend_ambient_context();
    let current = settings.borrow_and_update().clone();
    assert_eq!(current["unit"], "F");
    assert_eq!(current["__shell"]["theme"], shell.theme.active().id.as_str());
    assert_eq!(current["__shell"]["locale"], shell.locale.current());
    assert!(current["__shell"]["theme_is_dark"].is_boolean());
    shell.refresh_backend_ambient_context();
    assert!(!settings.has_changed().unwrap(), "an unchanged context is not resent");
}

#[test]
fn theme_tokens_reach_only_backends_granted_theme_read() {
    let shell = Shell::new();
    let candidate = |capabilities: &[&str]| BackendLaunchCandidate {
        module_id: "@test/compositor".to_string(),
        interface: "mesh.compositor".to_string(),
        service_name: "compositor".to_string(),
        entrypoint_path: std::path::PathBuf::from("src/main.luau"),
        script_name: "@test/compositor/main.luau".to_string(),
        script_source: String::new(),
        capabilities: mesh_core_capability::CapabilitySet::from_ids(
            capabilities.iter().map(|id| id.to_string()),
        ),
        settings: serde_json::json!({}),
        command_registry: None,
        event_registry: None,
        demand: Default::default(),
        observes: Vec::new(),
    };

    let mut reader = candidate(&["theme.read"]);
    shell.apply_shell_runtime_settings(&mut reader);
    let tokens = reader.settings["__shell"]["theme_tokens"]
        .as_object()
        .expect("theme.read providers receive the token map");
    assert_eq!(tokens.len(), shell.theme.active_snapshot().tokens.len());

    let mut other = candidate(&[]);
    shell.apply_shell_runtime_settings(&mut other);
    assert!(other.settings["__shell"].get("theme_tokens").is_none());
}

#[test]
fn activation_candidates_receive_the_candidate_theme_tokens() {
    let shell = Shell::new();
    let candidate = |capabilities: &[&str]| BackendLaunchCandidate {
        module_id: "@test/compositor".to_string(),
        interface: "mesh.compositor".to_string(),
        service_name: "compositor".to_string(),
        entrypoint_path: std::path::PathBuf::from("src/main.luau"),
        script_name: "@test/compositor/main.luau".to_string(),
        script_source: String::new(),
        capabilities: mesh_core_capability::CapabilitySet::from_ids(
            capabilities.iter().map(|id| id.to_string()),
        ),
        settings: serde_json::json!({}),
        command_registry: None,
        event_registry: None,
        demand: Default::default(),
        observes: Vec::new(),
    };
    let mut engine = mesh_core_theme::ThemeEngine::new(mesh_core_theme::default_theme());
    engine.update_active(|active| {
        active.id = "@test/square:square".into();
        active.tokens_mut().insert(
            "window.radius".into(),
            mesh_core_theme::TokenValue::String("0px".into()),
        );
    });

    let mut reader = candidate(&["theme.read"]);
    shell.apply_ambient_settings(&mut reader, &engine, "sk");
    let ambient = &reader.settings["__shell"];
    assert_eq!(ambient["theme"], "@test/square:square");
    assert_eq!(ambient["locale"], "sk");
    assert_eq!(ambient["theme_tokens"]["window.radius"], "0px");

    let mut other = candidate(&[]);
    shell.apply_ambient_settings(&mut other, &engine, "sk");
    assert!(other.settings["__shell"].get("theme_tokens").is_none());
}

#[test]
fn refreshed_ambient_context_keeps_each_generation_token_projection() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (reader, _) = backend_runtime_slot(&runtime, "mesh.compositor", "@test/compositor");
    reader.settings_tx.send_replace(serde_json::json!({
        "__shell": {"theme": "previous", "theme_tokens": {}}
    }));
    let (other, _) = backend_runtime_slot(&runtime, AUDIO_INTERFACE, AUDIO_PRIMARY);
    other
        .settings_tx
        .send_replace(serde_json::json!({"__shell": {"theme": "previous"}}));
    let reader_rx = reader.settings_tx.subscribe();
    let other_rx = other.settings_tx.subscribe();
    shell.backend_runtimes.insert("mesh.compositor".into(), reader);
    shell.backend_runtimes.insert(AUDIO_INTERFACE.into(), other);

    shell.refresh_backend_ambient_context();

    let tokens = reader_rx.borrow()["__shell"]["theme_tokens"].clone();
    assert_eq!(
        tokens.as_object().map(|map| map.len()),
        Some(shell.theme.active_snapshot().tokens.len())
    );
    assert!(other_rx.borrow()["__shell"].get("theme_tokens").is_none());
}

#[test]
fn namespace_updates_reach_active_and_staged_slots_with_their_ambient_context() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (active, _) = backend_runtime_slot(&runtime, AUDIO_INTERFACE, AUDIO_PRIMARY);
    let (staged, _) = backend_runtime_slot(&runtime, AUDIO_INTERFACE, AUDIO_PRIMARY);
    let (other, _) = backend_runtime_slot(&runtime, "mesh.unrelated", "@test/unrelated");
    let ambient = serde_json::json!({"theme": "dark", "theme_is_dark": true});
    active
        .settings_tx
        .send_replace(serde_json::json!({"__shell": ambient}));
    staged
        .settings_tx
        .send_replace(serde_json::json!({"__shell": {"locale":"sk"}}));
    let mut active_settings = active.settings_tx.subscribe();
    let mut staged_settings = staged.settings_tx.subscribe();
    let other_settings = other.settings_tx.subscribe();
    shell
        .backend_runtimes
        .insert(AUDIO_INTERFACE.into(), active);
    shell
        .backend_runtimes
        .insert("mesh.unrelated".into(), other);
    shell.stage_backend_runtime_activation(AUDIO_INTERFACE.into(), staged);
    Arc::make_mut(&mut shell.settings_store).set_namespace(
        AUDIO_PRIMARY,
        serde_json::json!({"unit":"F", "__shell":{"theme":"forged"}}),
    );
    shell.apply_committed_backend_settings();
    assert_eq!(
        *active_settings.borrow_and_update(),
        serde_json::json!({"unit":"F", "__shell":ambient})
    );
    assert_eq!(
        *staged_settings.borrow_and_update(),
        serde_json::json!({"unit":"F", "__shell":{"locale":"sk"}})
    );
    assert!(!other_settings.has_changed().unwrap());
    shell.apply_committed_backend_settings();
    assert!(!active_settings.has_changed().unwrap());
    assert!(!staged_settings.has_changed().unwrap());
    Arc::make_mut(&mut shell.settings_store).set_namespace(AUDIO_PRIMARY, serde_json::json!({}));
    shell.apply_committed_backend_settings();
    assert_eq!(
        *active_settings.borrow(),
        serde_json::json!({"__shell":ambient})
    );
}

pub(super) fn supervised_audio_shell(
    runtime: &Runtime,
) -> (
    Shell,
    mpsc::UnboundedReceiver<types::ShellMessage>,
    tempfile::TempDir,
    tempfile::TempDir,
) {
    let graph = mesh_core_module::package::load_installed_module_graph(
        crate::shell::discovery::test_module_graph_path(),
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph);
    shell
        .interfaces
        .register_contract(test_contract(AUDIO_INTERFACE));
    let (primary_dir, primary) = module_instance(AUDIO_PRIMARY, Some("src/main.luau"));
    let (fallback_dir, fallback) = module_instance(AUDIO_FALLBACK, Some("src/main.luau"));
    let policy = mesh_core_capability::CapabilityPolicy::default();
    for module in [primary, fallback] {
        let provider_id = module.manifest.package.id.clone();
        fs::write(module.path.join("src/main.luau"), AUDIO_SCRIPT).unwrap();
        shell.interfaces.register(InterfaceProvider {
            interface: AUDIO_INTERFACE.into(),
            version: Some("1.0".into()),
            base_module: None,
            provider_module: provider_id.clone(),
            backend_name: provider_id.clone(),
            priority: 100,
        });
        Arc::make_mut(&mut shell.effective_capabilities).insert(
            provider_id.clone(),
            policy.resolve(&provider_id, &[], &[]).unwrap(),
        );
        shell.modules.insert(provider_id, module);
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let eventfd = rustix::event::eventfd(0, rustix::event::EventfdFlags::NONBLOCK).unwrap();
    shell.backend_respawn = Some(crate::shell::backend::BackendRespawnContext {
        handle: runtime.handle().clone(),
        tx,
        wake: crate::shell::WakeHandle::from_fd(&eventfd).unwrap(),
    });

    let (slot, _rx) = backend_runtime_slot(runtime, AUDIO_INTERFACE, AUDIO_PRIMARY);
    let identity = shell.next_backend_identity(AUDIO_INTERFACE, shell.activation_generation);
    *slot.identity.write().unwrap() = identity;
    shell.replace_backend_runtime(AUDIO_INTERFACE.into(), slot);
    shell.note_backend_running(AUDIO_INTERFACE);
    (shell, rx, primary_dir, fallback_dir)
}

fn fail_active_audio(shell: &mut Shell, provider_id: &str) {
    shell.handle_backend_lifecycle(
        AUDIO_INTERFACE.into(),
        provider_id.into(),
        "poll".into(),
        "failed".into(),
        "test runtime failure".into(),
    );
    assert!(!shell.backend_runtimes.contains_key(AUDIO_INTERFACE));
}

fn run_supervised_audio_restart(
    shell: &mut Shell,
    runtime: &Runtime,
    rx: &mut mpsc::UnboundedReceiver<types::ShellMessage>,
) {
    let state = &shell.backend_supervision[AUDIO_INTERFACE];
    assert!(state.restart_pending);
    let message = types::ShellMessage::BackendRestartDue {
        interface: AUDIO_INTERFACE.into(),
        provider_id: state.pending_provider_id.clone().unwrap(),
        identity: state.pending_identity,
        restart_generation: state.restart_generation,
    };
    let mut effects = VecDeque::new();
    shell.handle_shell_message(&mut effects, message).unwrap();
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            while shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE) {
                let message = rx.recv().await.expect("backend lifecycle message");
                if !matches!(message, types::ShellMessage::BackendRestartDue { .. }) {
                    shell.handle_shell_message(&mut effects, message).unwrap();
                }
            }
        })
        .await
        .expect("backend candidate did not finish initialization");
    });
}

#[test]
fn backend_supervision_preserves_history_through_readiness_and_failover() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, mut rx, _primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    for cycle in 1..=3 {
        fail_active_audio(&mut shell, AUDIO_PRIMARY);
        assert_eq!(
            shell.backend_supervision[AUDIO_INTERFACE].restart_count,
            cycle
        );
        run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
        assert_eq!(
            shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
            AUDIO_PRIMARY
        );
        assert_eq!(
            shell.backend_supervision[AUDIO_INTERFACE].restart_count,
            cycle
        );
        assert!(
            shell.backend_supervision[AUDIO_INTERFACE]
                .quarantined_providers
                .is_empty()
        );
    }
    fail_active_audio(&mut shell, AUDIO_PRIMARY);
    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_FALLBACK
    );
    let state = &shell.backend_supervision[AUDIO_INTERFACE];
    assert_eq!(state.restart_count, 0);
    assert!(state.quarantined_providers.contains(AUDIO_PRIMARY));
    let module = shell.module(AUDIO_PRIMARY).unwrap();
    assert_eq!(module.state, ModuleState::Quarantined);
    assert_eq!(module.health().state, ModuleHealthState::Unavailable);

    fail_active_audio(&mut shell, AUDIO_FALLBACK);
    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_FALLBACK
    );
    assert!(
        shell.backend_supervision[AUDIO_INTERFACE]
            .quarantined_providers
            .contains(AUDIO_PRIMARY)
    );

    shell
        .backend_supervision
        .get_mut(AUDIO_INTERFACE)
        .unwrap()
        .running_since = Some(Instant::now() - Duration::from_secs(60));
    fail_active_audio(&mut shell, AUDIO_FALLBACK);
    assert_eq!(shell.backend_supervision[AUDIO_INTERFACE].restart_count, 1);
    assert!(
        shell.backend_supervision[AUDIO_INTERFACE]
            .quarantined_providers
            .contains(AUDIO_PRIMARY)
    );
}

#[test]
fn backend_supervision_retries_replacement_initialization_failures() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, mut rx, primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    let source = primary_dir.path().join("src/main.luau");
    fs::write(&source, "function start(self) error('init failed') end").unwrap();
    fail_active_audio(&mut shell, AUDIO_PRIMARY);

    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    let state = &shell.backend_supervision[AUDIO_INTERFACE];
    assert_eq!(state.restart_count, 2);
    let failed_identity = state.pending_identity;
    let restart_generation = state.restart_generation;
    assert_eq!(
        shell
            .backend_runtime_status(AUDIO_INTERFACE, AUDIO_PRIMARY)
            .unwrap()
            .status,
        BackendRuntimeStatus::InitFailed
    );
    shell.handle_backend_restart_due_at_identity(
        AUDIO_INTERFACE,
        AUDIO_PRIMARY,
        BackendIdentity::default(),
        restart_generation,
    );
    assert_eq!(
        shell.backend_supervision[AUDIO_INTERFACE].pending_identity,
        failed_identity
    );
    assert!(!shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE));

    fs::remove_file(&source).unwrap();
    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert_eq!(shell.backend_supervision[AUDIO_INTERFACE].restart_count, 3);
    assert_eq!(
        shell
            .backend_runtime_status(AUDIO_INTERFACE, AUDIO_PRIMARY)
            .unwrap()
            .status,
        BackendRuntimeStatus::MissingEntrypoint
    );

    fs::write(
        &source,
        "function start(self) state = { percent = 'wrong type' } end",
    )
    .unwrap();
    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert!(!shell.backend_runtimes.contains_key(AUDIO_INTERFACE));
    assert!(
        shell.backend_supervision[AUDIO_INTERFACE]
            .quarantined_providers
            .contains(AUDIO_PRIMARY)
    );
    let module = shell.module(AUDIO_PRIMARY).unwrap();
    assert_eq!(module.state, ModuleState::Quarantined);
    assert_eq!(
        shell
            .backend_runtime_status(AUDIO_INTERFACE, AUDIO_PRIMARY)
            .unwrap()
            .status,
        BackendRuntimeStatus::Quarantined
    );

    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_FALLBACK
    );
    assert_eq!(
        shell.latest_service_state[AUDIO_INTERFACE].state["percent"],
        65
    );
}

#[test]
fn backend_status_updates_authoritative_module_lifecycle_and_health() {
    let mut shell = Shell::new();
    let (_dir, module) = module_instance("@mesh/pipewire-audio", Some("src/main.luau"));
    shell
        .modules
        .insert("@mesh/pipewire-audio".to_string(), module);

    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Running,
        "backend runtime started".to_string(),
    );
    let module = shell.module("@mesh/pipewire-audio").unwrap();
    assert_eq!(module.state, ModuleState::Running);
    assert_eq!(module.health().state, ModuleHealthState::Healthy);

    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Failed,
        "poll loop stopped".to_string(),
    );
    let module = shell.module("@mesh/pipewire-audio").unwrap();
    assert_eq!(module.state, ModuleState::Errored);
    assert_eq!(module.health().state, ModuleHealthState::Unavailable);

    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Running,
        "provider recovered".to_string(),
    );
    let module = shell.module("@mesh/pipewire-audio").unwrap();
    assert_eq!(module.state, ModuleState::Running);
    assert_eq!(module.health().state, ModuleHealthState::Healthy);
}

#[test]
fn backend_failure_delivers_unavailable_state_and_health_event() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(Arc::clone(&seen_events))));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    shell.record_shell_service_state(&service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 75 }),
    ));

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        "poll".to_string(),
        "failed".to_string(),
        "poll loop stopped".to_string(),
    );

    let events = seen_events.lock().unwrap();
    assert!(events.iter().any(|event| {
        matches!(
            event,
            ServiceEvent::Updated { payload, .. }
                if payload.get("available") == Some(&serde_json::Value::Bool(false))
        )
    }));
    assert!(events.iter().any(|event| {
        matches!(
            event,
            ServiceEvent::InterfaceEvent { name, payload, .. }
                if name == "health" && payload["state"] == "unavailable"
        )
    }));
}

#[test]
fn running_backend_keeps_the_providers_own_unavailable_state() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(Arc::clone(&seen_events))));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    shell.record_shell_service_state(&service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": false, "percent": 0 }),
    ));

    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Running,
        "provider started".to_string(),
    );

    let events = seen_events.lock().unwrap();
    assert!(!events.iter().any(|event| {
        matches!(
            event,
            ServiceEvent::Updated { payload, .. }
                if payload.get("available") == Some(&serde_json::Value::Bool(true))
        )
    }));
    drop(events);

    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Failed,
        "poll loop stopped".to_string(),
    );
    seen_events.lock().unwrap().clear();
    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Running,
        "provider recovered".to_string(),
    );
    assert!(seen_events.lock().unwrap().iter().any(|event| {
        matches!(
            event,
            ServiceEvent::Updated { payload, .. }
                if payload.get("available") == Some(&serde_json::Value::Bool(true))
                    && payload.get("availability_reason").is_none()
        )
    }));
}

#[test]
fn committed_provider_generation_publishes_recovery_and_rejects_stale_failure() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(Arc::clone(&seen_events))));

    let old_identity = BackendIdentity::new(7, 1);
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    *old_slot
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = old_identity;
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    shell.record_latest_service_state_at_identity(
        &service_update(
            "mesh.audio",
            "@mesh/audio",
            serde_json::json!({ "available": true, "percent": 75 }),
        ),
        old_identity,
    );

    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".to_string(),
        "@mesh/audio".to_string(),
        old_identity,
        "poll".to_string(),
        "failed".to_string(),
        "provider stopped".to_string(),
    );
    let failure_events = seen_events.lock().unwrap().clone();
    assert!(failure_events.iter().any(|event| {
        matches!(
            event,
            ServiceEvent::InterfaceEvent { name, payload, .. }
                if name == "health" && payload["state"] == "unavailable"
        )
    }));
    seen_events.lock().unwrap().clear();

    let new_identity = BackendIdentity::new(8, 2);
    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    *new_slot
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = new_identity;
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);
    shell.record_latest_service_state_at_identity(
        &service_update(
            "mesh.audio",
            "@mesh/audio",
            serde_json::json!({ "percent": 80 }),
        ),
        new_identity,
    );
    shell.publish_backend_health_at_identity(
        "mesh.audio",
        "@mesh/audio",
        new_identity,
        BackendRuntimeStatus::Running,
        "provider recovered",
        true,
    );

    let recovery_events = seen_events.lock().unwrap().clone();
    assert!(recovery_events.iter().any(|event| {
        matches!(
            event,
            ServiceEvent::Updated { source_module, payload, .. }
                if source_module == "@mesh/audio"
                    && payload["available"] == true
                    && payload["percent"] == 80
                    && payload.get("availability_reason").is_none()
        )
    }));
    assert!(recovery_events.iter().any(|event| {
        matches!(
            event,
                ServiceEvent::InterfaceEvent { source_module, name, payload, .. }
                if source_module == "@mesh/audio"
                    && name == "health"
                    && payload["state"] == "healthy"
        )
    }));
    assert_eq!(
        shell.latest_service_health_identities["mesh.audio"],
        new_identity
    );
    let recovery_event_count = recovery_events.len();
    shell.publish_backend_health_at_identity(
        "mesh.audio",
        "@mesh/audio",
        new_identity,
        BackendRuntimeStatus::Running,
        "same generation heartbeat",
        true,
    );
    assert_eq!(
        seen_events.lock().unwrap().len(),
        recovery_event_count,
        "repeated health status from one committed generation is not a transition"
    );

    seen_events.lock().unwrap().clear();
    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".to_string(),
        "@mesh/audio".to_string(),
        old_identity,
        "poll".to_string(),
        "failed".to_string(),
        "stale provider stopped".to_string(),
    );
    assert!(seen_events.lock().unwrap().is_empty());
    let latest_health = shell.latest_service_health.get("mesh.audio").unwrap();
    assert!(matches!(
        latest_health,
        ServiceEvent::InterfaceEvent { source_module, payload, .. }
            if source_module == "@mesh/audio" && payload["state"] == "healthy"
    ));
}

#[test]
fn uncommitted_provider_failure_does_not_publish_availability() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(Arc::clone(&seen_events))));

    let identity = BackendIdentity::new(11, 1);
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/candidate");
    *slot
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = identity;
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), slot);
    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".to_string(),
        "@mesh/candidate".to_string(),
        identity,
        "init".to_string(),
        "failed".to_string(),
        "candidate failed before commit".to_string(),
    );

    // A status record can outlive the candidate slot during cleanup. Its
    // identity alone must not make that uncommitted generation observable.
    shell.record_backend_runtime_status_at_identity(
        "mesh.audio".to_string(),
        "@mesh/candidate".to_string(),
        identity,
        BackendRuntimeStatus::Failed,
        "late candidate failure".to_string(),
    );

    assert!(seen_events.lock().unwrap().is_empty());
    assert!(!shell.latest_service_state.contains_key("mesh.audio"));
    assert!(!shell.latest_service_health.contains_key("mesh.audio"));
    // The late record must not count as a second failed start.
    assert_eq!(shell.backend_supervision["mesh.audio"].restart_count, 1);
}

#[test]
fn uncommitted_provider_failure_only_marks_a_module_failed_without_a_current_runtime() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (_dir, module) = module_instance("@mesh/candidate", Some("src/main.luau"));
    shell.modules.insert("@mesh/candidate".to_string(), module);

    let identity = BackendIdentity::new(11, 1);
    let (candidate, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/candidate");
    *candidate
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = identity;
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), candidate);

    // Starting a candidate is not a module lifecycle transition. The graph
    // and the live runtime remain authoritative until this candidate commits.
    assert_eq!(
        shell.module("@mesh/candidate").unwrap().state,
        ModuleState::Discovered
    );
    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".to_string(),
        "@mesh/candidate".to_string(),
        identity,
        "init".to_string(),
        "failed".to_string(),
        "candidate failed before commit".to_string(),
    );

    let module = shell.module("@mesh/candidate").unwrap();
    assert_eq!(module.state, ModuleState::Errored);
    assert_eq!(module.health().state, ModuleHealthState::Unavailable);

    // A late event from the retired candidate cannot recover the module.
    shell.record_backend_runtime_status_at_identity(
        "mesh.audio".to_string(),
        "@mesh/candidate".to_string(),
        identity,
        BackendRuntimeStatus::Running,
        "late candidate recovery".to_string(),
    );
    let module = shell.module("@mesh/candidate").unwrap();
    assert_eq!(module.state, ModuleState::Errored);
    assert_eq!(module.health().state, ModuleHealthState::Unavailable);
}

#[test]
fn failed_provider_candidate_preserves_the_current_module_lifecycle() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (_dir, module) = module_instance("@mesh/audio", Some("src/main.luau"));
    shell.modules.insert("@mesh/audio".to_string(), module);

    let old_identity = BackendIdentity::new(10, 1);
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    *old_slot
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = old_identity;
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".to_string(),
        "@mesh/audio".to_string(),
        old_identity,
        "runtime".to_string(),
        "running".to_string(),
        "current provider is ready".to_string(),
    );

    let candidate_identity = BackendIdentity::new(11, 2);
    let (candidate, _candidate_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    *candidate
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = candidate_identity;
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), candidate);
    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".to_string(),
        "@mesh/audio".to_string(),
        candidate_identity,
        "init".to_string(),
        "failed".to_string(),
        "replacement failed before commit".to_string(),
    );

    let module = shell.module("@mesh/audio").unwrap();
    assert_eq!(module.state, ModuleState::Running);
    assert_eq!(module.health().state, ModuleHealthState::Healthy);
    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/audio")
    );
}

#[test]
fn stale_restart_deadline_cannot_clear_or_run_a_newer_supervision_token() {
    let mut shell = Shell::new();
    shell.backend_supervision.insert(
        "mesh.audio".to_string(),
        BackendSupervisionState {
            restart_count: 1,
            restart_pending: true,
            pending_provider_id: Some("@mesh/old-audio".to_string()),
            pending_identity: BackendIdentity::default(),
            restart_generation: 7,
            running_since: None,
            quarantined_providers: std::collections::HashSet::new(),
        },
    );

    shell.handle_backend_restart_due("mesh.audio", "@mesh/new-audio", 7);
    let state = shell.backend_supervision.get("mesh.audio").unwrap();
    assert!(state.restart_pending);
    assert_eq!(
        state.pending_provider_id.as_deref(),
        Some("@mesh/old-audio")
    );

    shell.handle_backend_restart_due("mesh.audio", "@mesh/old-audio", 7);
    let state = shell.backend_supervision.get("mesh.audio").unwrap();
    assert!(!state.restart_pending);
    assert!(state.pending_provider_id.is_none());
}

#[test]
fn backend_lifecycle_uses_explicit_active_provider_from_package_graph() {
    let graph = mesh_core_module::package::load_installed_module_graph(
        crate::shell::discovery::test_module_graph_path(),
    )
    .unwrap();
    let (_pipewire_dir, pipewire) = module_instance("@mesh/pipewire-audio", Some("src/main.luau"));
    let (_pulse_dir, pulse) = module_instance("@mesh/pulseaudio-audio", Some("src/main.luau"));
    let (_upower_dir, upower) = module_instance("@mesh/upower-power", Some("src/main.luau"));
    let (_brightness_dir, brightness) =
        module_instance("@mesh/backlight-brightness", Some("src/main.luau"));
    let (_hyprland_dir, hyprland) = module_instance("@mesh/hyprland-wm", Some("src/main.luau"));
    let modules = HashMap::from([
        ("@mesh/pipewire-audio".to_string(), pipewire),
        ("@mesh/pulseaudio-audio".to_string(), pulse),
        ("@mesh/upower-power".to_string(), upower),
        ("@mesh/backlight-brightness".to_string(), brightness),
        ("@mesh/hyprland-wm".to_string(), hyprland),
    ]);

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &modules,
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert!(
        statuses
            .iter()
            .filter(|status| status
                .provider_id
                .as_ref()
                .is_some_and(|id| modules.contains_key(id)))
            .all(|status| status.status != "invalid_manifest"),
        "{statuses:?}"
    );
    assert_eq!(candidates.len(), 4);
    let audio = candidates
        .iter()
        .find(|candidate| candidate.interface == "mesh.audio")
        .unwrap();
    assert_eq!(audio.module_id, "@mesh/pipewire-audio");
    assert_eq!(audio.service_name, "audio");
    assert!(audio.entrypoint_path.ends_with("src/main.luau"));
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.interface == "mesh.power"
                && candidate.module_id == "@mesh/upower-power")
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.interface == "mesh.wm"
                && candidate.module_id == "@mesh/hyprland-wm")
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.interface == "mesh.brightness"
                && candidate.module_id == "@mesh/backlight-brightness")
    );
    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.module_id == "@mesh/pulseaudio-audio")
    );
}

#[test]
fn backend_lifecycle_never_falls_back_to_an_unselected_discovered_provider() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/selected": { "kind": "backend", "path": "@mesh/selected", "enabled": true },
                "@mesh/fallback": { "kind": "backend", "path": "@mesh/fallback", "enabled": true }
              },
              "providers": { "mesh.example": "@mesh/selected" }
            }"#,
        vec![
            r#"{
                  "name": "@mesh/selected",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "interfaces": [{ "name": "mesh.example", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.example", "provider": "selected" }]
                  }
                }"#,
            r#"{
                  "name": "@mesh/fallback",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "implements": [{ "interface": "mesh.example", "provider": "fallback" }]
                  }
                }"#,
        ],
    );
    // Only the unselected provider has a discovered runtime manifest. A
    // discovery-driven compatibility lane would incorrectly launch it.
    let (_fallback_dir, fallback) = module_instance("@mesh/fallback", Some("src/main.luau"));
    let modules = HashMap::from([("@mesh/fallback".to_string(), fallback)]);
    let interfaces = ResolvedServiceCatalogHandle::new();
    interfaces.register_contract(test_contract("mesh.example"));
    register_test_provider(&interfaces, "mesh.example", "@mesh/selected");
    register_test_provider(&interfaces, "mesh.example", "@mesh/fallback");

    let (candidates, statuses) =
        backend_launch_candidates_from_graph(&graph, &modules, &test_settings(), &interfaces);

    assert!(candidates.is_empty());
    assert!(statuses.iter().any(|status| {
        status.status == "invalid_manifest"
            && status.provider_id.as_deref() == Some("@mesh/selected")
            && status.message.contains("no discovered runtime manifest")
    }));
    assert!(
        statuses
            .iter()
            .all(|status| status.provider_id.as_deref() != Some("@mesh/fallback")),
        "the graph-selected provider must never fall back to discovery order"
    );
}

#[test]
fn backend_lifecycle_rejects_missing_backend_entrypoint_before_launch() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/backend": { "kind": "backend", "path": "@mesh/backend", "enabled": true }
              },
              "providers": { "mesh.audio": "@mesh/backend" }
            }"#,
        vec![
            r#"{
                  "name": "@mesh/backend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "interfaces": [{ "name": "mesh.audio", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.audio", "provider": "test" }]
                  }
                }"#,
        ],
    );
    let (_dir, module) = module_instance("@mesh/backend", None);
    let modules = HashMap::from([("@mesh/backend".to_string(), module)]);

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &modules,
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert!(candidates.is_empty());
    assert!(statuses.iter().any(|status| {
        status.status == "missing_entrypoint"
            && status.provider_id.as_deref() == Some("@mesh/backend")
    }));
}

#[test]
fn backend_lifecycle_rejects_escaping_backend_entrypoint_before_read() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/backend": { "kind": "backend", "path": "@mesh/backend", "enabled": true }
              },
              "providers": { "mesh.audio": "@mesh/backend" }
            }"#,
        vec![
            r#"{
                  "name": "@mesh/backend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "interfaces": [{ "name": "mesh.audio", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.audio", "provider": "test" }]
                  }
                }"#,
        ],
    );
    let (_dir, mut module) = module_instance("@mesh/backend", None);
    let manifest = std::sync::Arc::make_mut(&mut module.manifest);
    manifest.entrypoints.main = Some("../outside.luau".into());
    let modules = HashMap::from([("@mesh/backend".to_string(), module)]);

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &modules,
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert!(candidates.is_empty());
    assert!(statuses.iter().any(|status| {
        status.status == "missing_entrypoint"
            && status.provider_id.as_deref() == Some("@mesh/backend")
            && status.message.contains("contained")
    }));
}

#[cfg(unix)]
#[test]
fn backend_lifecycle_rejects_symlinked_backend_entrypoint_before_read() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/backend": { "kind": "backend", "path": "@mesh/backend", "enabled": true }
              },
              "providers": { "mesh.audio": "@mesh/backend" }
            }"#,
        vec![
            r#"{
                  "name": "@mesh/backend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "interfaces": [{ "name": "mesh.audio", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.audio", "provider": "test" }]
                  }
                }"#,
        ],
    );
    let (_dir, mut module) = module_instance("@mesh/backend", None);
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("main.luau"), "return 'outside'").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("main.luau"),
        module.path.join("escape.luau"),
    )
    .unwrap();
    let manifest = std::sync::Arc::make_mut(&mut module.manifest);
    manifest.entrypoints.main = Some("escape.luau".into());
    let modules = HashMap::from([("@mesh/backend".to_string(), module)]);

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &modules,
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert!(candidates.is_empty());
    assert!(statuses.iter().any(|status| {
        status.status == "missing_entrypoint"
            && status.provider_id.as_deref() == Some("@mesh/backend")
            && status.message.contains("symlink")
    }));
}

#[test]
fn backend_lifecycle_excludes_disabled_backend_modules() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/frontend": { "kind": "ui", "path": "@mesh/frontend", "enabled": true },
                "@mesh/backend": { "kind": "backend", "path": "@mesh/backend", "enabled": false }
              },
              "providers": {}
            }"#,
        vec![
            r#"{
                  "name": "@mesh/frontend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "ui",
                    "dependencies": { "backend": { "mesh.audio": ">=1.0.0" } }
                  }
                }"#,
            r#"{
                  "name": "@mesh/backend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "interfaces": [{ "name": "mesh.audio", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.audio", "provider": "test" }]
                  }
                }"#,
        ],
    );
    let (_dir, module) = module_instance("@mesh/backend", Some("src/main.luau"));
    let modules = HashMap::from([("@mesh/backend".to_string(), module)]);

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &modules,
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert!(candidates.is_empty());
    assert!(statuses.iter().any(|status| {
        status.status == "unmet_backend_requirement" && status.interface == "mesh.audio"
    }));
}

#[test]
fn backend_lifecycle_reports_frontend_requirement_without_active_provider() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/frontend": { "kind": "ui", "path": "@mesh/frontend", "enabled": true },
                "@mesh/backend": { "kind": "backend", "path": "@mesh/backend", "enabled": true }
              },
              "providers": {}
            }"#,
        vec![
            r#"{
                  "name": "@mesh/frontend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "ui",
                    "dependencies": { "backend": { "mesh.audio": ">=1.0.0" } }
                  }
                }"#,
            r#"{
                  "name": "@mesh/backend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "interfaces": [{ "name": "mesh.audio", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.audio", "provider": "test" }]
                  }
                }"#,
        ],
    );
    let (_dir, module) = module_instance("@mesh/backend", Some("src/main.luau"));
    let modules = HashMap::from([("@mesh/backend".to_string(), module)]);

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &modules,
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].interface, "mesh.audio");
    assert!(
        statuses
            .iter()
            .all(|status| status.status != "no_active_provider")
    );
}

#[test]
fn backend_lifecycle_reports_frontend_requirement_without_installed_provider() {
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/frontend": { "kind": "ui", "path": "@mesh/frontend", "enabled": true }
              },
              "providers": {}
            }"#,
        vec![
            r#"{
                  "name": "@mesh/frontend",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "ui",
                    "dependencies": { "backend": { "mesh.network": ">=1.0.0" } }
                  }
                }"#,
        ],
    );

    let (candidates, statuses) = backend_launch_candidates_from_graph(
        &graph,
        &HashMap::new(),
        &test_settings(),
        &ResolvedServiceCatalogHandle::new(),
    );

    assert!(candidates.is_empty());
    assert!(statuses.iter().any(|status| {
        status.status == "unmet_backend_requirement" && status.interface == "mesh.network"
    }));
}

#[test]
fn backend_lifecycle_status_names_match_phase_contract() {
    let statuses = [
        BackendRuntimeStatus::NoActiveProvider,
        BackendRuntimeStatus::UnmetBackendRequirement,
        BackendRuntimeStatus::InvalidManifest,
        BackendRuntimeStatus::MissingCapability,
        BackendRuntimeStatus::MissingEntrypoint,
        BackendRuntimeStatus::MissingBinary,
        BackendRuntimeStatus::InitFailed,
        BackendRuntimeStatus::Running,
        BackendRuntimeStatus::CallbackFailed,
        BackendRuntimeStatus::Failed,
        BackendRuntimeStatus::Stopped,
    ]
    .map(BackendRuntimeStatus::as_str);

    assert_eq!(
        statuses,
        [
            "no_active_provider",
            "unmet_backend_requirement",
            "invalid_manifest",
            "missing_capability",
            "missing_entrypoint",
            "missing_binary",
            "init_failed",
            "running",
            "callback_failed",
            "failed",
            "stopped",
        ]
    );
}

#[test]
fn backend_lifecycle_replacement_removes_old_command_sender_before_insert() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    let old_sender = old_slot.command_tx.clone();
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);

    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    let new_sender = new_slot.command_tx.clone();
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);

    assert!(!old_sender.is_closed());
    assert!(!new_sender.is_closed());
    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/new-audio")
    );
    assert!(shell.service_handlers.contains_key("mesh.audio"));
}

#[test]
fn backend_lifecycle_replacement_records_stopped_after_transient_poll_failure() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/old-audio".to_string(),
        BackendRuntimeStatus::CallbackFailed,
        "temporary poll failure".to_string(),
    );

    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);

    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/old-audio")
            .map(|entry| entry.status.as_str()),
        Some("stopped")
    );
}

#[test]
fn pending_provider_init_failure_keeps_current_runtime_active() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    let (candidate, _candidate_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.stage_backend_runtime_switch(
        "mesh.audio".to_string(),
        candidate,
        PathBuf::from("unused-module.json"),
    );

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/new-audio".to_string(),
        "init".to_string(),
        "init_failed".to_string(),
        "candidate initialization failed".to_string(),
    );

    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/old-audio")
    );
    assert!(!shell.pending_backend_runtimes.contains_key("mesh.audio"));
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/new-audio")
            .map(|entry| entry.status),
        Some(BackendRuntimeStatus::InitFailed)
    );
}

#[test]
fn stateful_provider_waits_for_valid_initial_snapshot_before_activation() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .interfaces
        .register_contract(test_contract("mesh.audio"));
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    let (candidate, _candidate_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), candidate);

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/new-audio".to_string(),
        "runtime".to_string(),
        "running".to_string(),
        "backend runtime started".to_string(),
    );
    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/old-audio")
    );

    shell
        .handle_shell_message(
            &mut VecDeque::new(),
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/new-audio".to_string(),
                identity: BackendIdentity::default(),
                event: service_update(
                    "mesh.audio",
                    "@mesh/new-audio",
                    serde_json::json!({
                        "available": true,
                        "percent": 55.0,
                        "muted": false,
                    }),
                ),
            },
        )
        .unwrap();

    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/new-audio")
    );
    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(55.0)
    );
}

/// Stages `@mesh/new-audio` and lets it run out of time to become ready.
fn expire_staged_audio(shell: &mut Shell, runtime: &Runtime, reports_running: bool) {
    let (candidate, _candidate_rx) =
        backend_runtime_slot(runtime, "mesh.audio", "@mesh/new-audio");
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), candidate);
    if reports_running {
        shell.handle_backend_lifecycle(
            "mesh.audio".to_string(),
            "@mesh/new-audio".to_string(),
            "runtime".to_string(),
            "running".to_string(),
            "backend runtime started".to_string(),
        );
    }
    let deadline = shell
        .next_pending_backend_deadline()
        .expect("a staged provider bounds the loop's sleep");
    shell.expire_pending_backend_runtimes(deadline - Duration::from_millis(1));
    assert!(shell.profile_switch_must_wait());

    shell.expire_pending_backend_runtimes(deadline);
    assert!(
        !shell.profile_switch_must_wait(),
        "a provider that never becomes ready must not block profile switches"
    );
    assert_eq!(shell.next_pending_backend_deadline(), None);
}

fn active_audio_provider(shell: &Shell) -> Option<&str> {
    shell
        .backend_runtimes
        .get("mesh.audio")
        .map(|slot| slot.provider_id.as_str())
}

fn shell_with_audio_contract() -> Shell {
    let shell = Shell::new();
    shell
        .interfaces
        .register_contract(test_contract("mesh.audio"));
    shell
}

#[test]
fn a_provider_whose_start_hangs_is_retired_and_retried_at_the_deadline() {
    let runtime = Runtime::new().unwrap();
    let mut shell = shell_with_audio_contract();

    expire_staged_audio(&mut shell, &runtime, false);

    assert_eq!(active_audio_provider(&shell), None);
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/new-audio")
            .map(|entry| entry.status),
        Some(BackendRuntimeStatus::InitFailed)
    );
    assert_eq!(shell.backend_supervision["mesh.audio"].restart_count, 1);
}

#[test]
fn a_running_provider_without_a_snapshot_is_adopted_only_when_nothing_else_serves() {
    let runtime = Runtime::new().unwrap();
    let mut shell = shell_with_audio_contract();
    expire_staged_audio(&mut shell, &runtime, true);
    assert_eq!(active_audio_provider(&shell), Some("@mesh/new-audio"));

    let mut shell = shell_with_audio_contract();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    expire_staged_audio(&mut shell, &runtime, true);
    assert_eq!(active_audio_provider(&shell), Some("@mesh/old-audio"));
}

#[test]
fn snapshots_queued_before_a_profile_commit_reach_the_committed_runtime() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .interfaces
        .register_contract(test_contract("mesh.audio"));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    *slot.identity.write().unwrap() = BackendIdentity::new(3, 2);
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    let send = |shell: &mut Shell, provider_id: &str, identity, percent: f64| {
        shell
            .handle_shell_message(
                &mut VecDeque::new(),
                super::types::ShellMessage::BackendServiceUpdate {
                    interface: "mesh.audio".to_string(),
                    provider_id: provider_id.to_string(),
                    identity,
                    event: service_update(
                        "mesh.audio",
                        "@mesh/new-audio",
                        serde_json::json!({ "available": true, "percent": percent, "muted": false }),
                    ),
                },
            )
            .unwrap();
        shell
            .latest_service_state
            .get("mesh.audio")
            .map(|latest| latest.state["percent"].clone())
    };

    // Queued by the candidate bridge before the switch committed.
    assert_eq!(
        send(
            &mut shell,
            "@mesh/profile-candidate/glass/mesh.audio/@mesh/new-audio",
            BackendIdentity::new(3, 2),
            40.0,
        ),
        Some(serde_json::json!(40.0))
    );
    // Queued by a kept runtime before the commit retagged its activation.
    assert_eq!(
        send(&mut shell, "@mesh/new-audio", BackendIdentity::new(2, 2), 45.0),
        Some(serde_json::json!(45.0))
    );
    // Another incarnation, or another provider's candidate, stays rejected.
    assert_eq!(
        send(&mut shell, "@mesh/new-audio", BackendIdentity::new(3, 1), 50.0),
        Some(serde_json::json!(45.0))
    );
    assert_eq!(
        send(
            &mut shell,
            "@mesh/profile-candidate/glass/mesh.audio/@mesh/old-audio",
            BackendIdentity::new(3, 2),
            55.0,
        ),
        Some(serde_json::json!(45.0))
    );
}

#[test]
fn invalid_prepared_snapshot_keeps_current_provider_active() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .interfaces
        .register_contract(test_contract("mesh.audio"));
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    let (candidate, _candidate_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.stage_backend_runtime_activation("mesh.audio".to_string(), candidate);

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/new-audio".to_string(),
        "runtime".to_string(),
        "running".to_string(),
        "backend runtime started".to_string(),
    );
    shell
        .handle_shell_message(
            &mut VecDeque::new(),
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/new-audio".to_string(),
                identity: BackendIdentity::default(),
                event: service_update(
                    "mesh.audio",
                    "@mesh/new-audio",
                    serde_json::json!({ "available": true, "percent": "unknown" }),
                ),
            },
        )
        .unwrap();

    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/old-audio")
    );
    assert!(!shell.pending_backend_runtimes.contains_key("mesh.audio"));
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/new-audio")
            .map(|entry| entry.status),
        Some(BackendRuntimeStatus::Failed)
    );
}

#[test]
fn ready_provider_is_persisted_before_live_runtime_handoff() {
    let runtime = Runtime::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let graph_path = directory.path().join("module.json");
    fs::write(
        &graph_path,
        r#"{
  "name": "@mesh/test-config",
  "version": "0.1.0",
  "mesh": {
    "schemaVersion": 1,
    "modulesDir": "modules",
    "providers": {"mesh.audio": "@mesh/old-audio"}
  }
}"#,
    )
    .unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    shell.backend_supervision.insert(
        "mesh.audio".into(),
        BackendSupervisionState {
            restart_count: 2,
            quarantined_providers: ["@mesh/new-audio".to_string()].into(),
            ..Default::default()
        },
    );
    let (candidate, _candidate_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.stage_backend_runtime_switch("mesh.audio".to_string(), candidate, graph_path.clone());

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/new-audio".to_string(),
        "runtime".to_string(),
        "running".to_string(),
        "backend runtime started".to_string(),
    );

    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(graph_path).unwrap()).unwrap();
    assert_eq!(saved["mesh"]["providers"]["mesh.audio"], "@mesh/new-audio");
    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/new-audio")
    );
    assert!(!shell.pending_backend_runtimes.contains_key("mesh.audio"));
    let supervision = &shell.backend_supervision["mesh.audio"];
    assert_eq!(supervision.restart_count, 0);
    assert!(supervision.quarantined_providers.is_empty());
}

#[test]
fn ready_provider_write_failure_keeps_current_runtime_active() {
    let runtime = Runtime::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    let (candidate, _candidate_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.stage_backend_runtime_switch(
        "mesh.audio".to_string(),
        candidate,
        directory.path().join("missing-module.json"),
    );

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/new-audio".to_string(),
        "runtime".to_string(),
        "running".to_string(),
        "backend runtime started".to_string(),
    );

    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/old-audio")
    );
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/new-audio")
            .map(|entry| entry.status),
        Some(BackendRuntimeStatus::Failed)
    );
}

#[test]
fn frontend_module_deactivation_removes_runtime_and_destroys_surface() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.register_component(Box::new(RecordingComponent::new(Arc::new(Mutex::new(
        Vec::new(),
    )))));

    let requests = shell
        .deactivate_frontend_module("@test/recording", None)
        .unwrap();

    assert!(requests.is_empty());
    assert!(shell.components.is_empty());
    assert!(!shell.component_by_surface.contains_key("@test/recording"));
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        &["@test/recording".to_string()]
    );
}

#[test]
fn retiring_a_component_returns_its_unmount_effects_and_purges_its_queued_effects() {
    let mut shell = Shell::new();
    let mut component = RecordingComponent::new(Arc::new(Mutex::new(Vec::new())));
    component.unmount_effects = vec![CoreRequest::PublishDiagnostics {
        message: "unmounted".into(),
    }];
    shell.register_component(Box::new(component));
    shell.components[0].mounted = true;
    shell.enqueue_effects([CoreRequest::PositionSurface {
        surface_id: "@test/recording".into(),
        margin_top: 0,
        margin_left: 0,
    }]);

    let requests = shell
        .deactivate_frontend_module("@test/recording", None)
        .unwrap();

    assert!(requests.iter().any(|request| matches!(
        &request.request,
        CoreRequest::PublishDiagnostics { message } if message == "unmounted"
    )));
    assert_eq!(shell.discard_scheduled_effects(), 0);
}

#[test]
fn legacy_graph_delta_uses_the_activation_coordinator_commit_boundary() {
    let mut shell = Shell::new();
    shell.active_profile_id = None;
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {},
              "providers": {}
            }"#,
        Vec::new(),
    );

    shell.activate_graph_candidate(graph.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while shell.pending_resource_preparation.is_some() || shell.pending_profile_switch.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "activation did not finish preparing resources and committing within 10 seconds"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
        shell.poll_pending_resource_preparation();
    }

    assert!(shell.pending_resource_preparation.is_none());
    assert!(shell.pending_profile_switch.is_none());
    assert_eq!(
        shell.installed_module_graph.as_ref().unwrap().diff(&graph),
        Default::default()
    );
    assert_eq!(
        shell
            .active_snapshot()
            .as_ref()
            .map(|snapshot| snapshot.generation()),
        Some(1)
    );
}

#[test]
fn committed_activation_replaces_the_previous_capability_grants() {
    let mut shell = Shell::new();
    shell.active_profile_id = None;
    let stale = mesh_core_capability::CapabilityPolicy::default()
        .resolve_in(
            &mesh_core_capability::CapabilityCatalog::builtin(),
            "@test/stale",
            &[],
            &[],
        )
        .unwrap();
    shell.effective_capabilities = Arc::new(HashMap::from([("@test/stale".to_string(), stale)]));
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {},
              "providers": {}
            }"#,
        Vec::new(),
    );

    shell.activate_graph_candidate(graph);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while shell.pending_resource_preparation.is_some() || shell.pending_profile_switch.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "activation did not finish preparing resources and committing within 10 seconds"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
        shell.poll_pending_resource_preparation();
    }

    assert!(shell.pending_profile_switch.is_none());
    assert!(shell.effective_capabilities.is_empty());
    assert!(
        shell
            .active_snapshot()
            .unwrap()
            .effective_capabilities()
            .is_empty()
    );
}

#[test]
fn newly_active_backend_interfaces_spawns_only_the_active_unrunning_provider() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let graph = graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {
                "@mesh/selected": { "kind": "backend", "path": "@mesh/selected", "enabled": true },
                "@mesh/fallback": { "kind": "backend", "path": "@mesh/fallback", "enabled": true },
                "@mesh/other": { "kind": "backend", "path": "@mesh/other", "enabled": true }
              },
              "providers": {
                "mesh.example": "@mesh/selected",
                "mesh.other": "@mesh/other"
              }
            }"#,
        vec![
            r#"{
                  "name": "@mesh/selected",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "interfaces": [{ "name": "mesh.example", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.example", "provider": "selected" }]
                  }
                }"#,
            r#"{
                  "name": "@mesh/fallback",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "implements": [{ "interface": "mesh.example", "provider": "fallback" }]
                  }
                }"#,
            r#"{
                  "name": "@mesh/other",
                  "version": "0.1.0",
                  "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "interfaces": [{ "name": "mesh.other", "version": "1.0", "contract": {} }],
                    "implements": [{ "interface": "mesh.other", "provider": "other" }]
                  }
                }"#,
        ],
    );

    // `@mesh/fallback` implements `mesh.example` but is not the graph's
    // selected provider: enabling it must never spawn anything.
    assert!(
        shell
            .newly_active_backend_interfaces(&graph, "@mesh/fallback")
            .is_empty()
    );

    // `@mesh/other` is the active provider for `mesh.other`, but a runtime is
    // already live for it: enabling it again must not respawn it.
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.other", "@mesh/other");
    shell.replace_backend_runtime("mesh.other".to_string(), slot);
    assert!(
        shell
            .newly_active_backend_interfaces(&graph, "@mesh/other")
            .is_empty()
    );

    // `@mesh/selected` is the active provider for `mesh.example` and has no
    // live runtime: enabling it must report that interface to spawn.
    assert_eq!(
        shell.newly_active_backend_interfaces(&graph, "@mesh/selected"),
        vec!["mesh.example".to_string()]
    );
}

#[test]
fn frontend_module_activation_mounts_shipped_surface_live() {
    let _lock = settings_env_lock();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let graph = shell.load_installed_module_graph_cached().unwrap().clone();

    let mut requests = shell
        .activate_frontend_module("@mesh/settings", &graph)
        .unwrap();

    assert!(!requests.is_empty());
    shell.drain_requests(&mut requests).unwrap();
    assert!(
        shell
            .components
            .iter()
            .any(|runtime| runtime.component.id() == "@mesh/settings")
    );
    assert!(shell.component_by_surface.contains_key("@mesh/settings"));

    let surface = shell.surfaces.get_mut("@mesh/settings").unwrap();
    surface.width = 420;
    surface.height = 1200;
    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@mesh/settings".into(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.render_components().unwrap();
    let mut requests = shell.publish_debug_snapshot().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.render_components().unwrap();

    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
        .unwrap();
    let buffer = runtime
        .parent
        .paint_buffer
        .as_ref()
        .and_then(mesh_core_render::SurfaceCanvas::as_raster)
        .expect("settings surface should have a full-shell paint buffer");
    let opaque_pixels = buffer
        .data()
        .chunks_exact(4)
        .filter(|pixel| pixel[3] != 0)
        .count();
    assert!(
        opaque_pixels > 20_000,
        "settings surface should paint substantial visible content, got {opaque_pixels} opaque pixels"
    );
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .any(|surface| surface == "@mesh/settings")
    );
    let config = runtime
        .parent
        .last_surface_config
        .as_ref()
        .expect("settings surface should be configured through the shell renderer");
    // Before an output is reported, Settings requests its default CSS extent.
    // Tooltips use separate popups on this backend and need no overlay reserve,
    // and the Settings root draws no shadow, so the buffer is the content.
    assert_eq!(config.content_size(), (1280, 880));
    assert_eq!(config.surface_size(), (1280, 880), "{:?}", config.padding());
    assert_eq!(config.role, mesh_core_wayland::SurfaceRole::Layer);
}

#[test]
fn changing_ui_font_repaints_the_mounted_settings_surface() {
    let _lock = settings_env_lock();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let graph = shell.load_installed_module_graph_cached().unwrap().clone();

    let mut requests = shell
        .activate_frontend_module("@mesh/settings", &graph)
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();

    let surface = shell.surfaces.get_mut("@mesh/settings").unwrap();
    surface.width = 420;
    surface.height = 1200;
    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@mesh/settings".into(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.render_components().unwrap();

    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
        .unwrap();
    let frame = runtime
        .component
        .frontend_frame()
        .expect("settings should publish a frontend frame");
    let tree = frame.tree().expect("settings should publish a frame tree");
    let normal_text_nodes = tree
        .nodes()
        .iter()
        .filter(|node| node.tag() == "text" && !node.style().explicit_properties.font_family)
        .map(|node| (node.identity().clone(), node.style().font_family.clone()))
        .collect::<Vec<_>>();
    assert!(
        !normal_text_nodes.is_empty(),
        "settings should contain inherited text nodes to exercise global typography"
    );
    let initial_family = normal_text_nodes[0].1.to_string();
    let selected_family = shell
        .resource_snapshot
        .host_catalog
        .font_families
        .iter()
        .map(|family| family.name.as_str())
        .find(|family| *family != initial_family)
        .expect("host catalog should expose a second font family")
        .to_owned();

    let mut requests = shell
        .apply_request(CoreRequest::SetFontFamily {
            family: selected_family.clone(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.render_components().unwrap();

    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
        .unwrap();
    let frame = runtime
        .component
        .frontend_frame()
        .expect("settings should publish its updated frontend frame");
    let tree = frame
        .tree()
        .expect("settings should publish its updated frame tree");
    let updated_node = tree
        .node(&normal_text_nodes[0].0)
        .expect("the normal text node should survive a font-only update");
    let updated_family = updated_node.style().font_family.to_string();
    assert_eq!(
        updated_family, selected_family,
        "initial={initial_family}, selected={selected_family}"
    );
}

#[test]
fn backend_lifecycle_init_failure_removes_command_handler() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        "init".to_string(),
        "init_failed".to_string(),
        "init boom".to_string(),
    );

    assert!(!shell.service_handlers.contains_key("mesh.audio"));
    assert!(!shell.backend_runtimes.contains_key("mesh.audio"));
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/pipewire-audio")
            .map(|entry| entry.status.as_str()),
        Some("init_failed")
    );
}

#[test]
fn stale_backend_lifecycle_event_does_not_stop_current_provider() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);

    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/old-audio".to_string(),
        "poll".to_string(),
        "failed".to_string(),
        "old provider failed after replacement".to_string(),
    );

    assert!(shell.service_handlers.contains_key("mesh.audio"));
    assert_eq!(
        shell
            .backend_runtimes
            .get("mesh.audio")
            .map(|slot| slot.provider_id.as_str()),
        Some("@mesh/new-audio")
    );
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/old-audio")
            .map(|entry| entry.status.as_str()),
        Some("stopped")
    );
}

#[test]
fn stale_provider_epoch_update_is_rejected_for_same_provider_id() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let old_identity = BackendIdentity::new(3, 1);
    let current_identity = BackendIdentity::new(3, 2);

    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    *old_slot
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = old_identity;
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);

    let (current_slot, _current_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/audio");
    *current_slot
        .identity
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = current_identity;
    shell.replace_backend_runtime("mesh.audio".to_string(), current_slot);

    shell
        .handle_shell_message(
            &mut VecDeque::new(),
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/audio".to_string(),
                identity: current_identity,
                event: service_update(
                    "mesh.audio",
                    "@mesh/audio",
                    serde_json::json!({ "available": true, "percent": 90.0 }),
                ),
            },
        )
        .unwrap();
    shell
        .handle_shell_message(
            &mut VecDeque::new(),
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/audio".to_string(),
                identity: old_identity,
                event: service_update(
                    "mesh.audio",
                    "@mesh/audio",
                    serde_json::json!({ "available": true, "percent": 10.0 }),
                ),
            },
        )
        .unwrap();

    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(90.0)
    );
}

#[test]
fn stale_provider_epoch_restart_deadline_cannot_restart_same_provider() {
    let mut shell = Shell::new();
    shell.activation_generation = 5;
    shell.backend_supervision.insert(
        "mesh.audio".to_string(),
        BackendSupervisionState {
            restart_count: 1,
            restart_pending: true,
            pending_provider_id: Some("@mesh/audio".to_string()),
            pending_identity: BackendIdentity::new(5, 2),
            restart_generation: 7,
            running_since: None,
            quarantined_providers: std::collections::HashSet::new(),
        },
    );

    shell.handle_backend_restart_due_at_identity(
        "mesh.audio",
        "@mesh/audio",
        BackendIdentity::new(5, 1),
        7,
    );

    let state = shell.backend_supervision.get("mesh.audio").unwrap();
    assert!(state.restart_pending);
    assert_eq!(state.pending_provider_id.as_deref(), Some("@mesh/audio"));
    assert_eq!(state.pending_identity, BackendIdentity::new(5, 2));
}

#[test]
fn backend_lifecycle_failed_runtime_does_not_start_fallback_provider() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);

    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        "poll".to_string(),
        "failed".to_string(),
        "poll boom".to_string(),
    );

    assert!(!shell.service_handlers.contains_key("mesh.audio"));
    assert!(
        !shell
            .backend_runtimes
            .values()
            .any(|slot| slot.provider_id == "@mesh/pulseaudio-audio")
    );
    assert_eq!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/pipewire-audio")
            .map(|entry| entry.status.as_str()),
        Some("failed")
    );
}

#[test]
fn debug_snapshot_includes_backend_lifecycle_status() {
    let mut shell = Shell::new();
    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::Running,
        "backend runtime started".to_string(),
    );

    let snapshot = shell.build_debug_snapshot();
    assert!(snapshot.backend_runtimes.iter().any(|entry| {
        entry.interface == "mesh.audio"
            && entry.provider_id == "@mesh/pipewire-audio"
            && entry.status == "running"
    }));
}

#[test]
fn backend_lifecycle_debug_snapshot_includes_failure_counts() {
    let mut shell = Shell::new();
    // Record three poll failures for the same provider.
    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::CallbackFailed,
        "poll failure 1".to_string(),
    );
    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::CallbackFailed,
        "poll failure 2".to_string(),
    );
    shell.record_backend_runtime_status(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        BackendRuntimeStatus::CallbackFailed,
        "poll failure 3".to_string(),
    );

    let snapshot = shell.build_debug_snapshot();
    let entry = snapshot
        .backend_runtimes
        .iter()
        .find(|e| e.interface == "mesh.audio" && e.provider_id == "@mesh/pipewire-audio")
        .expect("backend runtime entry must be present in debug snapshot");

    assert_eq!(
        entry.failure_count, 3,
        "debug snapshot must include cumulative failure count for the provider"
    );
    assert_eq!(entry.status, "callback_failed");
    assert!(
        !entry.provider_id.is_empty(),
        "debug snapshot must include provider identity"
    );
}

#[test]
fn backend_runtime_status_records_provider_identity_for_failures() {
    let mut shell = Shell::new();
    shell.record_backend_runtime_status(
        "mesh.network".to_string(),
        "@mesh/networkmanager-network".to_string(),
        BackendRuntimeStatus::InitFailed,
        "dbus connection refused".to_string(),
    );

    // The runtime status map must record both provider identity and status.
    let entry = shell
        .backend_runtime_status("mesh.network", "@mesh/networkmanager-network")
        .expect("runtime status must be recorded for the failed provider");
    assert_eq!(
        entry.provider_id, "@mesh/networkmanager-network",
        "runtime status must identify the failed provider"
    );
    assert_eq!(
        entry.interface, "mesh.network",
        "runtime status must identify the interface"
    );
    assert_eq!(
        entry.status.as_str(),
        "init_failed",
        "runtime status must record the lifecycle stage"
    );
    assert_eq!(
        entry.failure_count, 1,
        "first failure must set failure_count to 1"
    );
    assert!(
        entry.message.contains("dbus connection refused"),
        "runtime status must preserve the failure message"
    );

    // Additional failure increments the count.
    shell.record_backend_runtime_status(
        "mesh.network".to_string(),
        "@mesh/networkmanager-network".to_string(),
        BackendRuntimeStatus::InitFailed,
        "still failing".to_string(),
    );
    let entry = shell
        .backend_runtime_status("mesh.network", "@mesh/networkmanager-network")
        .unwrap();
    assert_eq!(
        entry.failure_count, 2,
        "repeated failure must increment failure_count"
    );
}

#[test]
fn active_provider_failure_clears_latest_service_state() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);

    // Inject a healthy service state for the active provider.
    let healthy_event = service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 75, "muted": false }),
    );
    shell.record_shell_service_state(&healthy_event);
    {
        let latest = shell.latest_service_state.get("mesh.audio").unwrap();
        assert_eq!(latest.state["available"], true);
    }

    // Provider fails — should replace stale state with unavailable payload.
    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/pipewire-audio".to_string(),
        "poll".to_string(),
        "failed".to_string(),
        "poll boom".to_string(),
    );

    let latest = shell.latest_service_state.get("mesh.audio").unwrap();
    assert_eq!(
        latest.state["available"], false,
        "active provider failure must set available=false in latest_service_state"
    );
    assert_eq!(latest.provider_id, "@mesh/pipewire-audio");
}

#[test]
fn stale_provider_failure_does_not_clear_new_provider_state() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);

    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);

    // New provider emits healthy state.
    let healthy_event = service_update(
        "mesh.audio",
        "@mesh/new-audio",
        serde_json::json!({ "available": true, "percent": 50 }),
    );
    shell.record_shell_service_state(&healthy_event);

    // Old (stale) provider reports failure — must NOT clear new provider's state.
    shell.handle_backend_lifecycle(
        "mesh.audio".to_string(),
        "@mesh/old-audio".to_string(),
        "poll".to_string(),
        "failed".to_string(),
        "old provider late failure".to_string(),
    );

    // New provider's state must remain intact.
    let latest = shell.latest_service_state.get("mesh.audio").unwrap();
    assert_eq!(
        latest.provider_id, "@mesh/new-audio",
        "stale provider failure must not replace new provider state"
    );
    assert_eq!(latest.state["available"], true);
}

#[test]
fn default_identity_lifecycle_message_cannot_stop_a_live_incarnation() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    *slot.identity.write().unwrap() = BackendIdentity::new(shell.activation_generation, 17);
    shell.replace_backend_runtime("mesh.audio".into(), slot);
    shell.handle_backend_lifecycle_at_identity(
        "mesh.audio".into(),
        "@mesh/pipewire-audio".into(),
        BackendIdentity::default(),
        "poll".into(),
        "failed".into(),
        "stale message".into(),
    );
    assert!(shell.backend_runtimes.contains_key("mesh.audio"));
    assert!(
        shell
            .backend_runtime_status("mesh.audio", "@mesh/pipewire-audio")
            .is_none()
    );
}

fn latest_audio_health(shell: &Shell) -> serde_json::Value {
    match &shell.latest_service_health[AUDIO_INTERFACE] {
        ServiceEvent::InterfaceEvent { payload, .. } => payload.clone(),
        other => panic!("unexpected health event {other:?}"),
    }
}

#[test]
fn a_supervised_restart_is_not_attempted_before_its_delay() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, mut rx, _primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    let failed_at = Instant::now();
    fail_active_audio(&mut shell, AUDIO_PRIMARY);
    assert_eq!(latest_audio_health(&shell)["state"], "unavailable");
    assert_eq!(latest_audio_health(&shell)["recoverable"], true);

    let due = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let message = rx.recv().await.expect("the restart wake-up");
                if matches!(message, types::ShellMessage::BackendRestartDue { .. }) {
                    break message;
                }
            }
        })
        .await
        .expect("the restart never came due")
    });
    assert!(
        failed_at.elapsed() >= Duration::from_secs(1),
        "the first restart waits the base delay, not {:?}",
        failed_at.elapsed()
    );
    assert!(!shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE));

    let mut effects = VecDeque::new();
    shell.handle_shell_message(&mut effects, due).unwrap();
    assert_eq!(
        shell.pending_backend_runtimes[AUDIO_INTERFACE].slot.provider_id,
        AUDIO_PRIMARY
    );
}

#[test]
fn a_provider_that_dies_during_a_call_answers_its_caller() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, _rx, _primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    let generation = shell.backend_runtimes[AUDIO_INTERFACE].generation;
    let in_flight = mesh_core_backend::CallId::next();
    let other_interface = mesh_core_backend::CallId::next();
    for (call, interface) in [(in_flight, AUDIO_INTERFACE), (other_interface, "mesh.network")] {
        mesh_core_backend::register_call_for_generation(call, Duration::from_secs(30), generation);
        shell.pending_service_call_routes.insert(
            call.raw(),
            crate::shell::types::ServiceCallRoute {
                interface: interface.into(),
                instance_id: "caller".into(),
                module_id: "@test/caller".into(),
                generation,
            },
        );
    }

    fail_active_audio(&mut shell, AUDIO_PRIMARY);

    assert!(
        !shell.pending_service_call_routes.contains_key(&in_flight.raw()),
        "the caller is not left waiting for a provider that is gone"
    );
    assert!(
        format!("{:?}", shell.diagnostics.snapshot()).contains(&format!(
            "dropped stale_generation result for mesh.audio call {}",
            in_flight.raw()
        )),
        "the call was answered as stale_generation"
    );
    assert!(
        !mesh_core_backend::cancel_call(in_flight),
        "its control entry is released"
    );
    assert!(
        shell.pending_service_call_routes.contains_key(&other_interface.raw()),
        "calls to other interfaces are untouched"
    );
    mesh_core_backend::finish_call(other_interface);

    // Until the restart is ready, a new call is refused at once.
    let response = shell.dispatch_service_command(
        AUDIO_INTERFACE,
        "set_volume",
        &serde_json::json!({}),
        "@test/caller",
        &mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]),
    );
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["status"], "service_unavailable", "{response}");
}

#[test]
fn an_interface_with_every_provider_quarantined_is_not_recoverable() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, mut rx, _primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    for provider in [AUDIO_PRIMARY, AUDIO_FALLBACK] {
        for _ in 0..3 {
            fail_active_audio(&mut shell, provider);
            run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
            assert_eq!(shell.backend_runtimes[AUDIO_INTERFACE].provider_id, provider);
        }
        fail_active_audio(&mut shell, provider);
        assert_eq!(latest_audio_health(&shell)["recoverable"], false);
        run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    }

    assert!(!shell.backend_runtimes.contains_key(AUDIO_INTERFACE));
    assert!(!shell.backend_supervision[AUDIO_INTERFACE].restart_pending);
    let health = latest_audio_health(&shell);
    assert_eq!(health["state"], "unavailable");
    assert_eq!(
        health["recoverable"], false,
        "only a restart or a new selection brings a benched provider back: {health}"
    );
    for provider in [AUDIO_PRIMARY, AUDIO_FALLBACK] {
        let record = shell.module(provider).unwrap().health();
        assert_eq!(record.state, ModuleHealthState::Unavailable);
        assert!(!record.recoverable, "{provider}");
    }
    assert_eq!(
        shell.latest_service_state[AUDIO_INTERFACE].state["available"],
        false
    );
}

#[test]
fn selecting_a_quarantined_provider_again_lifts_its_quarantine() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, mut rx, _primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    for _ in 0..3 {
        fail_active_audio(&mut shell, AUDIO_PRIMARY);
        run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    }
    fail_active_audio(&mut shell, AUDIO_PRIMARY);
    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_FALLBACK
    );
    assert_eq!(latest_audio_health(&shell)["state"], "healthy");
    assert_eq!(latest_audio_health(&shell)["provider_id"], AUDIO_FALLBACK);
    assert_eq!(
        shell.module(AUDIO_PRIMARY).unwrap().state,
        ModuleState::Quarantined
    );

    // The fallback keeps serving through its own failure: automatic recovery
    // never returns to the benched provider.
    fail_active_audio(&mut shell, AUDIO_FALLBACK);
    run_supervised_audio_restart(&mut shell, &runtime, &mut rx);
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_FALLBACK
    );

    // The user selects the repaired provider: it starts beside the fallback
    // and takes over with a clean supervision record.
    let graph_dir = tempfile::tempdir().unwrap();
    let graph_path = graph_dir.path().join("module.json");
    fs::write(
        &graph_path,
        r#"{"name":"@mesh/test-config","version":"0.1.0",
            "mesh":{"schemaVersion":1,"modulesDir":"modules","providers":{}}}"#,
    )
    .unwrap();
    let graph = shell.installed_module_graph.clone().unwrap();
    let provider = graph.active_provider(AUDIO_INTERFACE).cloned().unwrap();
    assert_eq!(provider.module_id, AUDIO_PRIMARY);
    let mut candidate = crate::shell::backend::launch_candidate_for_provider_with_capabilities(
        &graph,
        &shell.modules,
        &shell.settings_store,
        shell.interfaces.snapshot().as_ref(),
        &provider,
        &shell.effective_capabilities,
    )
    .unwrap_or_else(|status| panic!("{}", status.message));
    shell.apply_shell_runtime_settings(&mut candidate);
    let ctx = shell.backend_respawn.clone().unwrap();
    let slot = shell.start_backend_candidate(&ctx.handle, ctx.tx, candidate, ctx.wake);
    shell.stage_backend_runtime_switch(AUDIO_INTERFACE.into(), slot, graph_path);
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_FALLBACK,
        "the fallback serves until the selection is ready"
    );
    let mut effects = VecDeque::new();
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            while shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE) {
                let message = rx.recv().await.expect("backend lifecycle message");
                if !matches!(message, types::ShellMessage::BackendRestartDue { .. }) {
                    shell.handle_shell_message(&mut effects, message).unwrap();
                }
            }
        })
        .await
        .expect("the selected provider did not finish starting");
    });

    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_PRIMARY
    );
    let state = &shell.backend_supervision[AUDIO_INTERFACE];
    assert!(state.quarantined_providers.is_empty());
    assert_eq!(state.restart_count, 0);
    let module = shell.module(AUDIO_PRIMARY).unwrap();
    assert_eq!(module.state, ModuleState::Running);
    assert_eq!(module.health().state, ModuleHealthState::Healthy);
    let health = latest_audio_health(&shell);
    assert_eq!(health["state"], "healthy");
    assert_eq!(health["provider_id"], AUDIO_PRIMARY);
}

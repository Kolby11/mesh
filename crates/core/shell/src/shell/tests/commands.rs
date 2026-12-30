use super::common::*;
use super::*;
use mesh_core_backend::BackendIdentity;

#[test]
fn settings_file_notifications_skip_authoring_graph_loads() {
    let mut shell = Shell::new();
    let before = crate::shell::discovery::AUTHORING_GRAPH_LOADS.with(std::cell::Cell::get);
    let mut pending = VecDeque::new();
    let path = shell.settings_watch.path.clone();
    shell.handle_shell_message(&mut pending, super::types::ShellMessage::FilesystemChanged {
        generation: shell.file_watch_set.generation,
        paths: Some(vec![path]),
    }).unwrap();
    assert_eq!(crate::shell::discovery::AUTHORING_GRAPH_LOADS.with(std::cell::Cell::get), before);
    assert!(pending.is_empty());
}

#[test]
fn profile_file_notification_waits_for_settings_commit_without_graph_load() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&dir.path().join("module.json")).unwrap();
    let mut profile = mesh_core_module::package::ShellProfile::new();
    paths.save("test", &profile).unwrap();
    paths.set_active("test").unwrap();
    let mut shell = Shell::new();
    let path = paths.profile_path("test").unwrap();
    profile.settings.insert("shell".into(), serde_json::json!({"fonts":{"base_size":18}}));
    let profile = paths.save_if_revision("test", &profile, profile.revision).unwrap();
    shell.pending_control_plane_commit = Some(crate::shell::runtime::PendingControlPlaneCommit {
        worker: std::thread::spawn(|| ()),
        theme: None,
        locale: None,
        theme_effect: false,
        locale_effect: false,
        call_ids: Vec::new(),
        preparation_guard: None,
    });
    let before = crate::shell::discovery::AUTHORING_GRAPH_LOADS.with(std::cell::Cell::get);
    let mut pending = VecDeque::new();
    shell.handle_shell_message(&mut pending, super::types::ShellMessage::FilesystemChanged {
        generation: shell.file_watch_set.generation,
        paths: Some(vec![path.clone()]),
    }).unwrap();
    assert!(shell.pending_profile_file_reconciliation);
    assert!(!shell.pending_graph_reconciliation);
    assert!(shell.retry_pending_graph_reconciliation().is_empty());
    shell.pending_control_plane_commit.take().unwrap().worker.join().unwrap();
    shell.active_profile_authoring = Some(("test".into(), serde_json::to_value(&profile).unwrap()));
    assert!(shell.retry_pending_graph_reconciliation().is_empty());
    assert!(!shell.pending_profile_file_reconciliation);
    assert_eq!(crate::shell::discovery::AUTHORING_GRAPH_LOADS.with(std::cell::Cell::get), before);
    let mut external = profile.clone();
    external.settings.insert("shell".into(), serde_json::json!({"fonts":{"base_size":22}}));
    paths.save_if_revision("test", &external, profile.revision).unwrap();
    shell.handle_shell_message(&mut pending, super::types::ShellMessage::FilesystemChanged {
        generation: shell.file_watch_set.generation,
        paths: Some(vec![path]),
    }).unwrap();
    assert_eq!(crate::shell::discovery::AUTHORING_GRAPH_LOADS.with(std::cell::Cell::get), before + 1);
}

#[test]
#[ignore = "release profile of settings notifications versus broad graph reads"]
fn settings_file_notification_profile() {
    let mut shell = Shell::new();
    let graph = shell.load_installed_module_graph_candidate().unwrap();
    let modules = graph.modules().len();
    shell.installed_module_graph = Some(graph);
    let path = shell.settings_watch.path.clone();
    for _ in 0..6 {
        let started = std::time::Instant::now();
        std::hint::black_box(shell.load_installed_module_graph_candidate().unwrap());
        let baseline = started.elapsed();
        let started = std::time::Instant::now();
        shell.handle_shell_message(&mut VecDeque::new(), super::types::ShellMessage::FilesystemChanged {
            generation: shell.file_watch_set.generation,
            paths: Some(vec![path.clone()]),
        }).unwrap();
        eprintln!("settings notification {modules} modules: graph read {:.3}ms; routed {:.3}ms", baseline.as_secs_f64() * 1000.0, started.elapsed().as_secs_f64() * 1000.0);
    }
}

#[test]
fn a_core_debug_provider_command_is_applied_by_the_generic_dispatcher() {
    let mut shell = Shell::new();
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.debug.control"]);

    let result = shell.dispatch_service_command(
        "mesh.debug",
        "toggle_profiling",
        &serde_json::json!({}),
        "@mesh/debug-inspector",
        &capabilities,
    );

    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(result["status"], serde_json::json!("applied"));
    assert!(shell.debug.profiling_enabled);
}

#[test]
fn set_muted_command_broadcasts_bound_audio_state_until_backend_confirms() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .interfaces
        .register_contract(test_contract("mesh.audio"));
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    let events = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(events.clone())));
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]);

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": true }),
        ))
        .unwrap();
    events.lock().unwrap().clear();

    let result = shell.dispatch_service_command(
        "mesh.audio",
        "set_muted",
        &serde_json::json!({ "device_id": "default", "muted": false }),
        "@mesh/audio-popover",
        &capabilities,
    );

    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(result["state_bound"], serde_json::json!(true));
    assert_eq!(rx.try_recv().unwrap().command, "set_muted");
    assert_eq!(
        events.lock().unwrap().last().and_then(|event| match event {
            ServiceEvent::Updated { payload, .. } => payload.get("muted").cloned(),
            ServiceEvent::InterfaceEvent { .. } => None,
        }),
        Some(serde_json::json!(false)),
        "bound set_muted(false) should update frontend consumers immediately"
    );

    let delivered_events = events.lock().unwrap().len();
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/stale-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": false }),
        ))
        .unwrap();
    assert_eq!(
        events.lock().unwrap().len(),
        delivered_events,
        "inactive providers must not deliver audio state while set_muted is pending"
    );
    assert_eq!(
        shell
            .pending_bound_service_state
            .get(&("mesh.audio".to_string(), "muted".to_string()))
            .map(|pending| pending.optimistic.clone()),
        Some(serde_json::json!(false)),
        "inactive provider updates must not clear pending mute state"
    );

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": true }),
        ))
        .unwrap();
    assert_eq!(
        events.lock().unwrap().last().and_then(|event| match event {
            ServiceEvent::Updated { payload, .. } => payload.get("muted").cloned(),
            ServiceEvent::InterfaceEvent { .. } => None,
        }),
        Some(serde_json::json!(false)),
        "stale backend muted=true must not flip UI while set_muted(false) is pending"
    );

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": false }),
        ))
        .unwrap();
    assert_eq!(
        shell
            .pending_bound_service_state
            .get(&("mesh.audio".to_string(), "muted".to_string())),
        None,
        "matching backend confirmation should clear pending mute state"
    );
}

#[test]
fn set_volume_updates_canonical_audio_percent_until_backend_confirms() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let mut contract = test_contract("mesh.audio");
    contract.methods[0].args = vec![
        InterfaceArgument {
            name: "device_id".to_string(),
            arg_type: "string".to_string(),
        },
        InterfaceArgument {
            name: "percent".to_string(),
            arg_type: "float".to_string(),
        },
    ];
    contract.methods[0].state_binding = Some(mesh_core_service::StateBinding {
        field: "percent".to_string(),
        from_arg: Some("percent".to_string()),
        toggle: false,
    });
    shell.interfaces.register_contract(contract);
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    let settings_state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let navigation_state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    for (id, state) in [
        ("@mesh/settings", Arc::clone(&settings_state)),
        ("@mesh/navigation-bar", Arc::clone(&navigation_state)),
    ] {
        shell.register_component(Box::new(IndexedRecordingComponent::new(
            id,
            Arc::new(Mutex::new(Some(ServiceObservationSummary {
                update_services: vec!["audio".to_string()],
                cached_update_services: Vec::new(),
                interface_events: Vec::new(),
                ..Default::default()
            }))),
            state,
        )));
    }
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]);

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": false }),
        ))
        .unwrap();
    settings_state.lock().unwrap().handled.clear();
    navigation_state.lock().unwrap().handled.clear();

    let result = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({ "device_id": "default", "percent": 73 }),
        "@mesh/settings",
        &capabilities,
    );

    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(result["state_bound"], serde_json::json!(true));
    assert_eq!(rx.try_recv().unwrap().command, "set_volume");
    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(73),
        "the shell-owned audio state should change as soon as any surface dispatches set_volume"
    );
    for state in [&settings_state, &navigation_state] {
        assert_eq!(
            state
                .lock()
                .unwrap()
                .handled
                .last()
                .and_then(|event| match event {
                    ServiceEvent::Updated { payload, .. } => payload.get("percent").cloned(),
                    ServiceEvent::InterfaceEvent { .. } => None,
                }),
            Some(serde_json::json!(73)),
            "settings and navigation should receive the shared bound percent"
        );
    }

    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/pipewire-audio".to_string(),
                identity: BackendIdentity::default(),
                event: service_update(
                    "mesh.audio",
                    "@mesh/pipewire-audio",
                    serde_json::json!({ "available": true, "percent": 42.0, "muted": false }),
                ),
            },
        )
        .unwrap();
    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(73),
        "a stale provider snapshot must not roll back the shared value"
    );

    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/pipewire-audio".to_string(),
                identity: BackendIdentity::default(),
                event: service_update(
                    "mesh.audio",
                    "@mesh/pipewire-audio",
                    serde_json::json!({ "available": true, "percent": 73.0, "muted": false }),
                ),
            },
        )
        .unwrap();
    assert!(
        !shell
            .pending_bound_service_state
            .contains_key(&("mesh.audio".to_string(), "percent".to_string())),
        "matching provider state should confirm and clear the bound value"
    );
}

#[test]
fn hidden_volume_osd_receives_bound_writes_and_rollback() {
    let _lock = settings_env_lock();
    let runtime = Runtime::new().unwrap();
    const OSD: &str = "@mesh/level-osd";
    for rollback in [false, true] {
        let mut shell = Shell::new();
        shell.presentation_engine =
            mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
        shell.discover_modules();
        shell.resolve_modules().unwrap();
        let graph = shell.load_installed_module_graph_cached().unwrap().clone();
        let provider = "@mesh/pipewire-audio";
        let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", provider);
        shell.replace_backend_runtime("mesh.audio".into(), slot);
        let audio = |muted| {
            service_update(
                "mesh.audio",
                provider,
                serde_json::json!({
                    "available":true, "muted":muted, "percent":42.0
                }),
            )
        };
        let set_mute = |shell: &mut Shell| {
            let result = shell.dispatch_service_command(
                "mesh.audio",
                "set_muted",
                &serde_json::json!({"device_id":"default","muted":true}),
                "@mesh/settings",
                &mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]),
            );
            assert_eq!(result["state_bound"], true, "{result}");
        };
        shell.broadcast_service_event(audio(false)).unwrap();
        if rollback {
            set_mute(&mut shell);
        }
        let mut requests = shell.activate_frontend_module(OSD, &graph).unwrap();
        shell.drain_requests(&mut requests).unwrap();
        // Activation replays cached state. Settle the initial observation while hidden
        // so the next change, in either direction, triggers the real OSD effect.
        let mut requests = shell.deliver_service_event(&audio(rollback)).unwrap();
        shell.drain_requests(&mut requests).unwrap();
        assert!(!shell.core.surfaces[OSD].visible);
        if rollback {
            shell.settle_bound_service_state(rx.try_recv().unwrap().call_id, "failed");
        } else {
            set_mute(&mut shell);
        }
        shell.process_effects();
        assert!(shell.core.surfaces[OSD].visible, "rollback={rollback}");
        assert!(
            shell
                .broadcast_service_event(audio(!rollback))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn failed_bound_write_rolls_back_and_older_failure_cannot_override_newer_write() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let mut contract = test_contract("mesh.audio");
    contract.methods[0].args = vec![InterfaceArgument {
        name: "percent".to_string(),
        arg_type: "float".to_string(),
    }];
    contract.methods[0].state_binding = Some(mesh_core_service::StateBinding {
        field: "percent".to_string(),
        from_arg: Some("percent".to_string()),
        toggle: false,
    });
    shell.interfaces.register_contract(contract);
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": false }),
        ))
        .unwrap();
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]);

    let first = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({ "percent": 60 }),
        "@mesh/settings",
        &capabilities,
    );
    let first_command = rx.try_recv().unwrap();
    assert_eq!(first["ok"], serde_json::json!(true));

    let second = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({ "percent": 73 }),
        "@mesh/settings",
        &capabilities,
    );
    let second_command = rx.try_recv().unwrap();
    assert_eq!(second["ok"], serde_json::json!(true));
    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(73)
    );

    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::BackendCommandResult {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/pipewire-audio".to_string(),
                identity: BackendIdentity::default(),
                generation: 0,
                call_id: first_command.call_id,
                command: "set_volume".to_string(),
                result: serde_json::json!({
                    "ok": false,
                    "status": "failed",
                    "error": "rejected",
                }),
                outcome: mesh_core_backend::BackendCommandOutcome::Failed,
            },
        )
        .unwrap();
    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(73),
        "an older failure must not roll back a newer optimistic write"
    );

    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::BackendCommandResult {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/pipewire-audio".to_string(),
                identity: BackendIdentity::default(),
                generation: 0,
                call_id: second_command.call_id,
                command: "set_volume".to_string(),
                // A malformed provider result is converted into a typed
                // invocation failure by the shell. It must unwind the same
                // optimistic transaction chain as an ordinary rejection.
                result: serde_json::Value::Null,
                outcome: mesh_core_backend::BackendCommandOutcome::Failed,
            },
        )
        .unwrap();
    assert_eq!(
        shell.latest_service_state["mesh.audio"].state["percent"],
        serde_json::json!(42.0),
        "when both writes fail, rollback must reach the last provider value"
    );
    assert!(
        !shell
            .pending_bound_service_state
            .contains_key(&("mesh.audio".to_string(), "percent".to_string()))
    );
    assert!(shell.bound_service_state_transactions.is_empty());
}

#[test]
fn command_state_binding_updates_non_audio_service() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let interface = "mesh.lighting";
    let provider = "@mesh/test-lighting";
    let mut contract = test_contract(interface);
    contract.state_fields[2].name = "enabled".to_string();
    contract.methods[1].name = "set_enabled".to_string();
    contract.methods[1].args[1].name = "enabled".to_string();
    contract.methods[1].state_binding = Some(mesh_core_service::StateBinding {
        field: "enabled".to_string(),
        from_arg: Some("enabled".to_string()),
        toggle: false,
    });
    shell.interfaces.register_contract(contract);
    register_test_provider(&shell.interfaces, interface, provider);
    let (slot, mut rx) = backend_runtime_slot(&runtime, interface, provider);
    shell.replace_backend_runtime(interface.to_string(), slot);
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.lighting.control"]);

    shell
        .broadcast_service_event(service_update(
            interface,
            provider,
            serde_json::json!({ "available": true, "percent": 0.0, "enabled": false }),
        ))
        .unwrap();
    let result = shell.dispatch_service_command(
        interface,
        "set_enabled",
        &serde_json::json!({ "device_id": "desk", "enabled": true }),
        "@mesh/lighting-controls",
        &capabilities,
    );

    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(result["state_bound"], serde_json::json!(true));
    assert_eq!(rx.try_recv().unwrap().command, "set_enabled");
    assert_eq!(
        shell.latest_service_state[interface].state["enabled"],
        serde_json::json!(true)
    );

    shell
        .broadcast_service_event(service_update(
            interface,
            provider,
            serde_json::json!({ "available": true, "percent": 0.0, "enabled": false }),
        ))
        .unwrap();
    assert_eq!(
        shell.latest_service_state[interface].state["enabled"],
        serde_json::json!(true),
        "a stale provider update must retain the generic state binding"
    );

    shell
        .broadcast_service_event(service_update(
            interface,
            provider,
            serde_json::json!({ "available": true, "percent": 0.0, "enabled": true }),
        ))
        .unwrap();
    assert!(
        !shell
            .pending_bound_service_state
            .contains_key(&(interface.to_string(), "enabled".to_string())),
        "matching provider confirmation must clear the generic state binding"
    );
}

/// A shell-provided interface has no backend command queue, so the dispatcher
/// must answer it directly. Before core interfaces were routed, this returned
/// `service_unavailable` because `service_handlers` only knows Luau backends.
/// It later returned `capability_denied` for every caller, because the
/// contract-authorized path asked for a bare `theme.control` grant that no
/// manifest, capability registry entry, or spec line has ever used.
#[test]
fn a_core_provided_command_is_applied_by_the_shell_itself() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    std::fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #FFF; }",
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "mesh-default-light",
        "theme.css",
    ));
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.theme.control"]);
    let before = shell.theme.active().id.clone();

    let result = shell.dispatch_service_command(
        "mesh.theme",
        "set_theme",
        &serde_json::json!({ "theme_id": "@mesh/test-theme:mesh-default-light" }),
        "@mesh/any-module-at-all",
        &capabilities,
    );

    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(result["status"], serde_json::json!("applied"));
    assert_eq!(
        shell.theme.active().id,
        "@mesh/test-theme:mesh-default-light"
    );
    assert_ne!(
        shell.theme.active().id,
        before,
        "the command must change real shell state, not just report success"
    );
}

#[test]
fn coalescable_service_commands_use_a_backend_cost_budget() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let mut contract = test_contract("mesh.audio");
    contract.methods[0].coalesce = true.into();
    shell.interfaces.register_contract(contract);
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]);

    let first = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({ "percent": 40 }),
        "@mesh/navigation-bar",
        &capabilities,
    );
    assert_eq!(first["ok"], serde_json::json!(true));
    let first_command = rx.try_recv().unwrap();
    assert_eq!(first_command.payload["percent"], serde_json::json!(40));
    assert_eq!(
        first_command.call_id.raw(),
        first["call_id"].as_u64().expect("first call id")
    );

    let second = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({ "percent": 75 }),
        "@mesh/navigation-bar",
        &capabilities,
    );
    assert_eq!(second["throttled"], serde_json::json!(true));
    assert!(rx.try_recv().is_err());

    std::thread::sleep(std::time::Duration::from_millis(110));
    shell.flush_throttled_commands();
    let second_command = rx.try_recv().unwrap();
    assert_eq!(second_command.payload["percent"], serde_json::json!(75));
    assert_eq!(
        second_command.call_id.raw(),
        second["call_id"].as_u64().expect("second call id")
    );
    assert_ne!(first_command.call_id, second_command.call_id);
}

/// A slider drag sends one write per pointer step; inside the throttle window
/// each step supersedes the parked one. Observers must see every step once,
/// in order, and never the older value the parked write replaced.
#[test]
fn throttled_drag_publishes_each_step_once_and_rolls_back_past_superseded_writes() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("modules/interfaces/audio/module.json")).unwrap(),
    )
    .unwrap();
    shell.interfaces.register_contract(
        mesh_core_service::contract::parse_interface_contract(
            "mesh.audio",
            "1.0",
            &manifest["mesh"]["interface"]["contract"],
        )
        .unwrap(),
    );
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0, "muted": false }),
        ))
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(events.clone())));
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]);
    let seen = |events: &Arc<Mutex<Vec<ServiceEvent>>>| -> Vec<f64> {
        events
            .lock()
            .unwrap()
            .drain(..)
            .filter_map(|event| match event {
                ServiceEvent::Updated { payload, .. } => payload["percent"].as_f64(),
                ServiceEvent::InterfaceEvent { .. } => None,
            })
            .collect()
    };

    for percent in [50, 55, 60, 65] {
        let response = shell.dispatch_service_command(
            "mesh.audio",
            "set_volume",
            &serde_json::json!({ "device_id": "default", "percent": percent }),
            "@mesh/settings",
            &capabilities,
        );
        assert_eq!(response["state_bound"], true, "{response}");
    }
    assert_eq!(seen(&events), [50.0, 55.0, 60.0, 65.0]);
    let leading = rx.try_recv().unwrap();
    assert_eq!(leading.payload["percent"], 50);

    std::thread::sleep(std::time::Duration::from_millis(110));
    shell.flush_throttled_commands();
    let trailing = rx.try_recv().unwrap();
    assert_eq!(trailing.payload["percent"], 65);
    assert!(rx.try_recv().is_err());

    shell.settle_bound_service_state(trailing.call_id, "failed");
    assert_eq!(
        seen(&events),
        [50.0],
        "a failed trailing write falls back to the last write that reached the provider"
    );
    shell.settle_bound_service_state(leading.call_id, "completed");
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 50.0, "muted": false }),
        ))
        .unwrap();
    assert!(shell.pending_bound_service_state.is_empty());
    assert!(shell.bound_service_state_transactions.is_empty());
}

/// A shell with an 'audio' provider whose volume write of 53 is in flight.
fn shell_with_volume_write_in_flight(
    runtime: &Runtime,
) -> (
    Shell,
    mesh_core_backend::CallId,
    tokio::sync::mpsc::Receiver<ServiceCommandMsg>,
) {
    shell_with_volume_write(runtime, serde_json::json!(53))
}

/// A shell with an 'audio' provider, whose `percent` is declared as 0 to 100,
/// and a write of `percent` in flight.
fn shell_with_volume_write(
    runtime: &Runtime,
    percent: serde_json::Value,
) -> (
    Shell,
    mesh_core_backend::CallId,
    tokio::sync::mpsc::Receiver<ServiceCommandMsg>,
) {
    let mut shell = Shell::new();
    let mut contract = test_contract("mesh.audio");
    let field = contract
        .state_fields
        .iter_mut()
        .find(|field| field.name == "percent")
        .unwrap();
    field.minimum = Some(0.into());
    field.maximum = Some(100.into());
    contract.methods[0].args = [("device_id", "string"), ("percent", "float")]
        .map(|(name, arg_type)| mesh_core_service::InterfaceArgument {
            name: name.into(),
            arg_type: arg_type.into(),
        })
        .into();
    contract.methods[0].coalesce = mesh_core_service::CommandCoalescing::Latest {
        key: vec!["device_id".into()],
    };
    contract.methods[0].state_binding = Some(mesh_core_service::StateBinding {
        field: "percent".into(),
        from_arg: Some("percent".into()),
        toggle: false,
    });
    shell.interfaces.register_contract(contract);
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    report_volume(&mut shell, 40.0);
    let response = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({ "device_id": "default", "percent": percent }),
        "@mesh/settings",
        &mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]),
    );
    assert_eq!(response["state_bound"], true, "{response}");
    let call_id = rx.try_recv().unwrap().call_id;
    (shell, call_id, rx)
}

#[test]
fn a_bound_write_outside_the_field_range_shows_the_clamped_value() {
    let runtime = Runtime::new().unwrap();
    let (mut shell, _call_id, _commands) = shell_with_volume_write(&runtime, serde_json::json!(250));
    assert_eq!(
        shown_volume(&shell),
        Some(100.0),
        "observers never see a value the contract rules out"
    );

    report_volume(&mut shell, 100.0);
    assert_eq!(shown_volume(&shell), Some(100.0));
    assert!(
        shell.pending_bound_service_state.is_empty(),
        "the provider's clamped value confirms the write"
    );
}

#[test]
fn a_snapshot_that_is_not_an_object_is_refused_while_a_bound_write_is_in_flight() {
    let runtime = Runtime::new().unwrap();
    let (mut shell, _call_id, _commands) = shell_with_volume_write_in_flight(&runtime);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!([40, false]),
        ))
        .unwrap();

    assert_eq!(shown_volume(&shell), Some(53.0));
    assert!(shell.diagnostics.snapshot().iter().any(|entry| {
        entry.module_id == "@mesh/pipewire-audio"
            && entry.health.to_string().contains("service_contract_warning")
    }));
}

fn report_volume(shell: &mut Shell, percent: f64) {
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": percent, "muted": false }),
        ))
        .unwrap();
}

fn shown_volume(shell: &Shell) -> Option<f64> {
    shell.latest_service_state["mesh.audio"].state["percent"].as_f64()
}

#[test]
fn a_completed_write_yields_to_the_value_the_provider_reports_next() {
    let runtime = Runtime::new().unwrap();
    let (mut shell, call_id, _commands) = shell_with_volume_write_in_flight(&runtime);
    report_volume(&mut shell, 40.0);
    shell.settle_bound_service_state(call_id, "completed");
    assert_eq!(
        shown_volume(&shell),
        Some(53.0),
        "a snapshot from before the write does not flash the old value"
    );

    report_volume(&mut shell, 55.0);
    assert_eq!(shown_volume(&shell), Some(55.0));
    report_volume(&mut shell, 20.0);
    assert_eq!(shown_volume(&shell), Some(20.0), "later changes are not masked");
    assert!(shell.pending_bound_service_state.is_empty());
    assert!(shell.bound_service_state_transactions.is_empty());
}

#[test]
fn a_completed_write_yields_to_the_value_the_provider_reported_during_the_call() {
    let runtime = Runtime::new().unwrap();
    let (mut shell, call_id, _commands) = shell_with_volume_write_in_flight(&runtime);
    report_volume(&mut shell, 55.0);
    assert_eq!(shown_volume(&shell), Some(53.0));

    shell.settle_bound_service_state(call_id, "completed");
    assert_eq!(shown_volume(&shell), Some(55.0));
    assert!(shell.pending_bound_service_state.is_empty());
    assert!(shell.bound_service_state_transactions.is_empty());
}

/// The throttle window can end before the turn that flushes it, so the next
/// call may find an earlier one still parked.
#[test]
fn a_parked_call_is_answered_when_a_later_call_is_sent_before_the_flush() {
    let runtime = Runtime::new().unwrap();
    for provider_accepts in [true, false] {
        let (mut shell, first, mut commands) = shell_with_volume_write_in_flight(&runtime);
        if !provider_accepts {
            commands.close();
        }
        let set_volume = |shell: &mut Shell, percent: u32| {
            shell.dispatch_service_command(
                "mesh.audio",
                "set_volume",
                &serde_json::json!({ "device_id": "default", "percent": percent }),
                "@mesh/settings",
                &mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]),
            )
        };
        let response = set_volume(&mut shell, 60);
        assert_eq!(response["throttled"], true, "{response}");
        let parked = response["call_id"].as_u64().unwrap();
        shell.pending_service_call_routes.insert(
            parked,
            crate::shell::types::ServiceCallRoute {
                interface: "mesh.audio".into(),
                instance_id: "caller".into(),
                module_id: "@mesh/settings".into(),
                generation: 0,
            },
        );

        std::thread::sleep(std::time::Duration::from_millis(110));
        set_volume(&mut shell, 70);

        assert!(!shell.pending_service_call_routes.contains_key(&parked));
        assert_eq!(
            shown_volume(&shell),
            Some(if provider_accepts { 70.0 } else { 53.0 }),
            "a parked write that never reached the provider is not shown"
        );
        assert_ne!(first.raw(), parked);
    }
}

fn packages_call(command: &str, payload: serde_json::Value, call_id: u64) -> CoreRequest {
    CoreRequest::ServiceCall {
        interface: "mesh.packages".into(),
        command: command.into(),
        payload,
        call_id,
        source_instance_id: "caller".into(),
        source_module_id: "@mesh/settings".into(),
        source_capabilities: mesh_core_capability::CapabilitySet::from_ids([
            "service.packages.control",
        ]),
    }
}

/// A result for an unmounted caller is reported with its status, which shows
/// here how the call was answered.
#[test]
fn refused_package_changes_answer_their_call_as_failed() {
    for (command, payload) in [
        (
            "set_module_enabled",
            serde_json::json!({ "module_id": "@mesh/settings", "enabled": false }),
        ),
        (
            "set_provider",
            serde_json::json!({ "interface": "mesh.audio", "provider_id": "@test/none" }),
        ),
    ] {
        let mut shell = Shell::new();
        let mut requests = VecDeque::from([packages_call(command, payload, 41)]);
        shell.drain_requests(&mut requests).unwrap();

        assert!(!shell.pending_service_call_routes.contains_key(&41));
        assert!(
            format!("{:?}", shell.diagnostics.snapshot())
                .contains("dropped failed result for mesh.packages call 41"),
            "{command} was answered as applied"
        );
    }
}

#[test]
fn command_throttle_uses_contract_keys_for_arbitrary_targets() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let mut contract = test_contract("mesh.audio");
    contract.methods[0].args = vec![mesh_core_service::InterfaceArgument {
        name: "channel".into(),
        arg_type: "string".into(),
    }];
    contract.methods[0].coalesce = mesh_core_service::CommandCoalescing::Latest {
        key: vec!["channel".into()],
    };
    shell.interfaces.register_contract(contract);
    register_test_provider(&shell.interfaces, "mesh.audio", "@mesh/pipewire-audio");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".into(), slot);
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.audio.control"]);
    for channel in ["a", "b"] {
        let response = shell.dispatch_service_command(
            "mesh.audio",
            "set_volume",
            &serde_json::json!({"channel":channel}),
            "@mesh/navigation-bar",
            &capabilities,
        );
        assert_eq!(response["ok"], true);
        assert_ne!(response["throttled"], true);
        assert_eq!(rx.try_recv().unwrap().payload["channel"], channel);
    }
    let response = shell.dispatch_service_command(
        "mesh.audio",
        "set_volume",
        &serde_json::json!({"channel":"a"}),
        "@mesh/navigation-bar",
        &capabilities,
    );
    assert_eq!(response["throttled"], true);
    assert!(rx.try_recv().is_err());
    assert_eq!(shell.command_throttle.len(), 2);
}

/// The capability is the whole gate. No module id is consulted, so a
/// third-party settings frontend has exactly the same reach as `@mesh/settings`.
#[test]
fn a_core_provided_command_without_its_capability_is_denied() {
    let mut shell = Shell::new();
    let before = shell.theme.active().id.clone();

    let result = shell.dispatch_service_command(
        "mesh.theme",
        "set_theme",
        &serde_json::json!({ "theme_id": "mesh-default-light" }),
        "@mesh/settings",
        &mesh_core_capability::CapabilitySet::default(),
    );

    assert_eq!(result["ok"], serde_json::json!(false));
    assert_eq!(result["error"], serde_json::json!("capability_denied"));
    assert_eq!(
        shell.theme.active().id,
        before,
        "a denied command must not change shell state"
    );
}

/// Package management is authorized at dispatch by its contract; neither a
/// module id nor an unrelated grant reaches it.
#[test]
fn package_commands_without_their_capability_are_denied_at_dispatch() {
    let mut shell = Shell::new();
    for (command, payload, module_id) in [
        (
            "set_provider",
            serde_json::json!({ "interface": "mesh.audio", "provider_id": "@mesh/pulseaudio-audio" }),
            "@mesh/navigation-bar",
        ),
        (
            "set_module_enabled",
            serde_json::json!({ "module_id": "@mesh/audio-popover", "enabled": false }),
            "@mesh/settings",
        ),
    ] {
        let result = shell.dispatch_service_command(
            "mesh.packages",
            command,
            &payload,
            module_id,
            &mesh_core_capability::CapabilitySet::from_ids(["service.apps.launch"]),
        );
        assert_eq!(result["error"], serde_json::json!("capability_denied"), "{command}");
    }
}

/// Argument extraction is strict: a payload that does not match the declared
/// contract is an unsupported command, not a command applied with a default.
#[test]
fn a_core_provided_command_with_a_malformed_payload_changes_nothing() {
    let mut shell = Shell::new();
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.theme.control"]);
    let before = shell.theme.active().id.clone();

    let result = shell.dispatch_service_command(
        "mesh.theme",
        "set_theme",
        &serde_json::json!({ "theme_id": "   " }),
        "@mesh/settings",
        &capabilities,
    );

    assert_eq!(result["ok"], serde_json::json!(false));
    assert_eq!(shell.theme.active().id, before);
}

#[test]
fn file_watcher_stopped_message_clears_active_flag_and_forces_immediate_reload_checks() {
    let mut shell = Shell::new();
    shell.file_watcher_active = true;
    let far_future = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    shell.next_theme_reload_check = far_future;
    shell.next_shell_settings_reload_check = far_future;
    shell.next_frontend_reload_check = far_future;

    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::FileWatcherStopped { generation: 0 },
        )
        .unwrap();

    assert!(
        !shell.file_watcher_active,
        "a dead watch thread must not be trusted to keep reporting changes"
    );
    let now = std::time::Instant::now();
    assert!(shell.next_theme_reload_check <= now);
    assert!(shell.next_shell_settings_reload_check <= now);
    assert!(shell.next_frontend_reload_check <= now);
}

#[test]
fn file_watcher_stopped_message_is_a_noop_when_the_watcher_was_never_active() {
    let mut shell = Shell::new();
    assert!(!shell.file_watcher_active);
    let far_future = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    shell.next_theme_reload_check = far_future;

    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::FileWatcherStopped { generation: 0 },
        )
        .unwrap();

    assert_eq!(
        shell.next_theme_reload_check, far_future,
        "an already-inactive watcher must not disturb existing poll scheduling"
    );
}

#[test]
fn retired_file_watch_generation_schedules_a_fresh_reload() {
    let mut shell = Shell::new();
    shell.file_watch_set = crate::shell::file_watch::WatchSet::new(2, Vec::new());
    let far_future = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    shell.next_theme_reload_check = far_future;
    shell.next_shell_settings_reload_check = far_future;
    shell.next_frontend_reload_check = far_future;

    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::FilesystemChanged { generation: 1, paths: None },
        )
        .unwrap();

    assert!(shell.next_theme_reload_check < far_future);
    assert!(shell.next_shell_settings_reload_check < far_future);
    assert!(shell.next_frontend_reload_check < far_future);
    assert!(pending.is_empty());
}

#[test]
fn file_watcher_status_is_generation_scoped() {
    let mut shell = Shell::new();
    shell.file_watch_set = crate::shell::file_watch::WatchSet::new(2, Vec::new());
    shell.file_watcher_active = true;

    let mut pending = VecDeque::new();
    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::FileWatcherStatus {
                generation: 1,
                active: false,
                watched_paths: 0,
            },
        )
        .unwrap();
    assert!(shell.file_watcher_active);

    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::FileWatcherStatus {
                generation: 2,
                active: false,
                watched_paths: 0,
            },
        )
        .unwrap();
    assert!(!shell.file_watcher_active);
}

#[test]
fn media_seek_does_not_mask_live_position_or_track_changes() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("modules/interfaces/media/module.json")).unwrap(),
    )
    .unwrap();
    shell.interfaces.register_contract(
        mesh_core_service::contract::parse_interface_contract(
            "mesh.media",
            "1.0",
            &manifest["mesh"]["interface"]["contract"],
        )
        .unwrap(),
    );
    register_test_provider(&shell.interfaces, "mesh.media", "@mesh/mpris-media");
    let (slot, mut rx) = backend_runtime_slot(&runtime, "mesh.media", "@mesh/mpris-media");
    shell.replace_backend_runtime("mesh.media".into(), slot);
    let mut state = serde_json::json!({"available":true,"playback_state":"playing","player":"test",
        "title":"First","artist":"Artist","album":"Album","art_path":"",
        "position":42.0,"length":200.0,"updated_at":100.0});
    shell
        .broadcast_service_event(service_update(
            "mesh.media",
            "@mesh/mpris-media",
            state.clone(),
        ))
        .unwrap();
    let result = shell.dispatch_service_command(
        "mesh.media",
        "seek",
        &serde_json::json!({"position":0.0}),
        "@mesh/glass-widgets",
        &mesh_core_capability::CapabilitySet::from_ids(["service.media.control"]),
    );
    assert_eq!(result["ok"], true);
    let command = rx.try_recv().unwrap();
    shell.settle_bound_service_state(command.call_id, "completed");
    for (position, title) in [
        (0.125, "First"),
        (1.5, "First"),
        (0.0, "Second"),
        (2.25, "Second"),
    ] {
        state["position"] = serde_json::json!(position);
        state["title"] = serde_json::json!(title);
        state["updated_at"] = serde_json::json!(101.0 + position);
        shell
            .broadcast_service_event(service_update(
                "mesh.media",
                "@mesh/mpris-media",
                state.clone(),
            ))
            .unwrap();
        assert_eq!(
            shell.latest_service_state["mesh.media"].state["title"],
            title
        );
        assert_eq!(
            shell.latest_service_state["mesh.media"].state["position"], position,
            "a completed seek must not replace the player's newer position with its requested value"
        );
    }
    assert!(shell.pending_bound_service_state.is_empty());
}

use super::backend_lifecycle::{AUDIO_INTERFACE, AUDIO_PRIMARY, supervised_audio_shell};
use super::common::*;
use super::*;
use crate::shell::module_health::{DEGRADED_RECHECK, UNAVAILABLE_RECHECK};
use mesh_core_diagnostics::DIAGNOSTICS_INTERFACE;
use mesh_core_module::manifest::BinaryDependency;
use mesh_core_module::{ModuleHealthRecord, ModuleHealthState, module_health_revision};
use mesh_core_scripting::HEALTH_REPORT_EVENT;

fn published(shell: &mut Shell) -> serde_json::Value {
    let requests = shell.sync_diagnostics_service_state().unwrap();
    shell.enqueue_effects(requests);
    shell
        .latest_service_state
        .get(DIAGNOSTICS_INTERFACE)
        .map(|latest| (*latest.state).clone())
        .expect("mesh.diagnostics state was published")
}

/// The audio provider's record and the audio interface's, when listed. The
/// test graph's other modules may be unhealthy on the machine running it.
fn audio_health(state: &serde_json::Value) -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    let find = |list: &str, key: &str, value: &str| {
        state[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record[key] == value)
            .cloned()
    };
    (
        find("modules", "module_id", AUDIO_PRIMARY),
        find("interfaces", "interface", AUDIO_INTERFACE),
    )
}

fn report(shell: &mut Shell, identity: mesh_core_backend::BackendIdentity, body: serde_json::Value) {
    let mut payload = serde_json::json!({
        "module_id": AUDIO_PRIMARY,
        "reason": null,
        "fix_suggestion": null,
        "degraded_features": [],
        "recoverable": true,
    });
    payload
        .as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    shell
        .broadcast_backend_interface_event_at_identity(
            AUDIO_INTERFACE.into(),
            AUDIO_PRIMARY.into(),
            identity,
            HEALTH_REPORT_EVENT.into(),
            payload,
            0,
        )
        .unwrap();
}

fn mark_running(shell: &mut Shell) {
    shell.record_backend_runtime_status(
        AUDIO_INTERFACE.into(),
        AUDIO_PRIMARY.into(),
        BackendRuntimeStatus::Running,
        "backend runtime ready".into(),
    );
}

fn events_named(events: &Arc<Mutex<Vec<ServiceEvent>>>, wanted: &str) -> Vec<serde_json::Value> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            ServiceEvent::InterfaceEvent { name, payload, .. } if name == wanted => {
                Some(payload.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_worst_layer_wins_and_dependencies_break_ties() {
    let (_dir, mut module) = module_instance("@test/provider", None);
    module.set_reported_health(Some(ModuleHealthRecord::degraded("no seek")));
    assert_eq!(module.health().reason.as_deref(), Some("no seek"));

    module.mark_degraded("a callback failed");
    assert_eq!(module.health().reason.as_deref(), Some("a callback failed"));

    module.set_static_health(ModuleHealthRecord::degraded("optional tool missing"));
    assert_eq!(module.health().reason.as_deref(), Some("optional tool missing"));

    module.set_reported_health(Some(ModuleHealthRecord::unavailable("daemon down", true)));
    assert_eq!(module.health().state, ModuleHealthState::Unavailable);
    assert_eq!(module.health().reason.as_deref(), Some("daemon down"));

    module.mark_failed("crashed").unwrap();
    assert_eq!(module.health().reason.as_deref(), Some("crashed"));

    module.set_reported_health(None);
    module.set_static_health(ModuleHealthRecord::healthy());
    module.mark_running().unwrap();
    assert_eq!(module.health().state, ModuleHealthState::Healthy);
}

#[test]
fn a_layer_keeps_since_and_the_revision_until_it_changes() {
    let (_dir, mut module) = module_instance("@test/provider", None);
    module.set_reported_health(Some(ModuleHealthRecord::degraded("first")));
    let since = module.reported_health.as_ref().unwrap().since;

    std::thread::sleep(Duration::from_millis(5));
    module.set_reported_health(Some(ModuleHealthRecord::degraded("first")));
    assert_eq!(module.reported_health.as_ref().unwrap().since, since);

    let revision = module_health_revision();
    module.set_reported_health(Some(ModuleHealthRecord::degraded("second")));
    assert_eq!(module.reported_health.as_ref().unwrap().since, since);
    assert!(module_health_revision() > revision);

    module.set_reported_health(Some(ModuleHealthRecord::unavailable("down", true)));
    assert!(module.reported_health.as_ref().unwrap().since > since);
}

#[test]
fn a_provider_report_is_published_once_and_ends_with_its_runtime() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut shell, _rx, _primary_dir, _fallback_dir) = supervised_audio_shell(&runtime);
    let seen = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(Arc::clone(&seen))));
    mark_running(&mut shell);
    let first_identity = shell.backend_identity_for_interface(AUDIO_INTERFACE);

    let state = published(&mut shell);
    assert_eq!(state["modules"], serde_json::json!([]));
    assert_eq!(state["interfaces"], serde_json::json!([]));
    assert!(
        shell.module_health_probe_deadline().is_none(),
        "a healthy shell sets no health timer"
    );

    let degraded = serde_json::json!({
        "state": "degraded",
        "reason": "playerctl is not installed",
        "fix_suggestion": "Install playerctl",
        "degraded_features": ["seek"],
    });
    report(&mut shell, first_identity, degraded.clone());
    let state = published(&mut shell);
    let record = &state["modules"][0];
    assert_eq!(record["module_id"], AUDIO_PRIMARY);
    assert_eq!(record["state"], "degraded");
    assert_eq!(record["reason"], "playerctl is not installed");
    assert_eq!(record["fix_suggestion"], "Install playerctl");
    assert_eq!(record["degraded_features"], serde_json::json!(["seek"]));
    assert_eq!(record["recoverable"], true);
    assert_eq!(state["unhealthy_count"], 1);
    assert_eq!(state["interfaces"][0]["interface"], AUDIO_INTERFACE);
    assert_eq!(state["interfaces"][0]["provider_id"], AUDIO_PRIMARY);
    assert_eq!(state["interfaces"][0]["state"], "degraded");
    let module_events = events_named(&seen, "ModuleHealth");
    assert_eq!(module_events.len(), 1);
    assert_eq!(module_events[0], *record);
    let interface_events = events_named(&seen, "health");
    assert_eq!(interface_events.last().unwrap()["state"], "degraded");
    assert_eq!(
        interface_events.last().unwrap()["reason"],
        "playerctl is not installed"
    );
    assert_eq!(
        events_named(&seen, "InterfaceHealth").last().unwrap()["state"],
        "degraded"
    );

    // The same report again publishes nothing.
    let revision = state["revision"].clone();
    let health_events = interface_events.len();
    report(&mut shell, first_identity, degraded);
    let state = published(&mut shell);
    assert_eq!(state["revision"], revision);
    assert_eq!(events_named(&seen, "ModuleHealth").len(), 1);
    assert_eq!(events_named(&seen, "health").len(), health_events);

    // A new reason in the same state is a change that keeps `since`.
    let since = state["modules"][0]["since"].clone();
    report(
        &mut shell,
        first_identity,
        serde_json::json!({ "state": "degraded", "reason": "playerctl stopped answering" }),
    );
    let state = published(&mut shell);
    assert_eq!(state["modules"][0]["reason"], "playerctl stopped answering");
    assert_eq!(state["modules"][0]["since"], since);
    assert_eq!(events_named(&seen, "ModuleHealth").len(), 2);

    // The provider restarts: its previous run's report no longer applies.
    let (slot, _commands) = backend_runtime_slot(&runtime, AUDIO_INTERFACE, AUDIO_PRIMARY);
    let second_identity = shell.next_backend_identity(AUDIO_INTERFACE, shell.activation_generation);
    *slot.identity.write().unwrap() = second_identity;
    shell.replace_backend_runtime(AUDIO_INTERFACE.into(), slot);
    mark_running(&mut shell);
    let state = published(&mut shell);
    assert_eq!(state["modules"], serde_json::json!([]));
    assert_eq!(state["interfaces"], serde_json::json!([]));
    let module_events = events_named(&seen, "ModuleHealth");
    assert_eq!(module_events.last().unwrap()["state"], "healthy");
    assert_eq!(events_named(&seen, "health").last().unwrap()["state"], "healthy");

    // A report still queued by the previous run is not adopted either.
    report(
        &mut shell,
        first_identity,
        serde_json::json!({ "state": "unavailable", "reason": "late" }),
    );
    assert_eq!(published(&mut shell)["modules"], serde_json::json!([]));

    report(
        &mut shell,
        second_identity,
        serde_json::json!({ "state": "unavailable", "reason": "daemon is not running" }),
    );
    let state = published(&mut shell);
    assert_eq!(state["modules"][0]["state"], "unavailable");
    assert_eq!(state["interfaces"][0]["state"], "unavailable");
    report(&mut shell, second_identity, serde_json::json!({ "state": "healthy" }));
    assert_eq!(published(&mut shell)["modules"], serde_json::json!([]));
}

/// The audio shell with its provider not running because `tool` is missing.
fn blocked_audio_shell(
    runtime: &Runtime,
    tool: &Path,
    optional: bool,
) -> (
    Shell,
    mpsc::UnboundedReceiver<types::ShellMessage>,
    tempfile::TempDir,
    tempfile::TempDir,
) {
    let (mut shell, rx, primary_dir, fallback_dir) = supervised_audio_shell(runtime);
    let module = shell.modules.get_mut(AUDIO_PRIMARY).unwrap();
    Arc::make_mut(&mut module.manifest).dependencies.binaries = vec![BinaryDependency {
        name: tool.display().to_string(),
        version: None,
        reason: Some("Talk to the test daemon.".into()),
        optional,
        packages: HashMap::from([("arch".to_string(), "test-tool".to_string())]),
    }];
    if !optional {
        shell.backend_runtimes.remove(AUDIO_INTERFACE);
        shell.record_backend_runtime_status(
            AUDIO_INTERFACE.into(),
            AUDIO_PRIMARY.into(),
            BackendRuntimeStatus::MissingBinary,
            "backend provider requires an unavailable binary".into(),
        );
    } else {
        mark_running(&mut shell);
    }
    shell.module_health.request_load_probe();
    (shell, rx, primary_dir, fallback_dir)
}

fn install_tool(tool: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(tool, "#!/bin/sh\n").unwrap();
    fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_returned_binary_starts_the_blocked_provider_under_supervision() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tools = tempfile::tempdir().unwrap();
    let tool = tools.path().join("test-tool");
    let (mut shell, mut rx, _primary_dir, _fallback_dir) =
        blocked_audio_shell(&runtime, &tool, false);

    let state = published(&mut shell);
    let (record, interface) = audio_health(&state);
    let (record, interface) = (record.unwrap(), interface.unwrap());
    assert_eq!(record["state"], "unavailable");
    assert_eq!(record["recoverable"], true);
    assert_eq!(record["missing"][0]["kind"], "binary");
    assert_eq!(record["missing"][0]["name"], tool.display().to_string());
    assert_eq!(record["missing"][0]["packages"]["arch"], "test-tool");
    assert!(record["reason"].as_str().unwrap().contains("Talk to the test daemon."));
    assert!(record["fix_suggestion"].as_str().unwrap().contains("arch: test-tool"));
    assert_eq!(interface["state"], "unavailable");
    assert_eq!(interface["missing"], record["missing"]);
    let deadline = shell.module_health_probe_deadline().expect("a re-check is scheduled");
    assert!(deadline <= Instant::now() + UNAVAILABLE_RECHECK);

    // Still missing at the re-check: nothing starts and nothing is republished.
    shell.module_health.make_rechecks_due();
    assert_eq!(published(&mut shell)["revision"], state["revision"]);
    assert!(!shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE));
    assert!(shell.module_health_probe_deadline().is_some());

    install_tool(&tool);
    shell.module_health.make_rechecks_due();
    published(&mut shell);
    assert_eq!(
        shell.pending_backend_runtimes[AUDIO_INTERFACE].slot.provider_id,
        AUDIO_PRIMARY
    );
    let mut effects = VecDeque::new();
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            while shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE) {
                let message = rx.recv().await.expect("backend lifecycle message");
                shell.handle_shell_message(&mut effects, message).unwrap();
            }
        })
        .await
        .expect("the revived provider did not finish starting");
    });
    assert_eq!(
        shell.backend_runtimes[AUDIO_INTERFACE].provider_id,
        AUDIO_PRIMARY
    );
    assert_eq!(audio_health(&published(&mut shell)), (None, None));
    assert!(
        shell.module_health_probe_deadline().is_none(),
        "the timer ends once nothing is missing"
    );
}

#[test]
fn a_returned_binary_does_not_lift_quarantine() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tools = tempfile::tempdir().unwrap();
    let tool = tools.path().join("test-tool");
    let (mut shell, _rx, _primary_dir, _fallback_dir) = blocked_audio_shell(&runtime, &tool, false);
    published(&mut shell);
    shell
        .backend_supervision
        .entry(AUDIO_INTERFACE.into())
        .or_default()
        .quarantined_providers
        .insert(AUDIO_PRIMARY.into());

    install_tool(&tool);
    shell.module_health.make_rechecks_due();
    published(&mut shell);
    assert!(!shell.pending_backend_runtimes.contains_key(AUDIO_INTERFACE));
    assert!(!shell.backend_runtimes.contains_key(AUDIO_INTERFACE));
}

#[test]
fn a_missing_optional_binary_degrades_and_is_rechecked_slowly() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tools = tempfile::tempdir().unwrap();
    let tool = tools.path().join("test-tool");
    let (mut shell, _rx, _primary_dir, _fallback_dir) = blocked_audio_shell(&runtime, &tool, true);

    let (record, interface) = audio_health(&published(&mut shell));
    let (record, interface) = (record.unwrap(), interface.unwrap());
    assert_eq!(record["state"], "degraded");
    assert_eq!(record["missing"][0]["optional"], true);
    assert_eq!(interface["state"], "degraded");
    assert!(shell.backend_runtimes.contains_key(AUDIO_INTERFACE));
    let deadline = shell.module_health_probe_deadline().unwrap();
    assert!(deadline > Instant::now() + UNAVAILABLE_RECHECK);
    assert!(deadline <= Instant::now() + DEGRADED_RECHECK);

    install_tool(&tool);
    shell.module_health.make_rechecks_due();
    assert_eq!(audio_health(&published(&mut shell)), (None, None));
    assert!(shell.module_health_probe_deadline().is_none());
}

#[test]
fn only_findings_that_stop_a_module_make_it_unavailable() {
    use crate::shell::discovery::graph_finding_state;
    for (status, names_provider, state) in [
        ("required_interface_unavailable", false, ModuleHealthState::Unavailable),
        ("missing_required_binary", false, ModuleHealthState::Unavailable),
        ("optional_interface_unavailable", true, ModuleHealthState::Degraded),
        ("optional_interface_version_mismatch", false, ModuleHealthState::Degraded),
        ("missing_required_icon", false, ModuleHealthState::Degraded),
        ("optional_interface_unavailable", false, ModuleHealthState::Healthy),
        ("missing_frontend_accessibility", false, ModuleHealthState::Healthy),
        ("duplicate_keybind_trigger", false, ModuleHealthState::Healthy),
    ] {
        assert_eq!(graph_finding_state(status, names_provider), state, "{status}");
    }
}

#[test]
fn graph_findings_in_the_inspector_follow_the_probe() {
    let tools = tempfile::tempdir().unwrap();
    let tool = tools.path().join("test-tool");
    let provider = serde_json::json!({
        "name": "@test/provider", "version": "0.1.0",
        "mesh": {
            "apiVersion": "0.1", "kind": "backend",
            "entrypoints": { "main": "src/main.luau" },
            "uses": { "binaries": [{ "name": tool.display().to_string() }] },
            "interfaces": [{ "name": "test.audio", "version": "1.0", "contract": {} }],
            "implements": [{ "interface": "test.audio", "provider": "test" }]
        }
    })
    .to_string();
    // The graph looks the binary up when it is built.
    let build_graph = || {
        graph_from_json(
            r#"{
                "schemaVersion": 1,
                "modulesDir": "modules",
                "modules": {
                    "@test/provider": { "kind": "backend", "path": "@test/provider", "enabled": true },
                    "@test/panel": { "kind": "ui", "path": "@test/panel", "enabled": true }
                },
                "providers": {}
            }"#,
            vec![
                provider.as_str(),
                r#"{ "name": "@test/panel", "version": "0.1.0",
                     "mesh": { "apiVersion": "0.1", "kind": "ui",
                               "dependencies": { "backend": { "test.audio": ">=1.0.0" } } } }"#,
            ],
        )
    };
    let graph = build_graph();
    let mut shell = Shell::new();
    shell.modules = crate::shell::discovery::graph_module_instances(&graph, &HashMap::new());
    shell.installed_module_graph = Some(graph.clone());
    shell.apply_module_graph_health(&graph);
    shell.module_health.request_load_probe();

    let findings = |shell: &mut Shell, module_id: &str| {
        let entry = shell
            .module_graph_entries()
            .into_iter()
            .find(|entry| entry.module_id == module_id)
            .unwrap();
        (entry.diagnostics, entry.health)
    };
    let has = |list: &[String], status: &str| list.iter().any(|entry| entry == status);
    let assert_blocked = |shell: &mut Shell| {
        let (diagnostics, health) = findings(shell, "@test/provider");
        assert!(has(&diagnostics, "missing_required_binary"), "{diagnostics:?}");
        assert!(has(&health, "provider_unavailable"), "{health:?}");
        assert!(has(&health, "interface_unavailable"), "{health:?}");
        let (_, health) = findings(shell, "@test/panel");
        assert!(has(&health, "required_interface_unavailable"), "{health:?}");
    };

    assert_blocked(&mut shell);
    published(&mut shell);
    assert_blocked(&mut shell);
    assert_eq!(
        shell.modules["@test/panel"].health().state,
        ModuleHealthState::Unavailable
    );

    install_tool(&tool);
    shell.module_health.make_rechecks_due();
    let generation = shell.debug_snapshot_generation;
    published(&mut shell);
    assert!(
        shell.debug_snapshot_generation > generation,
        "a cached inspector snapshot is rebuilt"
    );
    let (diagnostics, health) = findings(&mut shell, "@test/provider");
    assert!(!has(&diagnostics, "missing_required_binary"), "{diagnostics:?}");
    assert!(has(&health, "provider_available"), "{health:?}");
    assert!(has(&health, "interface_available"), "{health:?}");
    assert!(!has(&health, "provider_unavailable"), "{health:?}");
    assert!(!has(&health, "interface_unavailable"), "{health:?}");
    let (_, health) = findings(&mut shell, "@test/panel");
    assert!(!has(&health, "required_interface_unavailable"), "{health:?}");
    assert_eq!(
        shell.modules["@test/panel"].health().state,
        ModuleHealthState::Healthy
    );

    // A graph built while the binary is present has no finding to keep, so
    // the probe supplies the provider's when the binary goes away.
    let graph = build_graph();
    assert!(graph.diagnostics().iter().all(|d| d.status != "missing_required_binary"));
    shell.installed_module_graph = Some(graph.clone());
    shell.apply_module_graph_health(&graph);
    fs::remove_file(&tool).unwrap();
    shell.module_health.request_load_probe();
    published(&mut shell);
    let (diagnostics, health) = findings(&mut shell, "@test/provider");
    assert!(has(&diagnostics, "missing_required_binary"), "{diagnostics:?}");
    assert!(has(&health, "provider_unavailable"), "{health:?}");
    assert!(has(&health, "interface_unavailable"), "{health:?}");
}

#[test]
fn a_module_that_needs_a_newer_runtime_has_a_health_record() {
    use mesh_core_module::package::RUNTIME_REVISION;

    let root = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(root.path());
    let widget = root.path().join("modules/widget");
    fs::create_dir_all(widget.join("src")).unwrap();
    fs::write(widget.join("src/main.mesh"), "<template><box /></template>").unwrap();
    fs::write(
        widget.join("module.json"),
        r#"{"name":"@test/widget","version":"0.1.0",
            "mesh":{"apiVersion":"0.1","kind":"ui","entry":"src/main.mesh"}}"#,
    )
    .unwrap();
    let graph_path = root.path().join("module.json");
    fs::write(
        &graph_path,
        r#"{"name":"@test/config","version":"0.1.0",
            "mesh":{"schemaVersion":1,"modulesDir":"modules","modules":{}}}"#,
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.discover_modules_at(&graph_path);
    let seen = Arc::new(Mutex::new(Vec::new()));
    shell.register_component(Box::new(RecordingComponent::new(Arc::clone(&seen))));
    let record = |state: &serde_json::Value, module_id: &str| {
        state["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["module_id"] == module_id)
            .cloned()
    };
    let state = published(&mut shell);
    assert_eq!(record(&state, "@test/widget"), None);

    // The widget's update is held; a module new to this process is left out.
    let required = RUNTIME_REVISION + 1;
    let needs_newer = |name: &str| {
        format!(
            r#"{{"name":"@test/{name}","version":"0.2.0",
                "mesh":{{"apiVersion":"0.1","minRuntime":{required},"kind":"hologram"}}}}"#
        )
    };
    fs::write(widget.join("module.json"), needs_newer("widget")).unwrap();
    let newcomer = root.path().join("modules/newcomer");
    fs::create_dir_all(&newcomer).unwrap();
    fs::write(newcomer.join("module.json"), needs_newer("newcomer")).unwrap();
    shell.reload_installed_module_graph_at(&graph_path).unwrap();

    let state = published(&mut shell);
    let held = record(&state, "@test/widget").expect("the held module is listed");
    assert_eq!(held["state"], "degraded");
    assert_eq!(held["recoverable"], false);
    assert_eq!(held["fix_suggestion"], "Update MESH, then restart it");
    let reason = held["reason"].as_str().unwrap();
    assert!(reason.contains(&format!("runtime revision {required}")), "{reason}");
    assert!(reason.contains("the earlier version keeps running"), "{reason}");
    let excluded = record(&state, "@test/newcomer").expect("the left-out module is listed");
    assert_eq!(excluded["state"], "unavailable");
    assert_eq!(excluded["recoverable"], false);
    assert_eq!(excluded["fix_suggestion"], "Update MESH, then restart it");
    assert!(excluded["reason"].as_str().unwrap().contains("it is not loaded"));
    assert_eq!(state["unhealthy_count"], 2);
    let events = events_named(&seen, "ModuleHealth");
    assert!(events.contains(&held) && events.contains(&excluded), "{events:?}");

    // A newer binary on disk: restarting is now enough, in the same state.
    shell.installed_runtime =
        crate::shell::runtime_compat::InstalledRuntime::reporting(Some(required));
    let state = published(&mut shell);
    for (module_id, earlier) in [("@test/widget", &held), ("@test/newcomer", &excluded)] {
        let record = record(&state, module_id).unwrap();
        assert_eq!(record["fix_suggestion"], "Restart MESH to load it");
        assert_eq!(record["state"], earlier["state"]);
        assert_eq!(record["since"], earlier["since"]);
    }

    // Versions this binary can run end both records.
    fs::write(
        widget.join("module.json"),
        r#"{"name":"@test/widget","version":"0.2.0",
            "mesh":{"apiVersion":"0.1","kind":"ui","entry":"src/main.mesh"}}"#,
    )
    .unwrap();
    fs::remove_dir_all(&newcomer).unwrap();
    shell.reload_installed_module_graph_at(&graph_path).unwrap();
    let state = published(&mut shell);
    assert_eq!(record(&state, "@test/widget"), None);
    assert_eq!(record(&state, "@test/newcomer"), None);
    let recovered = events_named(&seen, "ModuleHealth");
    for module_id in ["@test/widget", "@test/newcomer"] {
        let last = recovered
            .iter()
            .rev()
            .find(|event| event["module_id"] == module_id)
            .unwrap();
        assert_eq!(last["state"], "healthy", "{module_id}");
    }
}

#[test]
fn the_health_report_is_current_and_lists_every_unhealthy_module() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tools = tempfile::tempdir().unwrap();
    let tool = tools.path().join("test-tool");
    let (mut shell, _rx, _primary_dir, _fallback_dir) = blocked_audio_shell(&runtime, &tool, false);

    // Asked before any turn projected health: the report projects it itself.
    let report = shell.module_health_report();
    let (record, interface) = audio_health(&report);
    let (record, interface) = (record.unwrap(), interface.unwrap());
    assert_eq!(record["state"], "unavailable");
    assert_eq!(record["missing"][0]["name"], tool.display().to_string());
    assert!(record["fix_suggestion"].as_str().unwrap().contains("arch: test-tool"));
    assert_eq!(interface["provider_id"], AUDIO_PRIMARY);
    assert_eq!(report["unhealthy_count"], report["modules"].as_array().unwrap().len());
    assert!(report["active_modules"].as_u64().unwrap() >= 1);
    assert_eq!(
        report["modules"],
        published(&mut shell)["modules"],
        "the report and mesh.diagnostics read the same records"
    );
}

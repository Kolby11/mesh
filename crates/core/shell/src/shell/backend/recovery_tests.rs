//! Startup recovery, durable provider selection and the services that depend
//! on a provider or consumer becoming ready.

use super::super::*;
use super::{BackendRespawnContext, BackendRuntimeStatus};
use crate::shell::discovery::{graph_module_instances, test_module_graph_path};
use crate::shell::types::{
    ComponentContext, ComponentError, CoreEvent, ShellComponent, ShellMessage, SurfaceExtent,
};
use mesh_core_backend::BackendIdentity;
use mesh_core_service::{
    ContractCapabilities, ContractStateField, InterfaceArgument, InterfaceContract,
    InterfaceMethod, parse_contract_version,
};
use std::sync::Mutex;
use std::time::Instant;

const AUDIO: &str = "mesh.audio";
const PROVIDER: &str = "@mesh/new-audio";

fn audio_contract() -> InterfaceContract {
    InterfaceContract {
        interface: AUDIO.into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: vec![ContractStateField {
            name: "percent".into(),
            field_type: "float".into(),
            description: None,
            ..Default::default()
        }],
        methods: vec![InterfaceMethod {
            name: "play_sound".into(),
            args: vec![InterfaceArgument {
                name: "path".into(),
                arg_type: "string".into(),
            }],
            returns: Some("Result".into()),
            coalesce: false.into(),
            state_binding: None,
        }],
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    }
}

fn audio_shell() -> Shell {
    let shell = Shell::new();
    let mut catalog = shell.interfaces.resolved_catalog().to_builder();
    catalog.register_contract(audio_contract());
    shell.interfaces.publish(catalog);
    shell
}

fn audio_slot(
    runtime: &Runtime,
    provider_id: &str,
) -> (BackendRuntimeSlot, mpsc::Receiver<ServiceCommandMsg>) {
    let (command_tx, command_rx) = mpsc::channel(8);
    let task = runtime.spawn(std::future::pending::<()>());
    (
        BackendRuntimeSlot {
            interface: AUDIO.into(),
            provider_id: provider_id.into(),
            event_provider_id: Arc::new(RwLock::new(provider_id.into())),
            identity: Arc::new(RwLock::new(BackendIdentity::default())),
            generation: 0,
            command_tx,
            settings_tx: tokio::sync::watch::channel(serde_json::json!({})).0,
            task: task.abort_handle(),
            tasks: None,
            observer: None,
        },
        command_rx,
    )
}

fn respawn_with(shell: &mut Shell, runtime: &Runtime) -> mpsc::UnboundedReceiver<ShellMessage> {
    let (tx, rx) = mpsc::unbounded_channel();
    let eventfd = rustix::event::eventfd(0, rustix::event::EventfdFlags::NONBLOCK).unwrap();
    shell.backend_respawn = Some(BackendRespawnContext {
        handle: runtime.handle().clone(),
        tx,
        wake: WakeHandle::from_fd(&eventfd).unwrap(),
    });
    rx
}

fn report(shell: &mut Shell, provider_id: &str, status: &str) {
    shell.handle_backend_lifecycle(
        AUDIO.into(),
        provider_id.into(),
        "runtime".into(),
        status.into(),
        format!("test reported {status}"),
    );
}

fn publish_percent(shell: &mut Shell, percent: f64) {
    shell
        .handle_shell_message(
            &mut VecDeque::new(),
            ShellMessage::BackendServiceUpdate {
                interface: AUDIO.into(),
                provider_id: PROVIDER.into(),
                identity: BackendIdentity::default(),
                event: ServiceEvent::Updated {
                    service: AUDIO.into(),
                    source_module: PROVIDER.into(),
                    payload: serde_json::json!({ "percent": percent }),
                },
            },
        )
        .unwrap();
}

#[test]
fn a_provider_that_fails_while_starting_is_retried() {
    let runtime = Runtime::new().unwrap();
    for status in ["init_failed", "failed", "stopped"] {
        let mut shell = audio_shell();
        let _rx = respawn_with(&mut shell, &runtime);
        let (slot, _commands) = audio_slot(&runtime, PROVIDER);
        shell.stage_backend_runtime_activation(AUDIO.into(), slot);

        report(&mut shell, PROVIDER, status);

        assert!(!shell.pending_backend_runtimes.contains_key(AUDIO));
        let state = &shell.backend_supervision[AUDIO];
        assert!(state.restart_pending, "{status} must schedule a retry");
        assert_eq!(state.restart_count, 1);
        assert_eq!(state.pending_provider_id.as_deref(), Some(PROVIDER));
    }
}

#[test]
fn a_provider_that_keeps_failing_to_start_is_quarantined() {
    let runtime = Runtime::new().unwrap();
    let mut shell = audio_shell();
    let _rx = respawn_with(&mut shell, &runtime);
    for _ in 0..4 {
        if let Some(state) = shell.backend_supervision.get_mut(AUDIO) {
            state.invalidate_pending_restart();
        }
        let (slot, _commands) = audio_slot(&runtime, PROVIDER);
        shell.stage_backend_runtime_activation(AUDIO.into(), slot);
        report(&mut shell, PROVIDER, "init_failed");
    }
    let state = &shell.backend_supervision[AUDIO];
    assert!(state.quarantined_providers.contains(PROVIDER));
    assert!(state.restart_pending, "failover must be scheduled");
    assert_eq!(
        shell
            .backend_runtime_status(AUDIO, PROVIDER)
            .map(|entry| entry.status),
        Some(BackendRuntimeStatus::Quarantined)
    );
}

#[test]
fn a_failed_selection_does_not_abandon_the_start_it_replaced() {
    let runtime = Runtime::new().unwrap();
    let mut shell = audio_shell();
    let _rx = respawn_with(&mut shell, &runtime);
    let (starting, _starting_commands) = audio_slot(&runtime, "@mesh/old-audio");
    shell.stage_backend_runtime_activation(AUDIO.into(), starting);
    let (selected, _selected_commands) = audio_slot(&runtime, PROVIDER);
    shell.stage_backend_runtime_switch(AUDIO.into(), selected, PathBuf::from("unused.json"));

    report(&mut shell, PROVIDER, "init_failed");

    let state = &shell.backend_supervision[AUDIO];
    assert!(state.restart_pending);
    assert_eq!(
        state.pending_provider_id.as_deref(),
        Some("@mesh/old-audio")
    );
}

fn selection_shell(
    runtime: &Runtime,
) -> (
    Shell,
    mpsc::UnboundedReceiver<ShellMessage>,
    PathBuf,
    tempfile::TempDir,
) {
    let directory = tempfile::tempdir().unwrap();
    let graph_path = directory.path().join("module.json");
    std::fs::write(
        &graph_path,
        r#"{
  "name": "@mesh/test-config",
  "version": "0.1.0",
  "mesh": {"schemaVersion": 1, "modulesDir": "modules", "providers": {}}
}"#,
    )
    .unwrap();
    let mut shell = audio_shell();
    let (tx, rx) = mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let (slot, _commands) = audio_slot(runtime, PROVIDER);
    shell.stage_backend_runtime_switch(AUDIO.into(), slot, graph_path.clone());
    (shell, rx, graph_path, directory)
}

fn saved_provider(graph_path: &Path) -> serde_json::Value {
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(graph_path).unwrap()).unwrap();
    saved["mesh"]["providers"][AUDIO].clone()
}

#[test]
fn a_snapshot_during_the_selection_save_keeps_the_switch_alive() {
    let runtime = Runtime::new().unwrap();
    let (mut shell, mut rx, graph_path, _directory) = selection_shell(&runtime);
    report(&mut shell, PROVIDER, "running");
    publish_percent(&mut shell, 40.0);
    assert!(shell.pending_profile_write.is_some());

    publish_percent(&mut shell, 41.0);

    let pending = shell
        .pending_backend_runtimes
        .get(AUDIO)
        .expect("a newer snapshot must not fail the switch being saved");
    assert_eq!(pending.initial_state.as_ref().unwrap()["percent"], 41.0);
    assert!(matches!(
        rx.blocking_recv(),
        Some(ShellMessage::ProfileWriteFinished { result: Ok(_), .. })
    ));
    assert_eq!(saved_provider(&graph_path), PROVIDER);
}

#[test]
fn a_ready_provider_waits_for_an_unrelated_durable_write() {
    let runtime = Runtime::new().unwrap();
    let (mut shell, mut rx, graph_path, _directory) = selection_shell(&runtime);
    shell
        .start_profile_write(
            crate::shell::types::ProfileWriteOperation::NodeSlot {
                profile_id: "unrelated".into(),
                apply_switch: false,
            },
            || Ok(DurableProfileWriteResult::Complete),
        )
        .unwrap();
    report(&mut shell, PROVIDER, "running");
    publish_percent(&mut shell, 40.0);
    assert!(shell.pending_backend_runtimes.contains_key(AUDIO));
    assert!(saved_provider(&graph_path).is_null());

    let finished = rx.blocking_recv().unwrap();
    shell
        .handle_shell_message(&mut VecDeque::new(), finished)
        .unwrap();

    assert!(matches!(
        rx.blocking_recv(),
        Some(ShellMessage::ProfileWriteFinished {
            operation: crate::shell::types::ProfileWriteOperation::BackendProviderSelection { .. },
            result: Ok(_),
        })
    ));
    assert_eq!(saved_provider(&graph_path), PROVIDER);
}

const SOUNDS: &str = "mesh.sounds";

/// Start a sounds provider and return the cues the shell asked it to play once
/// it published its first state.
fn cues_after_sounds_start(shell: &mut Shell, runtime: &Runtime) -> Vec<serde_json::Value> {
    let contract = serde_json::json!({
        "state": { "available": "boolean" },
        "methods": { "play": "(cue: string) -> Result" },
        "capabilities": { "methods": { "play": ["service.sounds.play"] } }
    });
    let mut catalog = shell.interfaces.resolved_catalog().to_builder();
    catalog.register_contract(
        mesh_core_service::parse_compiled_contract(SOUNDS, "2.0", &contract)
            .unwrap()
            .to_interface_contract(),
    );
    shell.interfaces.publish(catalog);
    let (mut slot, mut commands) = audio_slot(runtime, PROVIDER);
    slot.interface = SOUNDS.into();
    shell.stage_backend_runtime_activation(SOUNDS.into(), slot);
    shell.handle_backend_lifecycle(
        SOUNDS.into(),
        PROVIDER.into(),
        "runtime".into(),
        "running".into(),
        "test reported running".into(),
    );
    assert!(commands.try_recv().is_err(), "sounds are not ready yet");
    shell
        .handle_shell_message(
            &mut VecDeque::new(),
            ShellMessage::BackendServiceUpdate {
                interface: SOUNDS.into(),
                provider_id: PROVIDER.into(),
                identity: BackendIdentity::default(),
                event: ServiceEvent::Updated {
                    service: SOUNDS.into(),
                    source_module: PROVIDER.into(),
                    payload: serde_json::json!({ "available": true }),
                },
            },
        )
        .unwrap();
    let mut cues = Vec::new();
    while let Ok(command) = commands.try_recv() {
        assert_eq!(command.command, "play");
        cues.push(command.payload["cue"].clone());
    }
    cues
}

#[test]
fn the_login_cue_plays_once_when_sounds_become_ready() {
    let runtime = Runtime::new().unwrap();
    let mut shell = audio_shell();
    shell.core.startup_sound_until = Some(Instant::now() + STARTUP_SOUND_WINDOW);
    assert_eq!(cues_after_sounds_start(&mut shell, &runtime), ["desktop-login"]);
    shell.stop_backend_runtime(SOUNDS);
    assert!(cues_after_sounds_start(&mut shell, &runtime).is_empty());
}

#[test]
fn the_login_cue_is_skipped_when_sounds_are_late() {
    let runtime = Runtime::new().unwrap();
    let mut shell = audio_shell();
    shell.core.startup_sound_until = Some(Instant::now());
    assert!(cues_after_sounds_start(&mut shell, &runtime).is_empty());
}

#[test]
fn package_rediscovery_keeps_unchanged_lifecycle_records() {
    let _env = crate::shell::tests::common::settings_env_lock();
    let graph =
        mesh_core_module::package::load_installed_module_graph(test_module_graph_path()).unwrap();
    let mut shell = Shell::new();
    shell.modules = graph_module_instances(&graph, &HashMap::new());
    shell.installed_module_graph = Some(graph);
    let mut ids = shell.modules.keys().cloned().collect::<Vec<_>>();
    ids.sort();
    let (kept, reinstalled) = (ids[0].clone(), ids[1].clone());
    for id in [&kept, &reinstalled] {
        shell
            .modules
            .get_mut(id)
            .unwrap()
            .mark_quarantined("test failure")
            .unwrap();
    }

    shell.rediscover_modules(Some(reinstalled.as_str()));

    let module = shell.module(&kept).unwrap();
    assert!(module.quarantined);
    assert_eq!(module.last_error.as_deref(), Some("test failure"));
    let module = shell.module(&reinstalled).unwrap();
    assert!(!module.quarantined);
    assert_eq!(module.last_error, None);
}

struct KeybindReader {
    received: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl ShellComponent for KeybindReader {
    fn id(&self) -> &str {
        "@test/keybind-reader"
    }

    fn surface_id(&self) -> &str {
        "@test/keybind-reader"
    }

    fn mount(&mut self, _ctx: ComponentContext) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(&mut self, _event: &CoreEvent) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        event: &ServiceEvent,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if let ServiceEvent::Updated {
            service, payload, ..
        } = event
            && service == "mesh.keybinds"
        {
            self.received.lock().unwrap().push(payload.clone());
        }
        Ok(Vec::new())
    }

    fn observes_service_event(&self, _event: &ServiceEvent) -> bool {
        true
    }

    fn service_observation_summary(
        &self,
    ) -> Option<mesh_core_frontend_shell_adapter::ServiceObservationSummary> {
        Some(mesh_core_frontend_shell_adapter::ServiceObservationSummary {
            update_services: vec!["keybinds".into()],
            ..Default::default()
        })
    }

    fn tick(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), ComponentError> {
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), ComponentError> {
        Ok(())
    }
}

#[test]
fn any_visible_reader_receives_the_shell_keybinds() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(KeybindReader {
        received: Arc::clone(&received),
    }));
    let reader = "@test/keybind-reader";
    shell
        .set_surface_visibility_now(reader.into(), false)
        .unwrap();
    shell.sync_keybind_service_state().unwrap();
    assert!(received.lock().unwrap().is_empty(), "nobody is looking");

    shell
        .set_surface_visibility_now(reader.into(), true)
        .unwrap();
    shell.sync_keybind_service_state().unwrap();
    let payloads = received.lock().unwrap().clone();
    assert_eq!(payloads.len(), 1);
    assert!(
        payloads[0]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["scope"] == "shell")
    );

    assert_eq!(shell.keybind_refresh_deadline(), None);
    // Collected so recently that a slow machine still skips the next turn.
    shell.core.keybind_collection.as_mut().unwrap().at =
        Instant::now() + std::time::Duration::from_secs(60);
    shell.sync_keybind_service_state().unwrap();
    assert!(
        shell.keybind_refresh_deadline().is_some(),
        "a turn that skipped collecting must be followed by one that does"
    );
    assert_eq!(received.lock().unwrap().len(), 1);
}

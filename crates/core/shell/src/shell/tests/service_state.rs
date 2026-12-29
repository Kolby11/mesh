use super::common::*;
use super::*;
use mesh_core_backend::BackendIdentity;

#[test]
fn candidate_snapshot_uses_the_prepared_profiles_window_list_feature() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    let graph = graph_from_json(
        r#"{"modulesDir":"modules","modules":{
            "@mesh/wm-interface":{"kind":"interface","path":"wm","enabled":true},
            "@mesh/hyprland-wm":{"kind":"backend","path":"hyprland","enabled":true}
        },"providers":{"mesh.wm":"@mesh/hyprland-wm"}}"#,
        vec![
            include_str!("../../../../../../modules/interfaces/wm/module.json"),
            include_str!("../../../../../../modules/backend/hyprland-wm/module.json"),
        ],
    );
    let candidate = crate::shell::profile::interface_catalog_for_graph(
        &shell.builtin_interface_catalog,
        &graph,
    )
    .unwrap();
    let mut live = candidate.to_builder();
    let provider = "@mesh/hyprland-wm";
    live.register_provider_features("mesh.wm", provider, std::iter::empty::<String>());
    shell.interfaces.publish(live.build());

    let mut snapshot = serde_json::json!({
        "available": true, "active_workspace": 1, "workspaces": []
    });
    assert!(shell.validate_service_state_shape("mesh.wm", provider, &snapshot));
    snapshot["windows"] = serde_json::json!([]);
    assert!(!shell.validate_service_state_shape("mesh.wm", provider, &snapshot));
    assert!(shell.validate_service_state_shape_in(&candidate, "mesh.wm", provider, &snapshot));
    snapshot["windows"] = serde_json::json!("malformed");
    assert!(!shell.validate_service_state_shape_in(&candidate, "mesh.wm", provider, &snapshot));
}

#[test]
fn latest_service_state_tracks_provider_metadata_separately() {
    let mut shell = Shell::new();

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 65.0, "muted": false }),
        ))
        .unwrap();

    let latest = shell.latest_service_state.get("mesh.audio").unwrap();
    assert_eq!(latest.provider_id, "@mesh/pipewire-audio");
    assert_eq!(latest.generation, 1);
    assert_eq!(latest.state["available"], serde_json::json!(true));
    assert!(latest.state.get("source_module").is_none());
}

#[test]
fn identical_service_state_is_deduplicated_before_delivery() {
    let mut shell = Shell::new();
    let event = service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 65.0, "muted": false }),
    );

    assert!(shell.record_shell_service_state(&event));
    assert!(!shell.record_shell_service_state(&event));

    let changed = service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 66.0, "muted": false }),
    );
    assert!(shell.record_shell_service_state(&changed));
}

#[test]
fn provider_swap_replaces_interface_latest_state() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (pipewire_slot, _pipewire_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), pipewire_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 40.0 }),
        ))
        .unwrap();

    let (pulse_slot, _pulse_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pulseaudio-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), pulse_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pulseaudio-audio",
            serde_json::json!({ "available": true, "percent": 55.0 }),
        ))
        .unwrap();

    assert_eq!(shell.latest_service_state.len(), 1);
    assert!(shell.latest_service_state.contains_key("mesh.audio"));
    let latest = shell.latest_service_state.get("mesh.audio").unwrap();
    assert_eq!(latest.interface, "mesh.audio");
    assert_eq!(latest.provider_id, "@mesh/pulseaudio-audio");
    assert!(latest.generation >= 2);
    assert_eq!(latest.state["percent"], serde_json::json!(55.0));
    assert!(
        !shell
            .latest_service_state
            .values()
            .any(|latest| latest.provider_id == "@mesh/pipewire-audio")
    );
}

#[test]
fn stale_provider_update_does_not_replace_current_latest_state() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (pipewire_slot, _pipewire_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), pipewire_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 40.0 }),
        ))
        .unwrap();

    let (pulse_slot, _pulse_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pulseaudio-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), pulse_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pulseaudio-audio",
            serde_json::json!({ "available": true, "percent": 55.0 }),
        ))
        .unwrap();
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 5.0 }),
        ))
        .unwrap();

    let latest = shell.latest_service_state.get("mesh.audio").unwrap();
    assert_eq!(latest.provider_id, "@mesh/pulseaudio-audio");
    assert_eq!(latest.state["percent"], serde_json::json!(55.0));
}

#[test]
fn stale_provider_update_does_not_reach_components() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 40.0 }),
        ))
        .unwrap();

    let (new_slot, _new_rx) =
        backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pulseaudio-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pulseaudio-audio",
            serde_json::json!({ "available": true, "percent": 55.0 }),
        ))
        .unwrap();
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 5.0 }),
        ))
        .unwrap();

    let events = seen_events.lock().unwrap();
    assert_eq!(events.len(), 2);
    let ServiceEvent::Updated {
        source_module,
        payload,
        ..
    } = &events[0]
    else {
        panic!("expected first service update");
    };
    assert_eq!(source_module, "@mesh/pipewire-audio");
    assert_eq!(payload["percent"], serde_json::json!(40.0));
    let ServiceEvent::Updated {
        source_module,
        payload,
        ..
    } = events.last().unwrap()
    else {
        panic!("expected last service update");
    };
    assert_eq!(source_module, "@mesh/pulseaudio-audio");
    assert_eq!(payload["percent"], serde_json::json!(55.0));
}

#[test]
fn profiling_backend_poll_update_attributes_accepted_backend_messages() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .apply_request(CoreRequest::ToggleDebugProfiling)
        .unwrap();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    let mut pending = std::collections::VecDeque::new();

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
                    serde_json::json!({ "available": true, "percent": 44.0 }),
                ),
            },
        )
        .unwrap();

    let snapshot = shell.build_debug_snapshot();
    let profiling = snapshot.profiling.expect("profiling should be enabled");
    let backend = profiling
        .backends
        .iter()
        .find(|backend| {
            backend.interface == "mesh.audio" && backend.provider_id == "@mesh/pipewire-audio"
        })
        .expect("accepted backend updates should record provider-attributed profiling");
    let stage = backend
        .stages
        .iter()
        .find(|stage| stage.stage == ProfilingBackendStage::PollUpdate)
        .expect("poll/update stage should be recorded for accepted backend work");
    assert_eq!(stage.sample_count, 1);
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.audio")
            .unwrap()
            .provider_id,
        "@mesh/pipewire-audio"
    );
}

#[test]
fn profiling_backend_poll_update_ignores_stale_backend_messages() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .apply_request(CoreRequest::ToggleDebugProfiling)
        .unwrap();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);
    let mut pending = std::collections::VecDeque::new();

    shell
        .handle_shell_message(
            &mut pending,
            super::types::ShellMessage::BackendServiceUpdate {
                interface: "mesh.audio".to_string(),
                provider_id: "@mesh/old-audio".to_string(),
                identity: BackendIdentity::default(),
                event: service_update(
                    "mesh.audio",
                    "@mesh/old-audio",
                    serde_json::json!({ "available": true, "percent": 12.0 }),
                ),
            },
        )
        .unwrap();

    let snapshot = shell.build_debug_snapshot();
    let profiling = snapshot.profiling.expect("profiling should be enabled");
    assert!(
        profiling.backends.is_empty(),
        "stale backend updates must not create poll/update samples"
    );
}

#[test]
fn profiling_state_publish_delivery_attributes_accepted_service_updates() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .apply_request(CoreRequest::ToggleDebugProfiling)
        .unwrap();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 40.0 }),
        ))
        .unwrap();

    assert_eq!(seen_events.lock().unwrap().len(), 1);
    let snapshot = shell.build_debug_snapshot();
    let profiling = snapshot.profiling.expect("profiling should be enabled");
    let backend = profiling
        .backends
        .iter()
        .find(|backend| {
            backend.interface == "mesh.audio" && backend.provider_id == "@mesh/pipewire-audio"
        })
        .expect("accepted service updates should record backend publish/delivery profiling");
    let stage = backend
        .stages
        .iter()
        .find(|stage| stage.stage == ProfilingBackendStage::StatePublishDelivery)
        .expect("publish/delivery stage should be recorded for accepted service updates");
    assert_eq!(stage.sample_count, 1);
    assert!(
        stage
            .recent_samples
            .iter()
            .all(|sample| sample.trigger_kind.as_deref() == Some("broadcast_service_event"))
    );
}

#[test]
fn profiling_state_publish_delivery_ignores_stale_service_updates() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell
        .apply_request(CoreRequest::ToggleDebugProfiling)
        .unwrap();
    let (old_slot, _old_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/old-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), old_slot);
    let (new_slot, _new_rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/new-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), new_slot);

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/old-audio",
            serde_json::json!({ "available": true, "percent": 12.0 }),
        ))
        .unwrap();

    let snapshot = shell.build_debug_snapshot();
    let profiling = snapshot.profiling.expect("profiling should be enabled");
    assert!(
        profiling.backends.is_empty(),
        "stale service updates must not create publish/delivery samples"
    );
}

#[test]
fn terminal_provider_update_does_not_replace_latest_state_or_reach_components() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    shell.replace_backend_runtime("mesh.audio".to_string(), slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 40.0 }),
        ))
        .unwrap();

    shell.stop_backend_runtime("mesh.audio");
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 5.0 }),
        ))
        .unwrap();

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
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.audio")
            .and_then(|state| state.state.get("percent")),
        Some(&serde_json::json!(40.0))
    );
}

#[test]
fn service_update_populates_frontend_state() {
    let mut state = ScriptState::new();
    seed_service_state(&mut state);
    apply_service_update(
        &mut state,
        true,
        "audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 65, "label": "65%" }),
    );

    let audio = state.get("audio").expect("audio state should exist");
    assert_eq!(audio.get("label").and_then(|v| v.as_str()), Some("65%"));
    assert_eq!(audio.get("percent").and_then(|v| v.as_u64()), Some(65));
}

#[test]
fn service_update_gated_by_capability() {
    let mut state = ScriptState::new();
    seed_service_state(&mut state);
    apply_service_update(
        &mut state,
        false, // no audio.read capability
        "audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 99 }),
    );
    assert!(state.get("audio").is_none());
}

#[test]
fn service_update_accepts_canonical_interface_name() {
    let mut state = ScriptState::new();
    seed_service_state(&mut state);
    apply_service_update(
        &mut state,
        true,
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 42 }),
    );
    assert_eq!(
        state
            .get("last_service_update")
            .and_then(|v| v.get("name").cloned())
            .and_then(|v| v.as_str().map(str::to_string)),
        Some("audio".to_string())
    );
}

#[test]
fn normalizes_service_names_from_interfaces() {
    assert_eq!(service_name_from_interface("mesh.audio"), "audio");
    assert_eq!(service_name_from_interface("audio"), "audio");
}

#[test]
fn default_identity_does_not_match_a_live_provider_incarnation() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.audio", "@mesh/pipewire-audio");
    let identity = BackendIdentity::new(shell.activation_generation, 17);
    *slot.identity.write().unwrap() = identity;
    shell.replace_backend_runtime("mesh.audio".into(), slot);
    let event = service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true }),
    );
    assert!(!shell.record_latest_service_state_at_identity(&event, BackendIdentity::default()));
    assert!(shell.latest_service_state.get("mesh.audio").is_none());
    assert!(shell.record_latest_service_state_at_identity(&event, identity));
}

#[test]
fn compositor_geometry_matches_the_live_provider_output_process_and_layer_namespace() {
    let _lock = settings_env_lock();
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    let id = "@test/glass";
    let interface = crate::shell::surface_geometry::INTERFACE;
    let provider = "@mesh/hyprland-surface-geometry";
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let (slot, mut rx) = backend_runtime_slot(&runtime, interface, provider);
    let identity = BackendIdentity::new(1, 7);
    *slot.identity.write().unwrap() = identity;
    shell.replace_backend_runtime(interface.into(), slot);
    let cfg = mesh_core_presentation::SurfaceConfig {
        namespace: id.into(),
        blur: true,
        ..Default::default()
    };
    shell.presentation_engine.configure(id, cfg).unwrap();
    assert!(
        shell
            .presentation_engine
            .testing_set_surface_output(id, 17, true)
    );

    shell
        .presentation_engine
        .testing_set_output_logical_size(17, (800, 600));
    shell.surfaces.insert(
        id.into(),
        mesh_core_wayland::SurfaceIntent {
            layer: Some(mesh_core_wayland::Layer::Background),
            edge: Some(mesh_core_wayland::Edge::Top),
            ..Default::default()
        },
    );
    let predicted = shell.backdrop_frame(id);
    assert_eq!(predicted.origin, (0.0, 0.0));
    shell.request_layer_geometry_refresh();
    assert_eq!(
        rx.try_recv().expect("typed geometry refresh").command,
        "refresh"
    );

    let row = |output, namespace, pid, y| {
        serde_json::json!({
            "output":output, "namespace":namespace, "pid":pid, "x":-3, "y":y, "width":360, "height":200
        })
    };
    let matched = row("17", "@test/glass:blur", std::process::id(), 38);
    let mut rows = vec![
        matched.clone(),
        row("18", "@test/glass:blur", std::process::id(), 40),
        row("17", id, std::process::id(), 42),
        row("17", "@test/glass:blur", std::process::id() + 1, 45),
    ];
    let publish = |shell: &mut Shell, rows: &Vec<serde_json::Value>| {
        let event = service_update(
            interface,
            provider,
            serde_json::json!({"available":true,"surfaces":rows}),
        );
        assert!(shell.record_latest_service_state_at_identity(&event, identity));
    };
    publish(&mut shell, &rows);
    assert_eq!(shell.backdrop_frame(id).origin, (-3.0, 38.0));
    rows.push(matched);
    publish(&mut shell, &rows);
    assert_eq!(shell.backdrop_frame(id), predicted);
    rows.pop();
    publish(&mut shell, &rows);
    *shell.backend_runtimes[interface].identity.write().unwrap() = BackendIdentity::new(1, 8);
    assert_eq!(shell.backdrop_frame(id), predicted);
}

struct SourceSheet {
    surface_id: String,
    commands: Vec<mesh_core_render::DisplayPaintCommand>,
}

impl super::types::ShellComponent for SourceSheet {
    fn id(&self) -> &str {
        &self.surface_id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn mount(
        &mut self,
        _ctx: super::types::ComponentContext,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &super::types::CoreEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn render(
        &mut self,
        _surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn paint(
        &mut self,
        _theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        _canvas: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn wants_render(&self) -> bool {
        false
    }

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }

    fn display_list_paint_commands(&self) -> &[mesh_core_render::DisplayPaintCommand] {
        &self.commands
    }
}

#[test]
fn a_reserved_layer_samples_the_wallpaper_only_when_geometry_proves_it_is_beneath() {
    let _lock = settings_env_lock();
    use mesh_core_wayland::{Edge, Layer, SurfaceIntent};
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    let (wall, bar) = ("@test/wall", "@test/bar");
    let interface = crate::shell::surface_geometry::INTERFACE;
    let provider = "@mesh/hyprland-surface-geometry";
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let (slot, _rx) = backend_runtime_slot(&runtime, interface, provider);
    let identity = BackendIdentity::new(1, 7);
    *slot.identity.write().unwrap() = identity;
    shell.replace_backend_runtime(interface.into(), slot);

    let mut sheet = mesh_core_elements::WidgetNode::new("box");
    sheet.id = 1;
    sheet.layout.width = 800.0;
    sheet.layout.height = 600.0;
    sheet.computed_style.backdrop_filter.refract = true;
    let mut list = mesh_core_render::RetainedDisplayList::default();
    list.set_refraction_source(true);
    list.update(&sheet, 800, 600, false, true);
    shell.register_component(Box::new(SourceSheet {
        surface_id: wall.into(),
        commands: list.paint_commands().to_vec(),
    }));
    // The bar spans the output; only its centred pill is glass.
    let mut strip = mesh_core_elements::WidgetNode::new("box");
    strip.id = 2;
    strip.layout.width = 800.0;
    strip.layout.height = 40.0;
    let mut pill = mesh_core_elements::WidgetNode::new("box");
    pill.id = 3;
    pill.layout.x = 300.0;
    pill.layout.width = 200.0;
    pill.layout.height = 40.0;
    pill.computed_style.backdrop_filter.blur_radius = 4.0;
    strip.children.push(pill);
    let mut list = mesh_core_render::RetainedDisplayList::default();
    list.update(&strip, 800, 40, false, true);
    shell.register_component(Box::new(SourceSheet {
        surface_id: bar.into(),
        commands: list.paint_commands().to_vec(),
    }));
    for id in [wall, bar] {
        let cfg = mesh_core_presentation::SurfaceConfig {
            namespace: id.into(),
            ..Default::default()
        };
        shell.presentation_engine.configure(id, cfg).unwrap();
        assert!(
            shell
                .presentation_engine
                .testing_set_surface_output(id, 17, true)
        );
    }
    shell
        .presentation_engine
        .testing_set_output_logical_size(17, (800, 600));
    shell.surfaces.insert(
        wall.into(),
        SurfaceIntent {
            visible: true,
            layer: Some(Layer::Background),
            edge: Some(Edge::Top),
            exclusive_zone: -1,
            ..Default::default()
        },
    );
    let reserving = |edge, exclusive_zone| SurfaceIntent {
        visible: true,
        layer: Some(Layer::Top),
        edge,
        exclusive_zone,
        margin_top: 8,
        ..Default::default()
    };
    shell
        .surfaces
        .insert(bar.into(), reserving(Some(Edge::Top), 48));

    let own = std::process::id();
    let row = |namespace: &str, pid: u32, layer: Option<&str>, y: i32, height: i32| {
        serde_json::json!({
            "output":"17", "namespace":namespace, "pid":pid, "layer":layer, "stack":2,
            "x":0, "y":y, "width":800, "height":height
        })
    };
    let rows = || {
        vec![
            row(wall, own, Some("background"), 0, 600),
            row(bar, own, Some("top"), 8, 40),
        ]
    };
    let publish = |shell: &mut Shell, rows: Vec<serde_json::Value>, glass: bool| {
        let state = serde_json::json!({
            "available":true, "surfaces":rows, "compositor_refraction":glass
        });
        shell.record_latest_service_state_at_identity(
            &service_update(interface, provider, state),
            identity,
        );
        shell.wallpaper_beneath_origin(bar)
    };

    assert_eq!(publish(&mut shell, rows(), false), Some((0.0, 8.0)));
    assert!(!shell.backdrop_frame(bar).compositor_glass);
    assert_eq!(
        publish(&mut shell, rows(), true),
        None,
        "compositor glass refracts the real desktop"
    );
    assert!(shell.backdrop_frame(bar).compositor_glass);
    let mut foreign = rows();
    foreign.push(row("other-wallpaper", own + 1, Some("background"), 0, 600));
    foreign[2]["stack"] = serde_json::json!(3);
    assert_eq!(publish(&mut shell, foreign.clone(), false), None);
    foreign[2]["stack"] = serde_json::json!(1);
    assert_eq!(
        publish(&mut shell, foreign, false),
        Some((0.0, 8.0)),
        "a wallpaper hidden under ours does not show through"
    );
    let mut widget = rows();
    widget.push(row("@test/widgets", own, Some("bottom"), 0, 100));
    assert_eq!(publish(&mut shell, widget, false), None);
    let mut unlevelled = rows();
    unlevelled[0]["layer"] = serde_json::Value::Null;
    assert_eq!(publish(&mut shell, unlevelled, false), None);
    let mut above = rows();
    above.push(row("overlay", own + 1, Some("overlay"), 0, 600));
    assert_eq!(publish(&mut shell, above, false), Some((0.0, 8.0)));
    let pixel = |x: i32| {
        let mut rows = rows();
        rows.push(serde_json::json!({
            "output":"17", "namespace":"inhibitor", "pid":own + 1, "layer":"bottom",
            "stack":1, "x":x, "y":8, "width":1, "height":1
        }));
        rows
    };
    assert_eq!(
        publish(&mut shell, pixel(799), false),
        Some((0.0, 8.0)),
        "a foreign layer under the transparent end of the bar is not read"
    );
    assert_eq!(publish(&mut shell, pixel(400), false), None);

    shell.surfaces.insert(
        bar.into(),
        SurfaceIntent {
            layer: Some(Layer::Bottom),
            ..reserving(Some(Edge::Top), 0)
        },
    );
    let mut below_windows = rows();
    below_windows[1]["layer"] = serde_json::json!("bottom");
    assert_eq!(
        publish(&mut shell, below_windows, false),
        Some((0.0, 8.0)),
        "nothing but lower layers can be under a bottom surface"
    );

    for unreserved in [
        reserving(Some(Edge::Top), 47),
        reserving(Some(Edge::Top), -1),
        reserving(None, 48),
    ] {
        shell.surfaces.insert(bar.into(), unreserved);
        assert_eq!(
            publish(&mut shell, rows(), false),
            None,
            "windows can lie beneath a surface that does not reserve its extent"
        );
    }
    shell
        .surfaces
        .insert(bar.into(), reserving(Some(Edge::Top), 48));
    shell.core.surfaces.get_mut(wall).unwrap().visible = false;
    assert_eq!(publish(&mut shell, rows(), false), None);
}

#[test]
fn accepted_state_keeps_its_blobs_until_a_replacement_is_accepted() {
    use mesh_core_resources::blob::{BlobFormat, BlobOwner, EncodedImageFormat, lookup_blob};
    let mut shell = Shell::new();
    let owner = BlobOwner::new();
    let png = BlobFormat::Encoded(EncodedImageFormat::Png);
    let accepted = owner.put(png, vec![1; 32]).unwrap();
    owner.publish([accepted.as_ref()]).unwrap();
    let state = |icon: &str| serde_json::json!({ "available": true, "items": [{ "icon": icon }] });
    assert!(shell.record_shell_service_state(&service_update(
        "acme.icons",
        "@acme/icons",
        state(accepted.as_ref()),
    )));

    let candidate = owner.put(png, vec![2; 32]).unwrap();
    owner.publish([candidate.as_ref()]).unwrap();
    owner.publish([candidate.as_ref()]).unwrap();
    assert!(
        lookup_blob(&accepted).is_some(),
        "candidates the shell never accepted cannot release the accepted state's blobs"
    );
    drop(owner);
    assert!(lookup_blob(&accepted).is_some());
    assert!(lookup_blob(&candidate).is_none());

    assert!(shell.record_shell_service_state(&service_update(
        "acme.icons",
        "@acme/icons",
        serde_json::json!({ "available": true, "items": [] }),
    )));
    assert!(lookup_blob(&accepted).is_none());
}

#[test]
fn a_prepared_frontend_receives_updates_published_after_it_was_seeded() {
    let mut shell = Shell::new();
    for (service, provider) in [("mesh.audio", "@mesh/audio"), ("mesh.apps", "@mesh/apps")] {
        shell
            .broadcast_service_event(service_update(
                service,
                provider,
                serde_json::json!({ "available": true, "count": 0 }),
            ))
            .unwrap();
    }
    let mut component = NamedComponent::new("@test/seed");
    shell.seed_frontend_services(&mut component).unwrap();
    component.seen.sort();
    assert_eq!(component.seen, ["mesh.apps", "mesh.audio"]);
    let seeded = shell.service_state_marks();

    // A kept provider publishes while the profile switch waits on candidates.
    shell
        .broadcast_service_event(service_update(
            "mesh.apps",
            "@mesh/apps",
            serde_json::json!({ "available": true, "count": 80 }),
        ))
        .unwrap();

    component.seen.clear();
    shell
        .seed_frontend_services_since(&mut component, &seeded)
        .unwrap();
    assert_eq!(component.seen, ["mesh.apps"]);
}

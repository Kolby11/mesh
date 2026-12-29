use super::common::*;
use super::*;

#[test]
fn latest_service_state_is_keyed_by_interface() {
    let mut shell = Shell::new();

    shell
        .broadcast_service_event(service_update(
            "audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0 }),
        ))
        .unwrap();

    assert!(shell.latest_service_state.contains_key("mesh.audio"));
    assert!(!shell.latest_service_state.contains_key("audio"));
    let latest = shell.latest_service_state.get("mesh.audio").unwrap();
    assert_eq!(latest.interface, "mesh.audio");
    assert_eq!(latest.state["percent"], serde_json::json!(42.0));
}

#[test]
fn service_delivery_index_routes_updates_without_scanning_unrelated_components() {
    let audio_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    })));
    let power_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["power".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    })));
    let fallback_summary = Arc::new(Mutex::new(None));
    let audio_state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let power_state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let fallback_state = Arc::new(Mutex::new(IndexedRecordingState::default()));

    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/audio-observer",
        audio_summary,
        Arc::clone(&audio_state),
    )));
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/power-observer",
        power_summary,
        Arc::clone(&power_state),
    )));
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/fallback-observer",
        fallback_summary,
        Arc::clone(&fallback_state),
    )));

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 55.0 }),
        ))
        .unwrap();

    assert_eq!(
        audio_state.lock().unwrap().observed,
        0,
        "indexed subscribers dispatch without repeating the observation gate"
    );
    assert_eq!(audio_state.lock().unwrap().handled.len(), 1);
    assert_eq!(
        power_state.lock().unwrap().observed,
        0,
        "summarized components for other services should not be scanned"
    );
    assert!(power_state.lock().unwrap().handled.is_empty());
    assert_eq!(
        fallback_state.lock().unwrap().observed,
        1,
        "unknown-summary components keep the legacy observation gate"
    );
    assert_eq!(fallback_state.lock().unwrap().handled.len(), 1);
}

#[test]
fn service_updates_are_cached_by_components_that_do_not_observe_them() {
    let audio_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    })));
    let idle_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        cached_update_services: vec!["audio".to_string()],
        ..Default::default()
    })));
    let audio_state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let idle_state = Arc::new(Mutex::new(IndexedRecordingState::default()));

    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/audio-observer",
        audio_summary,
        Arc::clone(&audio_state),
    )));
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/idle-surface",
        idle_summary,
        Arc::clone(&idle_state),
    )));

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 55.0 }),
        ))
        .unwrap();

    assert_eq!(audio_state.lock().unwrap().handled.len(), 1);
    assert!(
        audio_state.lock().unwrap().cached.is_empty(),
        "components that handle an update already own the payload"
    );
    assert!(
        idle_state.lock().unwrap().handled.is_empty(),
        "a surface that reads no audio field is not a delivery target"
    );
    assert_eq!(
        idle_state.lock().unwrap().cached.len(),
        1,
        "non-observing surfaces still cache the payload for runtimes created later"
    );
}

#[test]
fn service_delivery_index_routes_interface_events_by_name() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: Vec::new(),
        cached_update_services: Vec::new(),
        interface_events: vec![ServiceInterfaceEventSubscription {
            service: "audio".to_string(),
            event: "volume_changed".to_string(),
        }],
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/interface-observer",
        summary,
        Arc::clone(&state),
    )));

    shell
        .deliver_service_event(&ServiceEvent::InterfaceEvent {
            service: "mesh.audio".to_string(),
            source_module: "@mesh/pipewire-audio".to_string(),
            name: "device_changed".to_string(),
            payload: serde_json::json!({}),
        })
        .unwrap();
    shell
        .deliver_service_event(&ServiceEvent::InterfaceEvent {
            service: "mesh.audio".to_string(),
            source_module: "@mesh/pipewire-audio".to_string(),
            name: "volume_changed".to_string(),
            payload: serde_json::json!({ "percent": 70.0 }),
        })
        .unwrap();

    let state = state.lock().unwrap();
    assert_eq!(state.observed, 0);
    assert_eq!(state.handled.len(), 1);
    assert!(matches!(
        &state.handled[0],
        ServiceEvent::InterfaceEvent { name, .. } if name == "volume_changed"
    ));
}

#[test]
fn interface_event_observer_gate_uses_exact_subscriptions_and_preserves_fallbacks() {
    let theme_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: Vec::new(),
        cached_update_services: Vec::new(),
        interface_events: vec![ServiceInterfaceEventSubscription {
            service: "theme".to_string(),
            event: "ThemeChanged".to_string(),
        }],
        ..Default::default()
    })));
    let mut indexed = Shell::new();
    indexed.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/theme-observer",
        theme_summary,
        Arc::new(Mutex::new(IndexedRecordingState::default())),
    )));

    assert!(indexed.has_interface_event_observers("mesh.theme", "ThemeChanged"));
    assert!(!indexed.has_interface_event_observers("mesh.theme", "TokenChanged"));

    let mut fallback = Shell::new();
    fallback.register_component(Box::new(RecordingComponent::new(Arc::new(Mutex::new(
        Vec::new(),
    )))));
    assert!(fallback.has_interface_event_observers("mesh.theme", "TokenChanged"));
}

#[test]
fn service_delivery_index_deduplicates_component_subscriptions_when_rebuilt() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string(), "audio".to_string()],
        cached_update_services: vec!["power".to_string(), "power".to_string()],
        interface_events: vec![
            ServiceInterfaceEventSubscription {
                service: "audio".to_string(),
                event: "volume_changed".to_string(),
            },
            ServiceInterfaceEventSubscription {
                service: "audio".to_string(),
                event: "volume_changed".to_string(),
            },
        ],
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/duplicate-observer",
        summary,
        Arc::clone(&state),
    )));

    shell.rebuild_service_delivery_index_if_needed();

    assert_eq!(
        shell.service_delivery_index.update_services["audio"],
        vec![0]
    );
    assert_eq!(
        shell.service_delivery_index.cached_update_services["power"],
        vec![0]
    );
    assert_eq!(
        shell.service_delivery_index.interface_events["audio"]["volume_changed"],
        vec![0]
    );

    shell
        .deliver_service_event(&service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 70.0 }),
        ))
        .unwrap();
    shell
        .deliver_service_event(&ServiceEvent::InterfaceEvent {
            service: "mesh.audio".to_string(),
            source_module: "@mesh/pipewire-audio".to_string(),
            name: "volume_changed".to_string(),
            payload: serde_json::json!({ "percent": 70.0 }),
        })
        .unwrap();

    let state = state.lock().unwrap();
    assert_eq!(state.observed, 0);
    assert_eq!(
        state.handled.len(),
        2,
        "each indexed event kind should be delivered exactly once"
    );
}

#[test]
fn service_delivery_index_rebuilds_when_marked_dirty() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/dynamic-observer",
        Arc::clone(&summary),
        Arc::clone(&state),
    )));

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 55.0 }),
        ))
        .unwrap();
    *summary.lock().unwrap() = Some(ServiceObservationSummary {
        update_services: vec!["power".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    });
    shell.service_delivery_index.mark_dirty();
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 60.0 }),
        ))
        .unwrap();
    shell
        .broadcast_service_event(service_update(
            "mesh.power",
            "@mesh/upower-power",
            serde_json::json!({ "available": true, "percentage": 88.0 }),
        ))
        .unwrap();

    let state = state.lock().unwrap();
    assert_eq!(state.observed, 0);
    assert_eq!(state.handled.len(), 2);
    assert!(matches!(
        &state.handled[1],
        ServiceEvent::Updated { service, .. } if service == "mesh.power"
    ));
}

#[test]
#[ignore = "release-only service delivery index microbenchmark"]
fn service_delivery_index_beats_full_component_scan_benchmark() {
    const COMPONENTS: usize = 256;
    const ITERATIONS: usize = 20_000;

    let mut shell = Shell::new();
    let mut states = Vec::new();
    for index in 0..COMPONENTS {
        let service = if index == 17 { "audio" } else { "power" };
        let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
            update_services: vec![service.to_string()],
            cached_update_services: Vec::new(),
            interface_events: Vec::new(),
            ..Default::default()
        })));
        let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
        states.push(Arc::clone(&state));
        shell.register_component(Box::new(IndexedRecordingComponent::new(
            &format!("@test/indexed-observer-{index:03}"),
            summary,
            state,
        )));
    }
    let event = service_update(
        "mesh.audio",
        "@mesh/pipewire-audio",
        serde_json::json!({ "available": true, "percent": 55.0 }),
    );

    let old_started = Instant::now();
    let mut old_hits = 0usize;
    for _ in 0..ITERATIONS {
        for runtime in &mut shell.components {
            if runtime
                .component
                .observes_service_event(std::hint::black_box(&event))
            {
                let _ = runtime.component.handle_service_event(&event).unwrap();
                old_hits += 1;
            }
        }
    }
    let old_elapsed = old_started.elapsed();

    shell.service_delivery_index.mark_dirty();
    shell.rebuild_service_delivery_index_if_needed();
    let new_started = Instant::now();
    for _ in 0..ITERATIONS {
        let _ = shell
            .deliver_service_event(std::hint::black_box(&event))
            .unwrap();
    }
    let new_elapsed = new_started.elapsed();
    let speedup = old_elapsed.as_secs_f64() / new_elapsed.as_secs_f64();
    let delivered_total: usize = states
        .iter()
        .map(|state| state.lock().unwrap().handled.len())
        .sum();

    eprintln!(
        "service delivery scan: old={old_elapsed:?} indexed={new_elapsed:?} speedup={speedup:.3}x old_hits={old_hits} delivered_total={delivered_total}"
    );
    assert_eq!(old_hits, ITERATIONS);
    assert_eq!(delivered_total, ITERATIONS * 2);
    assert!(
        speedup >= 5.0,
        "indexed delivery should be at least 5x faster than a full component scan, measured {speedup:.3}x"
    );
}

struct SharedPayloadProbe {
    received: Arc<Mutex<Vec<Arc<serde_json::Value>>>>,
}

impl super::types::ShellComponent for SharedPayloadProbe {
    fn id(&self) -> &str {
        "@test/shared-payload-probe"
    }

    fn surface_id(&self) -> &str {
        "@test/shared-payload-probe"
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

    fn handle_shared_service_update(
        &mut self,
        _event: &ServiceEvent,
        _generation: u64,
        payload: &mesh_core_frontend_shell_adapter::SharedServicePayload,
    ) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        self.received.lock().unwrap().push(Arc::clone(&payload.value));
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<super::types::CoreRequest>, super::types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        false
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

    fn theme_changed(&mut self) -> Result<(), super::types::ComponentError> {
        Ok(())
    }
}

#[test]
fn admitted_service_updates_share_the_stored_snapshot_with_recipients() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(SharedPayloadProbe {
        received: Arc::clone(&received),
    }));

    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 42.0 }),
        ))
        .unwrap();
    shell.replay_cached_service_events().unwrap();

    let stored = Arc::clone(&shell.latest_service_state["mesh.audio"].state);
    let received = received.lock().unwrap();
    assert_eq!(received.len(), 2);
    assert!(
        received.iter().all(|payload| Arc::ptr_eq(payload, &stored)),
        "recipients must share the shell's stored snapshot rather than a copy"
    );
    assert_eq!(stored["percent"], serde_json::json!(42.0));
}

/// The per-update work that sharing the stored snapshot removes: building
/// the recipients' payload by copying the event versus sharing the snapshot
/// the shell already stored. Both include the fingerprint.
#[test]
#[ignore = "release comparison of shared service payload construction"]
fn shared_service_payload_construction_profile() {
    use mesh_core_frontend_shell_adapter::SharedServicePayload;
    const ITERATIONS: usize = 2_000;

    for (label, payload) in [
        ("apps 160 installed", glass_apps_payload(160, 3)),
        (
            "visualizer 32 bars",
            serde_json::json!({
                "available": true,
                "active": true,
                "bars": (0..32).map(|bar| bar as f64 / 32.0).collect::<Vec<_>>(),
            }),
        ),
    ] {
        let stored = Arc::new(payload.clone());
        for round in 0..5 {
            let started = thread_cpu_time();
            for _ in 0..ITERATIONS {
                std::hint::black_box(SharedServicePayload::new(std::hint::black_box(&payload)));
            }
            let copied = thread_cpu_time() - started;
            let started = thread_cpu_time();
            for _ in 0..ITERATIONS {
                std::hint::black_box(SharedServicePayload::from_shared(Arc::clone(
                    std::hint::black_box(&stored),
                )));
            }
            let shared = thread_cpu_time() - started;
            eprintln!(
                "{label} round {round}: copy+fingerprint {:.2} us, share+fingerprint {:.2} us",
                copied.as_secs_f64() * 1e6 / ITERATIONS as f64,
                shared.as_secs_f64() * 1e6 / ITERATIONS as f64,
            );
        }
    }
}

/// The shipped Glass profile mounted with suppressed backends, its hidden
/// surfaces prewarmed so each has a retained tree and its embedded runtimes.
fn mounted_glass_profile(dir: &Path) -> Shell {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let mut graph: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("config/module.json")).unwrap()).unwrap();
    graph["mesh"]["modulesDir"] =
        std::path::PathBuf::from("../".repeat(dir.ancestors().count() - 1))
            .join(root.strip_prefix("/").unwrap())
            .join("modules")
            .to_string_lossy()
            .into_owned()
            .into();
    std::fs::write(dir.join("module.json"), serde_json::to_vec(&graph).unwrap()).unwrap();
    std::fs::create_dir_all(dir.join("profiles")).unwrap();
    std::fs::copy(
        root.join("config/profiles/glass.json"),
        dir.join("profiles/glass.json"),
    )
    .unwrap();
    std::fs::write(dir.join("active-profile"), "glass\n").unwrap();
    let mut shell = Shell::new();
    shell.replay = Some(super::super::replay_hooks::ReplayHarness {
        suppress_backends: true,
        driver: Box::new(|_| super::super::replay_hooks::ReplayStep { wake_at: None }),
        wake_at: None,
    });
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.render_components().unwrap();
    while shell.prewarm_hidden_surface().unwrap() {}
    shell.render_components().unwrap();
    shell
}

fn glass_apps_payload(installed: usize, focused: usize) -> serde_json::Value {
    let app = |index: usize, pinned: bool, running: bool| {
        serde_json::json!({
            "id": format!("org.example.App{index:03}"),
            "name": format!("Application {index:03}"),
            "icon": format!("org.example.app{index:03}"),
            "pinned": pinned,
            "running": running,
            "focused": running && index == focused,
            "windows": if running { 1 } else { 0 },
        })
    };
    serde_json::json!({
        "available": true,
        "apps": (0..12).map(|index| app(index, index < 8, index % 2 == 0)).collect::<Vec<_>>(),
        "installed": (0..installed).map(|index| app(index, false, false)).collect::<Vec<_>>(),
    })
}

fn thread_cpu_time() -> std::time::Duration {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a valid out-pointer for the duration of the call.
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
    assert_eq!(status, 0);
    std::time::Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

fn glass_visualizer_update(tick: usize) -> ServiceEvent {
    let bars: Vec<f64> = (0..32)
        .map(|bar| ((tick * 7 + bar * 13) % 100) as f64 / 100.0)
        .collect();
    service_update(
        "mesh.visualizer",
        "@mesh/cava-visualizer",
        serde_json::json!({ "available": true, "active": true, "bars": bars }),
    )
}

/// Release profile of service delivery on the shipped Glass profile: a
/// 32-bar visualizer stream (glass-widgets visible, dashboard hidden) and an
/// apps snapshot with 160 installed entries. Each update is followed by an
/// untimed render so visible components do not accumulate dirty state.
/// Times are shell-thread CPU time, so concurrent raster workers and other
/// processes do not inflate them.
#[test]
#[ignore = "release profile of service delivery on the shipped Glass profile"]
fn glass_service_delivery_profile() {
    const ROUNDS: usize = 5;
    const VISUALIZER_UPDATES: usize = 400;
    const APPS_UPDATES: usize = 200;

    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_glass_profile(dir.path());
    let hidden: Vec<bool> = shell
        .components
        .iter()
        .map(|runtime| {
            !runtime.quarantined
                && shell
                    .core
                    .surfaces
                    .get(&runtime.surface_id)
                    .is_some_and(|surface| !surface.visible)
        })
        .collect();
    let apps_payload_bytes = serde_json::to_vec(&glass_apps_payload(160, 0)).unwrap().len();
    eprintln!(
        "glass delivery: {} components, {} hidden, apps payload {apps_payload_bytes} bytes",
        shell.components.len(),
        hidden.iter().filter(|hidden| **hidden).count(),
    );

    let mut tick = 0usize;
    for round in 0..ROUNDS {
        let mut visualizer = std::time::Duration::ZERO;
        for _ in 0..VISUALIZER_UPDATES {
            tick += 1;
            let event = glass_visualizer_update(tick);
            let started = thread_cpu_time();
            let requests = shell.broadcast_service_event(event).unwrap();
            visualizer += thread_cpu_time() - started;
            shell.enqueue_effects(requests);
            shell.render_components().unwrap();
        }
        let mut apps = std::time::Duration::ZERO;
        for update in 0..APPS_UPDATES {
            let event = service_update(
                "mesh.apps",
                "@mesh/hyprland-apps",
                glass_apps_payload(160, update % 12),
            );
            let started = thread_cpu_time();
            let requests = shell.broadcast_service_event(event).unwrap();
            apps += thread_cpu_time() - started;
            shell.enqueue_effects(requests);
            shell.render_components().unwrap();
        }
        eprintln!(
            "round {round}: visualizer {:.2} us/update over {VISUALIZER_UPDATES}; apps {:.2} us/update over {APPS_UPDATES}",
            visualizer.as_secs_f64() * 1e6 / VISUALIZER_UPDATES as f64,
            apps.as_secs_f64() * 1e6 / APPS_UPDATES as f64,
        );
    }

    // Attribute one delivery to its parts, replaying `deliver_service_event`
    // with the generation it would pass.
    const BREAKDOWN: usize = 200;
    for service in ["mesh.visualizer", "mesh.apps"] {
        let count = shell.components.len();
        let mut handled = vec![std::time::Duration::ZERO; count];
        let mut settled = vec![std::time::Duration::ZERO; count];
        let mut record_cost = std::time::Duration::ZERO;
        let mut shared_cost = std::time::Duration::ZERO;
        let mut clone_cost = std::time::Duration::ZERO;
        for update in 0..BREAKDOWN {
            tick += 1;
            let event = if service == "mesh.apps" {
                service_update(service, "@mesh/hyprland-apps", glass_apps_payload(160, update % 12))
            } else {
                glass_visualizer_update(tick)
            };
            let event = shell.normalize_service_event(event);
            let started = thread_cpu_time();
            assert!(shell.record_shell_service_state(&event));
            record_cost += thread_cpu_time() - started;
            shell.rebuild_service_delivery_index_if_needed();
            let generation = shell.latest_service_state[service].generation;
            let ServiceEvent::Updated { payload, .. } = &event else {
                unreachable!()
            };
            let started = thread_cpu_time();
            std::hint::black_box(payload.clone());
            clone_cost += thread_cpu_time() - started;
            let started = thread_cpu_time();
            let shared = mesh_core_frontend_shell_adapter::SharedServicePayload::new(payload);
            shared_cost += thread_cpu_time() - started;
            for (index, runtime) in shell.components.iter_mut().enumerate() {
                let started = thread_cpu_time();
                if runtime.component.observes_service_event(&event) {
                    let _ = runtime
                        .component
                        .handle_shared_service_update(&event, generation, &shared)
                        .unwrap();
                } else {
                    runtime
                        .component
                        .cache_shared_service_update(&event, generation, &shared);
                }
                handled[index] += thread_cpu_time() - started;
                if hidden[index] {
                    let started = thread_cpu_time();
                    let _ = runtime.component.settle_effects_offscreen().unwrap();
                    settled[index] += thread_cpu_time() - started;
                }
            }
            shell.render_components().unwrap();
        }
        let per = |total: std::time::Duration| total.as_secs_f64() * 1e6 / BREAKDOWN as f64;
        eprintln!(
            "{service} breakdown: record {:.2} us; payload clone {:.2} us; shared payload {:.2} us; handlers {:.2} us; hidden settle {:.2} us",
            per(record_cost),
            per(clone_cost),
            per(shared_cost),
            per(handled.iter().sum()),
            per(settled.iter().sum()),
        );
        for (index, runtime) in shell.components.iter().enumerate() {
            eprintln!(
                "  {:<40} hidden={:<5} handle {:>9.2} us settle {:>7.2} us",
                runtime.surface_id,
                hidden[index],
                per(handled[index]),
                per(settled[index]),
            );
        }
    }
}

#[test]
fn hidden_surfaces_run_their_effects_once_for_the_updates_of_a_turn() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/hidden-observer",
        summary,
        Arc::clone(&state),
    )));
    shell
        .core
        .surfaces
        .get_mut("@test/hidden-observer")
        .unwrap()
        .visible = false;
    for percent in [10.0, 11.0, 12.0] {
        shell
            .broadcast_service_event(service_update(
                "mesh.audio",
                "@mesh/pipewire-audio",
                serde_json::json!({ "available": true, "percent": percent }),
            ))
            .unwrap();
    }
    assert_eq!(state.lock().unwrap().handled.len(), 3);
    assert_eq!(state.lock().unwrap().settled_offscreen, 0);
    assert!(shell.next_runtime_sleep(false).is_zero());

    shell.process_effects();
    assert_eq!(state.lock().unwrap().settled_offscreen, 1);
    shell.process_effects();
    assert_eq!(state.lock().unwrap().settled_offscreen, 1);
}

#[test]
fn a_retiring_surface_receives_no_service_updates() {
    let summary = ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        ..Default::default()
    };
    let mut shell = Shell::new();
    let states = ["@test/retiring", "@test/current"].map(|id| {
        let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
        shell.register_component(Box::new(IndexedRecordingComponent::new(
            id,
            Arc::new(Mutex::new(Some(summary.clone()))),
            Arc::clone(&state),
        )));
        state
    });
    shell.components[0].pinned_theme = Some(Arc::new(shell.theme.active().clone()));
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 10.0 }),
        ))
        .unwrap();
    assert!(states[0].lock().unwrap().handled.is_empty());
    assert_eq!(states[1].lock().unwrap().handled.len(), 1);
}

#[test]
fn one_component_service_handler_failure_does_not_stop_delivery_to_others() {
    let audio_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    })));
    let other_summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        cached_update_services: Vec::new(),
        interface_events: Vec::new(),
        ..Default::default()
    })));
    let failing_state = Arc::new(Mutex::new(IndexedRecordingState {
        fail_handling: true,
        ..IndexedRecordingState::default()
    }));
    let healthy_state = Arc::new(Mutex::new(IndexedRecordingState::default()));

    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/failing-observer",
        audio_summary,
        Arc::clone(&failing_state),
    )));
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/healthy-observer",
        other_summary,
        Arc::clone(&healthy_state),
    )));

    // Must not propagate the failing component's error out of delivery: the
    // whole shell must not go down because one component's handler broke.
    let requests = shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 10.0 }),
        ))
        .expect("one component's handler failure must not fail delivery for the others");
    assert!(requests.is_empty());

    assert!(
        failing_state.lock().unwrap().handled.is_empty(),
        "the failing component must not have recorded a successful handle"
    );
    assert_eq!(
        healthy_state.lock().unwrap().handled.len(),
        1,
        "an unrelated component must still receive the event"
    );

    let diagnosed = shell
        .diagnostics
        .snapshot()
        .iter()
        .flat_map(|module| module.instances.iter())
        .flat_map(|instance| instance.issues.iter())
        .any(|issue| {
            issue.issue_code.contains("service_event_delivery")
                && issue.module_id == "@test/failing-observer"
        });
    assert!(
        diagnosed,
        "the failing component's handler error must be recorded as a diagnosable issue"
    );

    // Repeated boundary failures are contained and eventually quarantine only
    // the broken component. A healthy sibling continues receiving updates.
    for percent in [11.0, 12.0] {
        let requests = shell
            .broadcast_service_event(service_update(
                "mesh.audio",
                "@mesh/pipewire-audio",
                serde_json::json!({ "available": true, "percent": percent }),
            ))
            .expect("repeated component failures must remain contained");
        assert!(requests.is_empty());
    }
    assert!(shell.components[0].quarantined);
    let healthy_before = healthy_state.lock().unwrap().handled.len();
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            serde_json::json!({ "available": true, "percent": 11.0 }),
        ))
        .expect("a quarantined component must not stop sibling delivery");
    assert_eq!(
        healthy_state.lock().unwrap().handled.len(),
        healthy_before + 1,
        "healthy sibling should continue after quarantine"
    );
}

#[test]
fn a_component_that_recovers_by_a_reload_receives_the_updates_it_missed() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: vec!["audio".to_string()],
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/recovering",
        summary,
        Arc::clone(&state),
    )));
    for _ in 0..crate::shell::types::COMPONENT_FAILURES_BEFORE_QUARANTINE {
        shell.contain_component_failure(0, "tick", "injected failure");
    }
    let payload = serde_json::json!({ "available": true, "percent": 11.0 });
    shell
        .broadcast_service_event(service_update(
            "mesh.audio",
            "@mesh/pipewire-audio",
            payload.clone(),
        ))
        .unwrap();
    assert!(state.lock().unwrap().handled.is_empty());

    let source = tempfile::NamedTempFile::new().unwrap();
    shell.components[0].source_paths = vec![(source.path().to_path_buf(), None)];
    shell.next_frontend_reload_check = std::time::Instant::now();
    shell.reload_frontend_components_if_changed().unwrap();

    assert!(!shell.components[0].quarantined);
    assert!(state.lock().unwrap().handled.iter().any(|event| matches!(
        event,
        ServiceEvent::Updated { service, payload: seen, .. }
            if service == "mesh.audio" && *seen == payload
    )));
}

fn demand_component(
    shell: &mut Shell,
    id: &str,
    visible: bool,
    summary: Option<ServiceObservationSummary>,
) -> Arc<Mutex<Option<ServiceObservationSummary>>> {
    let summary = Arc::new(Mutex::new(summary));
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        id,
        Arc::clone(&summary),
        Arc::new(Mutex::new(IndexedRecordingState::default())),
    )));
    shell.core.surfaces.get_mut(id).unwrap().visible = visible;
    summary
}

fn template_reader(service: &str) -> Option<ServiceObservationSummary> {
    Some(ServiceObservationSummary {
        update_services: vec![service.to_string()],
        foreground_services: vec![service.to_string()],
        ..Default::default()
    })
}

#[test]
fn template_reads_hold_demand_only_while_their_surface_is_visible() {
    let mut shell = Shell::new();
    demand_component(
        &mut shell,
        "@test/settings",
        false,
        template_reader("network-details"),
    );
    shell.update_service_demand();
    let demand = shell.service_demand_receiver("mesh.network-details");
    assert!(!*demand.borrow(), "a hidden template reader is not a consumer");

    shell
        .set_surface_visibility_now("@test/settings".into(), true)
        .unwrap();
    assert!(*demand.borrow(), "showing the surface raises demand at once");

    shell
        .set_surface_visibility_now("@test/settings".into(), false)
        .unwrap();
    let hidden_at = std::time::Instant::now();
    shell.update_service_demand_at(hidden_at + std::time::Duration::from_secs(9));
    assert!(*demand.borrow(), "falling demand waits for the grace period");
    assert!(shell.service_demand_deadline().is_some());
    shell.update_service_demand_at(hidden_at + std::time::Duration::from_secs(11));
    assert!(!*demand.borrow(), "demand falls once the grace period passes");
    assert!(shell.service_demand_deadline().is_none());

    shell
        .set_surface_visibility_now("@test/settings".into(), true)
        .unwrap();
    assert!(*demand.borrow());
    shell
        .set_surface_visibility_now("@test/settings".into(), false)
        .unwrap();
    shell
        .set_surface_visibility_now("@test/settings".into(), true)
        .unwrap();
    shell.update_service_demand_at(hidden_at + std::time::Duration::from_secs(30));
    assert!(*demand.borrow(), "reopening within the grace period keeps demand");
}

#[test]
fn hidden_background_readers_and_event_subscribers_hold_demand() {
    let mut shell = Shell::new();
    demand_component(
        &mut shell,
        "@test/osd",
        false,
        Some(ServiceObservationSummary {
            update_services: vec!["brightness".to_string()],
            background_services: vec!["brightness".to_string()],
            ..Default::default()
        }),
    );
    demand_component(
        &mut shell,
        "@test/notifications",
        false,
        Some(ServiceObservationSummary {
            update_services: vec!["time".to_string()],
            interface_events: vec![ServiceInterfaceEventSubscription {
                service: "time".to_string(),
                event: "TimezoneChanged".to_string(),
            }],
            ..Default::default()
        }),
    );
    demand_component(
        &mut shell,
        "@test/legacy",
        false,
        Some(ServiceObservationSummary {
            update_services: vec!["system".to_string()],
            ..Default::default()
        }),
    );
    shell.update_service_demand();
    for interface in ["mesh.brightness", "mesh.time", "mesh.system"] {
        assert!(
            *shell.service_demand_receiver(interface).borrow(),
            "{interface} keeps a hidden consumer"
        );
    }
    let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
    shell.update_service_demand_at(later);
    let report = shell.service_demand_report();
    let holders = |service: &str| {
        report
            .iter()
            .find(|(name, _, _)| name == service)
            .map(|(_, active, holders)| {
                (
                    *active,
                    holders
                        .iter()
                        .map(|holder| (holder.holder.clone(), holder.reason.as_str()))
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap()
    };
    assert_eq!(
        holders("brightness"),
        (true, vec![("@test/osd".to_string(), "background_read")])
    );
    assert_eq!(
        holders("time"),
        (
            true,
            vec![("@test/notifications".to_string(), "event_subscription")]
        )
    );
    assert_eq!(
        holders("system"),
        (true, vec![("@test/legacy".to_string(), "background_read")]),
        "an unclassified read counts as a background read"
    );
}

#[test]
fn quarantined_components_hold_no_demand_and_unsummarized_ones_hold_all() {
    let mut shell = Shell::new();
    demand_component(
        &mut shell,
        "@test/broken",
        true,
        template_reader("network-details"),
    );
    shell.components[0].quarantined = true;
    shell.update_service_demand();
    let network = shell.service_demand_receiver("mesh.network-details");
    assert!(!*network.borrow(), "a quarantined reader is not a consumer");

    let unsummarized = demand_component(&mut shell, "@test/unknown", false, None);
    shell.update_service_demand();
    assert!(*network.borrow(), "a component without a summary may read anything");
    assert!(*shell.service_demand_receiver("mesh.wallpapers").borrow());

    *unsummarized.lock().unwrap() = Some(ServiceObservationSummary::default());
    shell.service_delivery_index.mark_dirty();
    let now = std::time::Instant::now();
    shell.update_service_demand_at(now);
    shell.update_service_demand_at(now + std::time::Duration::from_secs(11));
    assert!(!*network.borrow());
}

#[test]
fn core_rust_consumers_pin_their_interfaces() {
    let mut shell = Shell::new();
    shell.update_service_demand();
    let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
    shell.update_service_demand_at(later);
    assert!(*shell.service_demand_receiver("mesh.audio").borrow());
    assert!(
        *shell
            .service_demand_receiver(crate::shell::surface_geometry::INTERFACE)
            .borrow()
    );
    assert!(!*shell.service_demand_receiver("mesh.hardware").borrow());
}

#[test]
fn every_service_starts_with_demand_before_consumers_report() {
    let mut shell = Shell::new();
    let demand = shell.service_demand_receiver("mesh.hardware");
    assert!(*demand.borrow());
    let now = std::time::Instant::now();
    shell.update_service_demand_at(now);
    assert!(*demand.borrow(), "falling demand still waits for the grace period");
    shell.update_service_demand_at(now + std::time::Duration::from_secs(11));
    assert!(!*demand.borrow());
}

/// A track change while the dashboard is closed must show when it reopens.
#[test]
fn reopened_dashboard_shows_the_track_that_changed_while_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_glass_profile(dir.path());
    let media = |title: &str| {
        service_update(
            "mesh.media",
            "@mesh/mpris-media",
            serde_json::json!({
                "available": true,
                "title": title,
                "artist": "Test Artist",
                "album": "",
                "art_path": "",
                "player": "test",
                "playback_state": "playing",
                "position": 0.0,
                "length": 200.0,
                "updated_at": 0.0,
            }),
        )
    };
    let dashboard = shell
        .components
        .iter()
        .position(|runtime| runtime.surface_id.starts_with("@mesh/glass-dashboard"))
        .expect("the Glass profile mounts the dashboard");
    let surface_id = shell.components[dashboard].surface_id.clone();
    let requests = shell.broadcast_service_event(media("First Track")).unwrap();
    shell.enqueue_effects(requests);
    for request in [
        CoreRequest::ShowSurface { surface_id: surface_id.clone() },
        CoreRequest::HideSurface { surface_id: surface_id.clone() },
    ] {
        let mut emitted = shell.apply_request(request).unwrap();
        shell.drain_requests(&mut emitted).unwrap();
        for _ in 0..4 {
            shell.render_components().unwrap();
        }
    }
    let requests = shell.broadcast_service_event(media("Second Track")).unwrap();
    shell.enqueue_effects(requests);
    for _ in 0..4 {
        shell.render_components().unwrap();
    }
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface { surface_id })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();
    shell.render_components().unwrap();
    let tree = shell.components[dashboard]
        .component
        .last_widget_tree()
        .expect("the shown dashboard has a tree");
    assert!(
        format!("{tree:?}").contains("Second Track"),
        "the dashboard player shows the track from before it was opened"
    );
}

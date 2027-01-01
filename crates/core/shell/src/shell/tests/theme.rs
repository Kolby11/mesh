use super::common::*;
use super::*;

/// The complete theme document behind `snapshot`, read page by page.
fn read_theme_details(
    shell: &mut Shell,
    snapshot: &serde_json::Value,
    read: &mesh_core_capability::CapabilitySet,
) -> serde_json::Value {
    let mut offset = 0;
    let mut text = String::new();
    loop {
        let page = shell.dispatch_service_command(
            "mesh.theme",
            "read_details",
            &serde_json::json!({
                "revision": snapshot["details"]["revision"],
                "offset": offset,
                "limit": 4096,
            }),
            "@test/details",
            read,
        );
        assert_eq!(page["ok"], true, "{page}");
        assert!(serde_json::to_vec(&page).unwrap().len() < 32 * 1024);
        text.push_str(page["data"].as_str().unwrap());
        let Some(next) = page["next_offset"].as_u64() else {
            return serde_json::from_str(&text).unwrap();
        };
        offset = next;
    }
}

#[test]
fn theme_font_catalog_is_paged_and_read_authorized() {
    let _lock = settings_env_lock();
    let mut shell = Shell::new();
    shell.discover_modules();
    let catalog = Arc::make_mut(&mut Arc::make_mut(&mut shell.resource_snapshot).host_catalog);
    catalog.font_families = (0..1200)
        .map(|index| mesh_core_resources::SystemFontFamily {
            name: format!("Installed Font Family {index:04}"),
            face_count: 12,
            monospace: index % 3 == 0,
        })
        .collect();
    let read = mesh_core_capability::CapabilitySet::from_ids(["theme.read"]);
    // The shipped graph's state is over the inline limit, which drops
    // `system_resources` from the snapshot; the full document keeps it.
    let snapshot = shell.authoritative_theme_service_payload();
    let state = read_theme_details(&mut shell, &snapshot, &read);
    let font_bytes = serde_json::to_vec(&state["system_resources"]["font_families"])
        .unwrap()
        .len();
    assert!(
        font_bytes < 4 * 1024,
        "initial font page is {font_bytes} bytes"
    );
    assert_eq!(
        state["system_resources"]["font_families"]
            .as_array()
            .unwrap()
            .len(),
        24
    );
    assert_eq!(state["system_resources"]["font_total"], 1200);
    let mut offset = 0;
    let mut names = Vec::new();
    loop {
        let page = shell.dispatch_service_command(
            "mesh.theme",
            "list_font_families",
            &serde_json::json!({"offset":offset,"limit":1000}),
            "@test/fonts",
            &read,
        );
        assert_eq!(page["ok"], true, "{page}");
        assert_eq!(page["revision"], state["system_resources"]["font_revision"]);
        let families = page["families"].as_array().unwrap();
        assert!(families.len() <= 24);
        names.extend(
            families
                .iter()
                .map(|family| family["name"].as_str().unwrap().to_owned()),
        );
        let Some(next) = page["next_offset"].as_u64() else {
            break;
        };
        offset = next;
    }
    assert_eq!(names.len(), 1200);
    assert_eq!(names[1199], "Installed Font Family 1199");
    let denied = shell.dispatch_service_command(
        "mesh.theme",
        "list_font_families",
        &serde_json::json!({}),
        "@test/fonts",
        &mesh_core_capability::CapabilitySet::default(),
    );
    assert_eq!(denied["error"], "capability_denied");
    let empty = shell.list_theme_font_families(&serde_json::json!({"offset":u64::MAX}));
    assert_eq!(empty["families"], serde_json::json!([]));
    assert!(empty["next_offset"].is_null());
    Arc::make_mut(&mut Arc::make_mut(&mut shell.resource_snapshot).host_catalog).revision += 1;
    let revised = shell.list_theme_font_families(&serde_json::json!({}));
    assert_ne!(
        revised["revision"],
        state["system_resources"]["font_revision"]
    );
}

#[test]
fn provider_theme_update_is_accepted_through_the_generic_state_path() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), slot);

    shell.sync_theme_service_state().unwrap();
    let mut payload = shell.latest_service_state["mesh.theme"].state.as_ref().clone();
    payload["current"] = serde_json::json!("mesh-default-light");
    payload["theme_id"] = serde_json::json!("mesh-default-light");
    payload["is_dark"] = serde_json::json!(false);
    shell
        .broadcast_service_event(service_update("mesh.theme", "@mesh/shell-theme", payload))
        .unwrap();

    assert!(!seen_events.lock().unwrap().is_empty());
    assert_eq!(
        shell.latest_service_state["mesh.theme"].provider_id,
        "@mesh/shell-theme"
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["current"],
        serde_json::json!(shell.theme.active().id)
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["is_dark"],
        serde_json::json!(
            shell
                .theme
                .active_snapshot()
                .color_scheme
                .eq_ignore_ascii_case("dark")
        )
    );
    shell
        .broadcast_backend_interface_event(
            "mesh.theme".into(),
            "@mesh/shell-theme".into(),
            "ThemeChanged".into(),
            serde_json::json!({
                "theme_id": "spoofed-dark",
                "mode": "spoofed",
                "color_scheme": "dark",
                "contrast": "low",
                "revision": "spoofed",
                "durable_revision": "spoofed",
                "tokens": {},
                "provenance": {},
                "changed_tokens": []
            }),
        )
        .unwrap();
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["current"],
        serde_json::json!(shell.theme.active().id)
    );
}

#[test]
fn theme_snapshot_is_published_by_the_shell() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), slot);

    shell.sync_theme_service_state().unwrap();

    assert_eq!(
        shell.latest_service_state["mesh.theme"].provider_id,
        "@mesh/shell-theme"
    );
}

#[test]
fn theme_revision_events_mirror_the_rendered_snapshot_and_token_delta() {
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));

    shell.sync_theme_service_state().unwrap();
    shell.theme.update_active(|theme| {
        theme.set_render_metadata("sunset", "light", "high");
        theme.set_token(
            "color.primary",
            mesh_core_theme::TokenValue::String("#123456".into()),
            mesh_core_theme::ThemeProvenance::UserOverride,
        );
    });
    shell.sync_theme_service_state().unwrap();

    let state = shell.latest_service_state["mesh.theme"].state.clone();
    let events = seen_events.lock().unwrap();
    let theme_event = events.iter().find_map(|event| match event {
        ServiceEvent::InterfaceEvent { name, payload, .. } if name == "ThemeChanged" => {
            Some(payload)
        }
        _ => None,
    });
    let theme_event = theme_event.expect("theme changes must publish a named event");
    assert_eq!(theme_event["theme_id"], state["theme_id"]);
    assert_eq!(theme_event["mode"], serde_json::json!("sunset"));
    assert_eq!(theme_event["color_scheme"], serde_json::json!("light"));
    assert_eq!(theme_event["contrast"], serde_json::json!("high"));
    assert_eq!(theme_event["revision"], state["revision"]);
    assert_eq!(
        theme_event["changed_tokens"][0]["name"],
        serde_json::json!("color.primary")
    );
    assert_eq!(
        theme_event["changed_tokens"][0]["provenance"],
        serde_json::json!("UserOverride")
    );

    let token_event = events.iter().find_map(|event| match event {
        ServiceEvent::InterfaceEvent { name, payload, .. }
            if name == "TokenChanged" && payload["name"] == "color.primary" =>
        {
            Some(payload)
        }
        _ => None,
    });
    let token_event = token_event.expect("changed tokens must publish individual events");
    assert_eq!(token_event["revision"], state["revision"]);
    assert_eq!(token_event["value"], serde_json::json!("#123456"));
}

#[test]
fn theme_revision_skips_individual_token_events_without_a_subscriber() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: Vec::new(),
        cached_update_services: Vec::new(),
        interface_events: vec![ServiceInterfaceEventSubscription {
            service: "theme".to_string(),
            event: "ThemeChanged".to_string(),
        }],
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/theme-revision-observer",
        summary,
        Arc::clone(&state),
    )));

    shell.sync_theme_service_state().unwrap();
    shell.theme.update_active(|theme| {
        theme.set_token(
            "color.primary",
            mesh_core_theme::TokenValue::String("#123456".into()),
            mesh_core_theme::ThemeProvenance::UserOverride,
        );
    });
    shell.sync_theme_service_state().unwrap();

    let state = state.lock().unwrap();
    assert!(state.handled.iter().any(
        |event| matches!(event, ServiceEvent::InterfaceEvent { name, .. } if name == "ThemeChanged")
    ));
    assert!(!state.handled.iter().any(
        |event| matches!(event, ServiceEvent::InterfaceEvent { name, .. } if name == "TokenChanged")
    ));
}

// cargo test -p mesh-core-shell --release -- unsubscribed_theme_token_event_gate_beats_fanout --ignored --nocapture
#[test]
#[ignore = "release-only unsubscribed theme-token event benchmark"]
fn unsubscribed_theme_token_event_gate_beats_fanout() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: Vec::new(),
        cached_update_services: Vec::new(),
        interface_events: vec![ServiceInterfaceEventSubscription {
            service: "theme".to_string(),
            event: "ThemeChanged".to_string(),
        }],
        ..Default::default()
    })));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/theme-benchmark-observer",
        summary,
        Arc::new(Mutex::new(IndexedRecordingState::default())),
    )));
    assert!(!shell.has_interface_event_observers("mesh.theme", "TokenChanged"));

    const BATCHES: usize = 100;
    const TOKENS: usize = 215;
    let started = std::time::Instant::now();
    for batch in 0..BATCHES {
        for token in 0..TOKENS {
            shell
                .broadcast_shell_interface_event(
                    "mesh.theme",
                    "TokenChanged",
                    serde_json::json!({
                        "theme_id": "@mesh/benchmark",
                        "mode": "dark",
                        "name": format!("color.token-{token}"),
                        "value": format!("#{:06x}", token),
                        "provenance": "ThemePack",
                        "revision": batch.to_string(),
                    }),
                )
                .unwrap();
        }
    }
    let forced_fanout = started.elapsed();

    let started = std::time::Instant::now();
    for _ in 0..BATCHES {
        if shell.has_interface_event_observers("mesh.theme", "TokenChanged") {
            std::hint::black_box(TOKENS);
        }
    }
    let subscriber_gate = started.elapsed();

    eprintln!(
        "unsubscribed theme token events: forced={forced_fanout:?} gated={subscriber_gate:?}"
    );
    assert!(subscriber_gate < forced_fanout);
}

#[test]
fn locale_snapshot_is_published_by_the_active_provider() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.locale", "@mesh/shell-locale");
    shell.replace_backend_runtime("mesh.locale".to_string(), slot);

    shell.sync_locale_service_state().unwrap();

    assert_eq!(
        shell.latest_service_state["mesh.locale"].provider_id,
        "@mesh/shell-locale"
    );
}

#[test]
fn locale_service_state_publishes_the_complete_committed_selection() {
    let mut shell = Shell::new();
    shell.locale.set_locale("ar");

    shell.sync_locale_service_state().unwrap();

    let state = &shell.latest_service_state["mesh.locale"].state;
    assert_eq!(state["locale"], serde_json::json!("ar"));
    assert_eq!(state["current"], serde_json::json!("ar"));
    assert_eq!(state["chain"], serde_json::json!(["ar", "en"]));
    assert_eq!(state["direction"], serde_json::json!("rtl"));
    assert_eq!(
        state["revision"],
        serde_json::json!(shell.locale.revision().to_string())
    );
    assert!(state["policy"].is_string());
    assert!(state["durable_revision"].is_string());
}

#[test]
fn manual_locale_change_commits_the_shared_settings_revision_before_broadcast() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"i18n":{"locale":"en","fallback_locale":"en"}}}"#,
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = isolated_module_graph(dir.path());
    let mut shell = Shell::new();

    shell.apply_set_locale("sk-SK").unwrap();

    assert_eq!(shell.locale.current(), "sk-SK");
    assert_eq!(shell.settings_store.revision(), 1);
    let persisted = mesh_core_config::SettingsStore::load_from(&settings_path).unwrap();
    assert_eq!(persisted.revision(), 1);
    assert_eq!(persisted.shell().i18n.locale, "sk-SK");
    assert_eq!(persisted.shell().i18n.fallback_locale, "en");
    assert_eq!(
        shell.latest_service_state["mesh.settings"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
    assert_eq!(
        shell.latest_service_state["mesh.locale"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
}

#[test]
fn manual_locale_change_commits_the_active_profile_revision_before_broadcast() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    let graph_path = dir.path().join("module.json");
    let profiles_dir = dir.path().join("profiles");
    fs::create_dir_all(&profiles_dir).unwrap();
    fs::write(&settings_path, "{}").unwrap();
    fs::write(&graph_path, "{}").unwrap();
    fs::write(
        profiles_dir.join("default.json"),
        r#"{"schemaVersion":3,"roots":{},"settings":{}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("active-profile"), "default\n").unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = EnvGuard::set("MESH_MODULE_GRAPH_PATH", &graph_path);
    let mut shell = Shell::new();

    shell.apply_set_locale("sk-SK").unwrap();

    let shared = mesh_core_config::SettingsStore::load_from(&settings_path).unwrap();
    let profile = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path)
        .unwrap()
        .load("default")
        .unwrap();
    assert_eq!(shared.revision(), 0);
    assert_eq!(profile.revision, 1);
    assert_eq!(
        profile.settings["shell"]["i18n"]["locale"],
        serde_json::json!("sk-SK")
    );
    assert_eq!(
        shell.latest_service_state["mesh.settings"].state["durable_revision"],
        serde_json::json!("shared:0;profile:1")
    );
    assert_eq!(
        shell.latest_service_state["mesh.locale"].state["durable_revision"],
        serde_json::json!("shared:0;profile:1")
    );
}

#[test]
fn first_day_write_is_profile_scoped_and_unset_restores_the_shared_preference() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    let graph_path = dir.path().join("module.json");
    let profiles = dir.path().join("profiles");
    fs::create_dir_all(&profiles).unwrap();
    let shared = r#"{"shell":{"i18n":{"first_day":"saturday"}}}"#;
    fs::write(&settings_path, shared).unwrap();
    fs::write(&graph_path, "{}").unwrap();
    fs::write(
        profiles.join("default.json"),
        r#"{"schemaVersion":3,"roots":{},"settings":{"shell":{"i18n":{"locale":"sk"}}}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("active-profile"), "default\n").unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = EnvGuard::set("MESH_MODULE_GRAPH_PATH", &graph_path);
    let mut shell = Shell::new();
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path).unwrap();

    shell.apply_set_first_day(Some("sunday")).unwrap();
    let profile = paths.load("default").unwrap();
    assert_eq!(profile.revision, 1);
    assert_eq!(profile.settings["shell"]["i18n"]["first_day"], "sunday");
    assert_eq!(profile.settings["shell"]["i18n"]["locale"], "sk");
    assert_eq!(
        shell.latest_service_state["mesh.locale"].state["first_day"],
        "sunday"
    );
    shell.apply_set_first_day(Some("unknown")).unwrap();
    assert_eq!(paths.load("default").unwrap().revision, 1);

    shell.apply_set_first_day(None).unwrap();
    let profile = paths.load("default").unwrap();
    assert_eq!(profile.revision, 2);
    assert!(profile.settings["shell"]["i18n"].get("first_day").is_none());
    assert_eq!(shell.settings.i18n.first_day.as_str(), "saturday");
    assert_eq!(
        shell.latest_service_state["mesh.locale"].state["first_day"],
        "saturday"
    );
    assert_eq!(fs::read_to_string(settings_path).unwrap(), shared);
    mesh_core_locale::set_week_start(mesh_core_locale::WeekStart::default());
}

#[test]
fn first_day_file_reload_publishes_the_new_state_without_a_language_change() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(&settings_path, "{}").unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = isolated_module_graph(dir.path());
    let mut shell = Shell::new();
    let language = shell.locale.current().to_string();
    fs::write(
        &settings_path,
        r#"{"revision":1,"shell":{"i18n":{"first_day":"sunday","hour_cycle":"h23"}}}"#,
    )
    .unwrap();
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    shell.reload_locale_if_settings_changed().unwrap();
    let state = &shell.latest_service_state["mesh.locale"].state;
    assert_eq!(state["current"], language);
    assert_eq!(state["first_day"], "sunday");
    assert_eq!(state["hour_cycle"], "h23");
    mesh_core_locale::set_week_start(mesh_core_locale::WeekStart::default());
    mesh_core_locale::set_hour_cycle(None);
}

#[test]
fn manual_locale_change_reuses_the_active_graph_catalog_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_from_json(
        r#"{
              "schemaVersion": 1,
              "modulesDir": "modules",
              "modules": {}
            }"#,
        Vec::new(),
    ));
    let catalogs = shell.locale.catalog_snapshot();

    shell.apply_set_locale("sk-SK").unwrap();

    assert!(Arc::ptr_eq(&catalogs, &shell.locale.catalog_snapshot()));
    assert_eq!(shell.locale.current(), "sk-SK");
}

#[test]
fn theme_service_state_lists_every_registered_theme() {
    let mut shell = Shell::new();
    for (id, name) in [
        ("mesh-default-dark", "MESH Default Dark"),
        ("mesh-default-light", "MESH Default Light"),
        ("gruvbox-dark", "Gruvbox Dark"),
    ] {
        let mut theme = mesh_core_theme::default_theme();
        theme.id = id.to_string();
        theme.name = name.to_string();
        shell.theme.register_theme(theme).unwrap();
    }

    shell.sync_theme_service_state().unwrap();

    let state = &shell.latest_service_state["mesh.theme"].state;
    assert_eq!(
        state["available"],
        serde_json::json!([
            "gruvbox-dark",
            "mesh-default-dark",
            "mesh-default-light",
            "tokyo-night"
        ])
    );
    assert_eq!(
        state["themes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|theme| {
                (
                    theme["id"].as_str().unwrap().to_string(),
                    theme["label"].as_str().unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            ("gruvbox-dark".to_string(), "Gruvbox Dark".to_string()),
            (
                "mesh-default-dark".to_string(),
                "MESH Default Dark".to_string(),
            ),
            (
                "mesh-default-light".to_string(),
                "MESH Default Light".to_string(),
            ),
            ("tokyo-night".to_string(), "Tokyo Night".to_string()),
        ]
    );
    assert_eq!(
        state["themes"][0]["palette"],
        serde_json::json!({
            "surface": "#1a1b26",
            "surface_container_low": "#1a1b26",
            "surface_container_high": "#2f334d",
            "primary": "#e0af68",
            "outline_variant": "#414868",
            "on_surface": "#c0caf5",
        })
    );
}

#[test]
fn explicit_color_scheme_is_reported_without_id_heuristics() {
    let mut shell = Shell::new();

    shell.sync_theme_service_state().unwrap();

    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["is_dark"],
        serde_json::json!(true)
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["color_scheme"],
        serde_json::json!("dark")
    );
}

#[test]
fn shell_theme_backend_candidate_receives_resolved_active_theme_setting() {
    let mut shell = Shell::new();
    shell.settings.theme.active = "missing-theme".to_string();
    let mut candidate = BackendLaunchCandidate {
        module_id: "@mesh/shell-theme".to_string(),
        interface: "mesh.theme".to_string(),
        service_name: "theme".to_string(),
        entrypoint_path: PathBuf::from("src/main.luau"),
        script_name: "@mesh/shell-theme/main.luau".to_string(),
        script_source: String::new(),
        capabilities: mesh_core_capability::CapabilitySet::default(),
        settings: serde_json::json!({}),
        command_registry: None,
        event_registry: None,
        demand: Default::default(),
        observes: Vec::new(),
    };

    shell.apply_shell_runtime_settings(&mut candidate);

    assert_eq!(shell.theme.active().id, "tokyo-night");
    assert_eq!(
        candidate
            .settings
            .get("__shell")
            .and_then(|shell| shell.get("theme"))
            .and_then(|value| value.as_str()),
        Some("tokyo-night")
    );
}

#[test]
fn shell_theme_fallback_backend_restart_keeps_latest_state_on_resolved_theme() {
    let runtime = Runtime::new().unwrap();
    let mut shell = Shell::new();
    shell.settings.theme.active = "missing-theme".to_string();

    let mut candidate = BackendLaunchCandidate {
        module_id: "@mesh/shell-theme".to_string(),
        interface: "mesh.theme".to_string(),
        service_name: "theme".to_string(),
        entrypoint_path: PathBuf::from("src/main.luau"),
        script_name: "@mesh/shell-theme/main.luau".to_string(),
        script_source: String::new(),
        capabilities: mesh_core_capability::CapabilitySet::default(),
        settings: serde_json::json!({}),
        command_registry: None,
        event_registry: None,
        demand: Default::default(),
        observes: Vec::new(),
    };
    shell.apply_shell_runtime_settings(&mut candidate);
    let current_theme = candidate
        .settings
        .get("__shell")
        .and_then(|shell| shell.get("theme"))
        .and_then(|value| value.as_str())
        .unwrap()
        .to_string();

    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), slot);
    shell.sync_theme_service_state().unwrap();
    shell
        .broadcast_service_event(service_update(
            "mesh.theme",
            "@mesh/shell-theme",
            serde_json::json!({
                "current": current_theme,
                "is_dark": true,
                "available": ["mesh-default-dark", "mesh-default-light"],
            }),
        ))
        .unwrap();

    let (replacement_slot, _replacement_rx) =
        backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), replacement_slot);
    shell
        .broadcast_service_event(service_update(
            "mesh.theme",
            "@mesh/shell-theme",
            serde_json::json!({
                "current": "mesh-default-dark",
                "is_dark": true,
                "available": ["mesh-default-dark", "mesh-default-light"],
            }),
        ))
        .unwrap();

    let latest = shell.latest_service_state.get("mesh.theme").unwrap();
    assert_eq!(shell.theme.active().id, "tokyo-night");
    assert_eq!(latest.state["current"], serde_json::json!("tokyo-night"));
    assert_eq!(latest.state["is_dark"], serde_json::json!(true));
}

#[test]
fn settings_theme_reload_syncs_theme_service_state() {
    let _env_lock = settings_env_lock();
    let runtime = Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"mesh-default-dark"}}}"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #FFFBFE; }",
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "mesh-default-light",
        "theme.css",
    ));
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), slot);

    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"mesh-default-light"}}}"#,
    )
    .unwrap();
    shell.settings_watch.modified_at = None;
    shell.reload_locale_if_settings_changed().unwrap();

    assert_eq!(shell.settings.theme.active, "mesh-default-light");
    assert_eq!(recorded_updates_for(&seen_events, "mesh.theme"), 1);
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.theme")
            .and_then(|state| state.state.get("current")),
        Some(&serde_json::json!("@mesh/test-theme:mesh-default-light"))
    );
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.theme")
            .and_then(|state| state.state.get("is_dark")),
        Some(&serde_json::json!(false))
    );
}

#[test]
fn set_theme_forces_full_present_on_existing_components() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), "node { color: #fff; }").unwrap();
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events),
        )));

    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "test-light-present",
        "theme.css",
    ));

    shell
        .apply_set_theme("@mesh/test-theme:test-light-present", None)
        .unwrap();

    assert!(
        shell.components[0].parent.force_full_present,
        "theme changes must force a full present for already-painted surfaces"
    );
}

#[test]
fn set_theme_loads_css_package_and_updates_runtime_setting() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #FFFBFE; }",
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "mesh-default-light",
        "theme.css",
    ));

    shell
        .apply_set_theme("@mesh/test-theme:mesh-default-light", None)
        .unwrap();

    assert_eq!(
        shell.theme.active().id,
        "@mesh/test-theme:mesh-default-light"
    );
    assert_eq!(
        shell.settings.theme.active,
        "@mesh/test-theme:mesh-default-light"
    );
    assert_eq!(
        shell
            .theme
            .active()
            .token("color.surface")
            .map(ToString::to_string),
        Some("#FFFBFE".into())
    );
    assert!(
        shell.theme_watch.path.ends_with("theme.css"),
        "theme watcher should follow the active CSS package"
    );
    let persisted =
        mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_eq!(persisted.revision(), 1);
    assert_eq!(
        persisted.shell().theme.active,
        "@mesh/test-theme:mesh-default-light"
    );
    assert_eq!(persisted.to_value()["shell"]["theme"].get("mode"), None);
    assert_eq!(
        shell.latest_service_state["mesh.settings"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
}

#[test]
fn set_theme_adopts_the_first_installed_recommended_font_and_icon_theme() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_recommending(
        dir.path(),
        "glassy",
        "theme.css",
        r#"{"fonts":["Missing Sans","Installed Sans"],"icons":["Missing Icons","Installed Icons"]}"#,
    ));
    let catalog = Arc::make_mut(&mut Arc::make_mut(&mut shell.resource_snapshot).host_catalog);
    catalog.font_families = ["Other Sans", "Installed Sans"]
        .into_iter()
        .map(|name| mesh_core_resources::SystemFontFamily {
            name: name.into(),
            face_count: 1,
            monospace: false,
        })
        .collect();
    catalog.icon_themes = vec![mesh_core_resources::SystemIconTheme {
        id: "Installed Icons".into(),
        name: "Installed Icons".into(),
        path: dir.path().join("icons"),
        inherits: Vec::new(),
        hidden: false,
    }];

    shell
        .apply_set_theme("@mesh/test-theme:glassy", None)
        .unwrap();

    assert_eq!(
        shell.settings.fonts.ui_family.as_deref(),
        Some("Installed Sans")
    );
    assert_eq!(
        shell.settings.icons.default_pack.as_deref(),
        Some("Installed Icons")
    );
    assert_eq!(
        shell
            .theme
            .active()
            .token("typography.family")
            .map(ToString::to_string),
        Some("Installed Sans".into())
    );
    let state = &shell.latest_service_state["mesh.theme"].state;
    let entry = state["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["id"] == "@mesh/test-theme:glassy")
        .unwrap();
    assert_eq!(entry["recommends"]["fonts"][1], "Installed Sans");

    // A later explicit pick is the user's to keep until the next theme switch.
    shell.apply_set_font_family("Other Sans").unwrap();
    assert_eq!(
        shell.settings.fonts.ui_family.as_deref(),
        Some("Other Sans")
    );
}

#[test]
fn set_theme_without_installed_recommendations_keeps_the_user_choices() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_recommending(
        dir.path(),
        "glassy",
        "theme.css",
        r#"{"fonts":["Missing Sans"],"icons":["Missing Icons"]}"#,
    ));
    let catalog = Arc::make_mut(&mut Arc::make_mut(&mut shell.resource_snapshot).host_catalog);
    catalog.font_families = vec![mesh_core_resources::SystemFontFamily {
        name: "Chosen Sans".into(),
        face_count: 1,
        monospace: false,
    }];
    shell.apply_set_font_family("Chosen Sans").unwrap();
    let icons_before = shell.settings.icons.default_pack.clone();

    shell
        .apply_set_theme("@mesh/test-theme:glassy", None)
        .unwrap();

    assert_eq!(
        shell.settings.fonts.ui_family.as_deref(),
        Some("Chosen Sans")
    );
    assert_eq!(shell.settings.icons.default_pack, icons_before);
}

#[test]
fn theme_selection_follows_the_user_across_profiles_unless_pinned() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    let graph_path = dir.path().join("module.json");
    let profiles_dir = dir.path().join("profiles");
    fs::create_dir_all(&profiles_dir).unwrap();
    fs::write(&settings_path, "{}").unwrap();
    fs::write(&graph_path, "{}").unwrap();
    fs::write(
        profiles_dir.join("default.json"),
        r#"{"schemaVersion":3,"roots":{},"settings":{"shell":{"i18n":{"locale":"sk-SK"}}}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("active-profile"), "default\n").unwrap();
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #101010; }",
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = EnvGuard::set("MESH_MODULE_GRAPH_PATH", &graph_path);
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "follow", "theme.css"));
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path).unwrap();
    let shared_theme = || {
        mesh_core_config::SettingsStore::load_from(&settings_path)
            .unwrap()
            .to_value()["shell"]["theme"]
            .clone()
    };

    shell
        .apply_set_theme("@mesh/test-theme:follow", None)
        .unwrap();
    assert_eq!(shared_theme()["active"], "@mesh/test-theme:follow");
    let profile = paths.load("default").unwrap();
    assert_eq!(profile.revision, 0, "an unpinned profile is not rewritten");
    assert!(profile.settings["shell"].get("theme").is_none());
    assert_eq!(shell.settings.theme.active, "@mesh/test-theme:follow");
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["scope"],
        "user"
    );

    shell
        .apply_set_theme(
            "@mesh/test-theme:follow",
            Some(mesh_core_frontend_shell_adapter::ThemeScope::Profile),
        )
        .unwrap();
    let profile = paths.load("default").unwrap();
    assert_eq!(
        profile.settings["shell"]["theme"]["active"],
        "@mesh/test-theme:follow"
    );
    assert_eq!(profile.settings["shell"]["i18n"]["locale"], "sk-SK");
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["scope"],
        "profile"
    );

    shell
        .apply_set_theme(
            "@mesh/test-theme:follow",
            Some(mesh_core_frontend_shell_adapter::ThemeScope::User),
        )
        .unwrap();
    let profile = paths.load("default").unwrap();
    assert!(profile.settings["shell"].get("theme").is_none());
    assert_eq!(profile.settings["shell"]["i18n"]["locale"], "sk-SK");
    assert_eq!(shared_theme()["active"], "@mesh/test-theme:follow");
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["scope"],
        "user"
    );
}

#[test]
fn set_theme_mode_persists_sparse_mode_and_publishes_declared_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(
        dir.path().join("dark.css"),
        ":root { --color-surface: #101010; }",
    )
    .unwrap();
    fs::write(
        dir.path().join("light.css"),
        ":root { --color-surface: #ffffff; }",
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_modes(
        dir.path(),
        "mode-theme",
        [
            ("dark", "dark.css", "dark", "normal"),
            ("light", "light.css", "light", "high"),
        ],
        "dark",
    ));

    shell
        .apply_set_theme("@mesh/test-theme:mode-theme", None)
        .unwrap();
    shell.apply_set_theme_mode("light").unwrap();

    assert_eq!(shell.settings.theme.mode.as_deref(), Some("light"));
    assert_eq!(shell.theme.active_snapshot().mode, "light");
    assert_eq!(shell.theme.active_snapshot().color_scheme, "light");
    assert_eq!(shell.theme.active_snapshot().contrast, "high");
    assert_eq!(
        shell.theme.active_snapshot().provenance["color.surface"],
        mesh_core_theme::ThemeProvenance::ThemePack {
            id: "@mesh/test-theme:mode-theme".into(),
            mode: "light".into(),
        }
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["mode"],
        serde_json::json!("light")
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["modes"],
        serde_json::json!([
            { "name": "dark", "color_scheme": "dark", "contrast": "normal" },
            { "name": "light", "color_scheme": "light", "contrast": "high" }
        ])
    );
    let persisted =
        mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_eq!(persisted.shell().theme.mode.as_deref(), Some("light"));
    assert_eq!(persisted.revision(), 2);
}

#[test]
fn set_theme_rejects_malformed_css_before_persisting_or_swapping() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #123456; }",
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "transaction-theme",
        "theme.css",
    ));
    shell
        .apply_set_theme("@mesh/test-theme:transaction-theme", None)
        .unwrap();
    let previous_watch = shell.theme_watch.clone();

    fs::write(dir.path().join("theme.css"), "{ malformed").unwrap();
    shell
        .apply_set_theme("@mesh/test-theme:transaction-theme", None)
        .unwrap();

    assert_eq!(
        shell
            .theme
            .active()
            .token("color.surface")
            .map(ToString::to_string),
        Some("#123456".into())
    );
    assert_eq!(
        shell.settings.theme.active,
        "@mesh/test-theme:transaction-theme"
    );
    assert_eq!(shell.theme_watch.path, previous_watch.path);
    assert_eq!(shell.theme_watch.fingerprint, previous_watch.fingerprint);
    let persisted =
        mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_eq!(persisted.revision(), 1);
}

#[test]
fn settings_reload_delivers_one_ordered_control_plane_batch() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(&settings_path, "{}").unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #123456; }",
    )
    .unwrap();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "control-plane-theme",
        "theme.css",
    ));
    fs::write(
        &settings_path,
        r#"{"revision":1,"shell":{"theme":{"active":"@mesh/test-theme:control-plane-theme"},"i18n":{"locale":"sk-SK","fallback_locale":"en"}}}"#,
    )
    .unwrap();
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();

    shell.reload_locale_if_settings_changed().unwrap();

    let events = seen_events.lock().unwrap();
    let updates = events
        .iter()
        .filter_map(|event| match event {
            ServiceEvent::Updated { service, .. } => Some(service.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(updates, ["mesh.settings", "mesh.theme", "mesh.locale"]);
    assert_eq!(
        shell.latest_service_state["mesh.settings"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
    assert_eq!(
        shell.latest_service_state["mesh.theme"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
    assert_eq!(
        shell.latest_service_state["mesh.locale"].state["durable_revision"],
        serde_json::json!("shared:1")
    );
}

#[test]
fn rejected_settings_reload_remains_eligible_for_retry() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"i18n":{"locale":"en","fallback_locale":"en"}}}"#,
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let mut shell = Shell::new();

    fs::write(&settings_path, "{ malformed").unwrap();
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    shell.reload_locale_if_settings_changed().unwrap();

    assert_eq!(shell.locale.current(), "en");
    assert_eq!(shell.settings_watch.modified_at, None);

    fs::write(
        &settings_path,
        r#"{"revision":1,"shell":{"i18n":{"locale":"sk-SK","fallback_locale":"en"}}}"#,
    )
    .unwrap();
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    shell.reload_locale_if_settings_changed().unwrap();

    assert_eq!(shell.locale.current(), "sk-SK");
    assert_eq!(
        shell.settings_watch.modified_at,
        fs::metadata(&settings_path).unwrap().modified().ok()
    );
}

#[test]
fn settings_theme_reload_rejects_unconfigured_theme_without_fallback() {
    let _env_lock = settings_env_lock();
    let runtime = Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"mesh-default-dark"}}}"#,
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), slot);

    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"missing-theme"}}}"#,
    )
    .unwrap();
    shell.settings_watch.modified_at = None;
    shell.reload_locale_if_settings_changed().unwrap();

    assert_eq!(shell.settings.theme.active, "mesh-default-dark");
    assert_eq!(shell.theme.active().id, "tokyo-night");
    assert_eq!(recorded_updates_for(&seen_events, "mesh.theme"), 0);
}

#[test]
fn untracked_theme_files_cannot_bootstrap_the_shell_theme() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    let untracked_theme_dir = dir.path().join("themes");
    fs::create_dir_all(&untracked_theme_dir).unwrap();
    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"untracked"}}}"#,
    )
    .unwrap();
    fs::write(
        untracked_theme_dir.join("untracked.json"),
        r##"{"id":"untracked","name":"Untracked","tokens":{"color.surface":"#123456"}}"##,
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);

    let shell = Shell::new();

    assert_eq!(shell.theme.active().id, "tokyo-night");
    assert!(shell.theme_watch.path.as_os_str().is_empty());
}

#[test]
fn malformed_theme_reload_retains_last_known_good_snapshot() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"reload-theme"}}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("theme.css"), "node { color: #123456; }").unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = isolated_module_graph(dir.path());
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "reload-theme",
        "theme.css",
    ));
    shell
        .apply_set_theme("@mesh/test-theme:reload-theme", None)
        .unwrap();
    shell.theme_watch.modified_at = None;
    shell.next_theme_reload_check = std::time::Instant::now();
    fs::write(dir.path().join("theme.css"), "{ malformed").unwrap();

    let requests = shell.reload_theme_if_changed().unwrap();

    assert!(requests.is_empty());
    assert_eq!(shell.theme.active().id, "@mesh/test-theme:reload-theme");
}

#[test]
fn theme_file_recovery_syncs_mesh_theme_latest_state_and_components() {
    let _env_lock = settings_env_lock();
    let runtime = Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"mesh-recovered-light"}}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("theme.css"), "{ malformed").unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(
        dir.path(),
        "mesh-recovered-light",
        "theme.css",
    ));
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    let (slot, _rx) = backend_runtime_slot(&runtime, "mesh.theme", "@mesh/shell-theme");
    shell.replace_backend_runtime("mesh.theme".to_string(), slot);

    assert_eq!(shell.settings.theme.active, "mesh-recovered-light");
    assert_eq!(shell.theme.active().id, "tokyo-night");
    shell.sync_theme_service_state().unwrap();
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.theme")
            .and_then(|state| state.state.get("current")),
        Some(&serde_json::json!("tokyo-night"))
    );
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.theme")
            .and_then(|state| state.state.get("is_dark")),
        Some(&serde_json::json!(true))
    );

    shell.theme_watch.modified_at = None;
    shell.next_theme_reload_check = std::time::Instant::now();
    let requests = shell.reload_theme_if_changed().unwrap();

    assert!(requests.is_empty());
    assert_eq!(shell.theme.active().id, "tokyo-night");
    assert_eq!(recorded_updates_for(&seen_events, "mesh.theme"), 1);

    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #FFFBFE; }",
    )
    .unwrap();
    shell.next_theme_reload_check = std::time::Instant::now();
    let requests = shell.reload_theme_if_changed().unwrap();

    assert!(requests.is_empty());
    assert_eq!(
        shell.theme.active().id,
        "@mesh/test-theme:mesh-recovered-light"
    );
    assert_eq!(
        shell
            .latest_service_state
            .get("mesh.theme")
            .and_then(|state| state.state.get("current")),
        Some(&serde_json::json!("@mesh/test-theme:mesh-recovered-light"))
    );

    let events = seen_events.lock().unwrap();
    let updates = events
        .iter()
        .filter_map(|event| match event {
            ServiceEvent::Updated { payload, .. } => Some(payload),
            ServiceEvent::InterfaceEvent { .. } => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(updates.len(), 2);
    let payload = updates.last().unwrap();
    assert_eq!(
        payload["current"],
        serde_json::json!("@mesh/test-theme:mesh-recovered-light")
    );
}

/// `register_contract` discards compilation failures, so one bad field type in
/// a built-in contract removes the entire interface from the catalog without a
/// word. `mesh.theme` declared `fingerprint` as `integer?` rather than `int?`,
/// which left every theme method — `set_theme` among them — rejecting as an
/// unknown channel, so no surface could change the theme.
#[test]
fn built_in_interfaces_compile_and_expose_their_methods() {
    let shell = Shell::new();
    let catalog = shell.interfaces.resolved_catalog();

    for interface in [
        "mesh.theme",
        "mesh.locale",
        "mesh.settings",
        "mesh.packages",
        "mesh.composition",
    ] {
        assert!(
            catalog.resolve(interface, None).contract.is_some(),
            "built-in interface '{interface}' is missing from the catalog, so every \
             method on it rejects as an unknown channel"
        );
    }

    let theme = catalog
        .resolve("mesh.theme", None)
        .contract
        .expect("mesh.theme contract");
    let methods = theme
        .methods
        .iter()
        .map(|method| method.name.as_str())
        .collect::<Vec<_>>();
    for method in ["set_theme", "set_mode", "set_icon_theme", "set_font_family"] {
        assert!(
            methods.contains(&method),
            "mesh.theme must expose {method}, found {methods:?}"
        );
    }
}

#[test]
fn selected_ui_font_reaches_component_text_defaults() {
    let mut theme = mesh_core_theme::default_theme();
    super::super::surface_layout::apply_font_family(&mut theme, Some("DejaVu Serif"));

    let resolver = mesh_core_elements::style::StyleResolver::new(&theme);
    let style = resolver.resolve_node_style(
        &[],
        "text",
        &[],
        None,
        mesh_core_elements::StyleContext::default(),
        mesh_core_elements::NodeState::default(),
    );

    assert_eq!(style.font_family.as_ref(), "DejaVu Serif");
}

/// Service methods are called through the proxy only. Publishing one as an
/// event, even with the capability, is rejected with the proxy call to use.
#[test]
fn publishing_a_theme_service_method_names_the_proxy_call() {
    let shell = Shell::new();
    let catalog = shell.interfaces.resolved_catalog();
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.theme.control"]);

    let outcome = mesh_core_scripting::OperationRegistry::builtin().authorize_event_with_catalog(
        "mesh.theme.set_theme",
        &serde_json::json!({ "theme_id": "nord" }),
        "@mesh/settings",
        &capabilities,
        &catalog,
    );

    assert!(
        matches!(
            outcome,
            Err(mesh_core_scripting::OperationRejection::ServiceCallEvent { ref method, .. })
                if method == "set_theme"
        ),
        "{outcome:?}"
    );
}

#[test]
fn user_part_stylesheet_reloads_atomically_from_profile_preferences() {
    check_part_stylesheet_reload(true);
}

#[test]
fn user_part_stylesheet_reloads_atomically_without_installed_themes() {
    check_part_stylesheet_reload(false);
}

fn check_part_stylesheet_reload(with_pack: bool) {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    let graph_path = dir.path().join("module.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"theme":{"active":"@mesh/test-theme:parts"}}}"#,
    )
    .unwrap();
    fs::write(&graph_path, "{}").unwrap();
    fs::create_dir_all(dir.path().join("profiles")).unwrap();
    fs::write(dir.path().join("active-profile"), "default\n").unwrap();
    let profile_path = dir.path().join("profiles/default.json");
    let write_profile = |css: &str| {
        fs::write(&profile_path, serde_json::json!({"schemaVersion":3,"roots":{},"settings":{"shell":{"theme":{"stylesheet":css}}}}).to_string()).unwrap();
    };
    write_profile("@mesh/bar::part(frame) { opacity: .5; }");
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #123456; }",
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = EnvGuard::set("MESH_MODULE_GRAPH_PATH", &graph_path);
    let mut shell = Shell::new();
    let graph = if with_pack {
        graph_with_theme_source(dir.path(), "parts", "theme.css")
    } else {
        graph_from_json(
            r#"{"schemaVersion":1,"modulesDir":"modules","modules":{}}"#,
            Vec::new(),
        )
    };
    let prepared = crate::shell::prepare_theme_state_for_graph(&shell.settings, &graph)
        .unwrap();
    assert_eq!(prepared.engine.active().user_stylesheet().len(), 1);
    shell.theme = prepared.engine;
    shell.theme_watch = prepared.watch;
    shell.installed_module_graph = Some(graph);
    let old_revision = shell.theme.active().revision();

    write_profile("@mesh/bar::part(frame) { opacity: .7; }");
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    shell.reload_locale_if_settings_changed().unwrap();
    assert!(shell.settings.theme.stylesheet.contains(".7"));
    assert_ne!(shell.theme.active().revision(), old_revision);
    let last_good = shell.theme.active().revision();

    write_profile(".private { opacity: .1; }");
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    shell.reload_locale_if_settings_changed().unwrap();
    assert_eq!(shell.theme.active().revision(), last_good);
    assert!(shell.settings.theme.stylesheet.contains(".7"));

    write_profile("");
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    shell.reload_locale_if_settings_changed().unwrap();
    assert!(shell.theme.active().user_stylesheet().is_empty());
}

#[test]
fn theme_detail_cache_revalidates_settings_without_a_theme_revision_change() {
    let mut shell = Shell::new();
    let state = shell.authoritative_theme_service_payload();
    let request = serde_json::json!({"revision":state["details"]["revision"]});
    assert_eq!(shell.read_theme_details(&request)["ok"], true);
    let theme_revision = shell.theme.active().revision();
    shell.settings.render.backdrop.image = Some("/tmp/theme-detail-backdrop.png".into());
    assert_eq!(shell.theme.active().revision(), theme_revision);
    assert_eq!(
        shell.read_theme_details(&request)["error"],
        "stale_revision"
    );
    let updated = shell.authoritative_theme_service_payload();
    assert_eq!(
        shell.read_theme_details(&serde_json::json!({"revision":updated["details"]["revision"]}))["ok"],
        true
    );
    shell.settings.render.backdrop.image = None;
    assert_eq!(shell.read_theme_details(&request)["ok"], true);
}

#[test]
fn large_theme_snapshot_details_are_authorized_revisioned_and_lossless() {
    let _lock = settings_env_lock();
    let mut shell = Shell::new();
    shell.discover_modules();
    let large = "\"\\\n🦀".repeat(20000);
    shell.theme.update_active(|theme| {
        theme.set_token(
            "test.large",
            mesh_core_theme::TokenValue::String(large.clone()),
            mesh_core_theme::ThemeProvenance::UserOverride,
        );
    });
    shell.sync_theme_service_state().unwrap();
    let state = shell.authoritative_theme_service_payload();
    assert!(serde_json::to_vec(&state).unwrap().len() < 32 * 1024);
    assert!(state.get("tokens").is_none());
    let request = serde_json::json!({"revision":state["details"]["revision"]});
    let denied = shell.dispatch_service_command(
        "mesh.theme",
        "read_details",
        &request,
        "@test/details",
        &mesh_core_capability::CapabilitySet::default(),
    );
    assert_eq!(denied["error"], "capability_denied");
    let read = mesh_core_capability::CapabilitySet::from_ids(["theme.read"]);
    let full = read_theme_details(&mut shell, &state, &read);
    assert_eq!(full["tokens"]["test.large"], large);
    assert!(
        full["themes"].as_array().is_some_and(|themes| !themes.is_empty()),
        "a theme list too large to inline is still in the details"
    );
    assert_eq!(full["provenance"]["test.large"], "UserOverride");
    shell.theme.update_active(|theme| {
        theme.set_token(
            "test.large",
            mesh_core_theme::TokenValue::Number(2.0),
            mesh_core_theme::ThemeProvenance::UserOverride,
        );
    });
    assert_eq!(
        shell.read_theme_details(&request)["ok"],
        true,
        "the published document stays readable until the change is published"
    );
    shell.sync_theme_service_state().unwrap();
    assert_eq!(
        shell.read_theme_details(&request)["error"],
        "stale_revision"
    );
}

#[test]
fn reading_the_current_theme_details_leaves_the_change_document_unbuilt() {
    let mut shell = Shell::new();
    shell.sync_theme_service_state().unwrap();
    let state = shell.authoritative_theme_service_payload();
    let request = serde_json::json!({"revision": state["details"]["revision"]});
    shell.last_theme_change_details = Some(Arc::new(std::sync::LazyLock::new(Box::new(|| {
        panic!("reading the current snapshot built the change document")
    }))));
    assert!(shell.read_theme_details(&request).get("error").is_none());
}

#[test]
fn oversized_theme_changes_keep_inspectable_deltas_and_individual_events() {
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events.clone()),
        )));
    shell.sync_theme_service_state().unwrap();
    shell.theme.update_active(|theme| {
        theme.set_token(
            "test.large",
            mesh_core_theme::TokenValue::String("x".repeat(100000)),
            mesh_core_theme::ThemeProvenance::UserOverride,
        );
    });
    shell.sync_theme_service_state().unwrap();
    let events = seen_events.lock().unwrap();
    let mut count = 0;
    for event in events.iter() {
        if let ServiceEvent::InterfaceEvent { name, payload, .. } = event
            && matches!(name.as_str(), "ThemeChanged" | "TokenChanged")
        {
            assert!(serde_json::to_vec(payload).unwrap().len() < 32 * 1024);
            assert_eq!(payload["details_required"], true);
            let page = shell.read_theme_details(
                &serde_json::json!({"revision":payload["details"]["revision"]}),
            );
            assert_eq!(page["ok"], true);
            count += 1;
        }
    }
    assert_eq!(count, 2);
    let read_change = |shell: &Shell| {
        let descriptor = shell.last_theme_change_details.as_ref().unwrap().descriptor();
        let mut text = String::new();
        loop {
            let page = shell.read_theme_details(&serde_json::json!({
                "revision": descriptor["revision"], "offset": text.len()
            }));
            assert_eq!(page["ok"], true);
            text.push_str(page["data"].as_str().unwrap());
            if page["next_offset"].is_null() {
                break;
            }
        }
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    let change = read_change(&shell);
    assert_eq!(change["changed_tokens"][0]["name"], "test.large");
    assert_eq!(
        change["changed_tokens"][0]["value"].as_str().unwrap().len(),
        100000
    );
    let old_details = mesh_core_theme::transport::detail_descriptor(&change);
    drop(events);
    shell.theme.update_active(|theme| {
        theme.remove_tokens_with_prefix("test.");
    });
    shell.sync_theme_service_state().unwrap();
    let removed = read_change(&shell);
    assert_eq!(removed["changed_tokens"][0]["name"], "test.large");
    assert!(removed["changed_tokens"][0]["value"].is_null());
    assert_eq!(
        shell.read_theme_details(&serde_json::json!({"revision":old_details["revision"]}))["error"],
        "stale_revision"
    );
}

#[test]
fn keyboard_settings_merge_and_a_null_patch_removes_the_saved_assignments() {
    let _env_lock = settings_env_lock();
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    fs::write(
        &settings_path,
        r#"{"shell":{"keyboard":{"hint_mode":"hold"}}}"#,
    )
    .unwrap();
    let _settings_path = EnvGuard::set("MESH_SETTINGS_PATH", &settings_path);
    let _graph_path = isolated_module_graph(dir.path());
    let mut shell = Shell::new();

    shell
        .apply_set_keyboard_setting(
            "assigned",
            serde_json::json!({ "@mesh/dock": { "radial": "q" } }),
        )
        .unwrap();
    let persisted = mesh_core_config::SettingsStore::load_from(&settings_path).unwrap();
    assert_eq!(
        persisted.shell().keyboard.assigned["@mesh/dock"]["radial"],
        "q"
    );
    assert_eq!(
        persisted.shell().keyboard.hint_mode,
        "hold",
        "sibling fields survive"
    );

    shell
        .apply_set_keyboard_setting("assigned", serde_json::Value::Null)
        .unwrap();
    let persisted = mesh_core_config::SettingsStore::load_from(&settings_path).unwrap();
    assert!(persisted.shell().keyboard.assigned.is_empty());
    assert_eq!(persisted.shell().keyboard.hint_mode, "hold");
}

// cargo test -p mesh-core-shell --release -- set_theme_cost_profile --ignored --nocapture
#[test]
#[ignore = "release-only theme switch preparation profile"]
fn set_theme_cost_profile() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let css = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../modules/themes/liquid-glass/theme.css"),
    )
    .unwrap();
    fs::write(dir.path().join("theme.css"), css).unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "glass", "theme.css"));
    const SWITCHES: u32 = 10;
    let started = std::time::Instant::now();
    for _ in 0..SWITCHES {
        shell
            .apply_set_theme("@mesh/test-theme:glass", None)
            .unwrap();
    }
    eprintln!(
        "apply_set_theme: {:.3}ms mean of {SWITCHES}",
        started.elapsed().as_secs_f64() * 1000.0 / SWITCHES as f64
    );
}

#[test]
fn font_size_updates_theme_and_persists_with_validated_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    shell.apply_set_font_size(21).unwrap();
    assert_eq!(shell.settings.fonts.base_size, Some(21));
    assert_eq!(shell.theme.active().text_scale(), 1.5);
    assert_eq!(shell.theme.active().ui_scale(), 1.0);
    shell.apply_set_font_size(40).unwrap();
    assert_eq!(shell.settings.fonts.base_size, Some(21));
    shell.apply_set_shell_scale(150).unwrap();
    assert_eq!(shell.settings.fonts.shell_scale, Some(150));
    assert_eq!(shell.theme.active().ui_scale(), 1.5);
    assert_eq!(shell.theme.active().text_scale(), 1.5);
    shell.apply_set_shell_scale(201).unwrap();
    assert_eq!(shell.settings.fonts.shell_scale, Some(150));
    shell.apply_set_font_size(14).unwrap();
    assert_eq!(shell.theme.active().text_scale(), 1.0);
    assert_eq!(shell.theme.active().ui_scale(), 1.5);
}

#[test]
fn theme_context_setting_writes_the_root_set_and_folds_token_layers() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("theme.css"),
        ":root { --spacing-md: 12px; } @context (density: compact) { :root { --spacing-md: 6px; } }",
    )
    .unwrap();
    let graph = graph_with_theme_source(dir.path(), "dense", "theme.css");
    let mut settings = mesh_core_config::ShellSettings::default();
    settings.theme.active = "@mesh/test-theme:dense".into();
    let prepare = |settings: &mesh_core_config::ShellSettings| {
        crate::shell::prepare_theme_state_for_graph(settings, &graph)
            .unwrap()
            .engine
            .active()
            .clone()
    };
    let plain = prepare(&settings);
    assert_eq!(plain.token("spacing.md").unwrap().to_string(), "12px");
    assert!(plain.root_context().is_none());

    settings.theme.context = serde_json::json!({ "density": "compact", "shape": "round" })
        .as_object()
        .unwrap()
        .clone();
    let dense = prepare(&settings);
    assert_eq!(dense.token("spacing.md").unwrap().to_string(), "6px");
    assert_eq!(dense.root_context().get().value("density"), Some("compact"));
    assert!(dense.root_context_set().get().has("density", "compact"));
}

#[test]
fn theme_candidate_can_be_prepared_on_a_worker() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let graph = graph_with_theme_source(dir.path(), "worker", "theme.css");
    let mut settings = mesh_core_config::ShellSettings::default();
    settings.theme.active = "@mesh/test-theme:worker".into();
    let expected = crate::shell::prepare_theme_state_for_graph(&settings, &graph)
        .unwrap();
    let actual = std::thread::spawn(move || {
        crate::shell::prepare_theme_state_for_graph(&settings, &graph)
            .unwrap()
    })
    .join()
    .unwrap();
    assert_eq!(actual.engine.active().id, expected.engine.active().id);
    assert_eq!(actual.engine.active_snapshot().tokens, expected.engine.active_snapshot().tokens);
    assert_eq!(actual.watch.path, expected.watch.path);
    assert_eq!(actual.watch.fingerprint, expected.watch.fingerprint);
}

#[test]
fn theme_selection_prepares_before_durable_commit_on_worker() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    shell.apply_set_theme("@mesh/test-theme:async", None).unwrap();
    assert!(shell.pending_control_plane_commit.is_some());
    assert_ne!(shell.settings.theme.active, "@mesh/test-theme:async");
    let mut pending = VecDeque::new();
    let message = rx.blocking_recv().expect("preparation completion");
    assert!(matches!(message, crate::shell::ShellMessage::ThemePreparationFinished { .. }));
    shell.handle_shell_message(&mut pending, message).unwrap();
    assert_ne!(shell.settings.theme.active, "@mesh/test-theme:async");
    let message = rx.blocking_recv().expect("durable completion");
    shell.handle_shell_message(&mut pending, message).unwrap();
    assert_eq!(shell.settings.theme.active, "@mesh/test-theme:async");
    assert!(shell.pending_control_plane_commit.is_none());
}

#[test]
fn theme_selection_rejects_stale_preparation_before_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    shell.apply_set_theme("@mesh/test-theme:async", None).unwrap();
    let message = rx.blocking_recv().expect("preparation completion");
    shell.activation_generation += 1;
    shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
    assert!(shell.pending_control_plane_commit.is_none());
    assert_ne!(shell.settings.theme.active, "@mesh/test-theme:async");
    let persisted = mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_ne!(persisted.shell().theme.active, "@mesh/test-theme:async");
}

#[test]
fn theme_selection_rejects_changed_source_before_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let source = dir.path().join("theme.css");
    fs::write(&source, ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    shell.apply_set_theme("@mesh/test-theme:async", None).unwrap();
    let message = rx.blocking_recv().expect("preparation completion");
    fs::write(source, ":root { --color-surface: #654321; }").unwrap();
    shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
    assert!(shell.pending_control_plane_commit.is_none());
    assert_ne!(shell.settings.theme.active, "@mesh/test-theme:async");
    let persisted = mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_ne!(persisted.shell().theme.active, "@mesh/test-theme:async");
}

#[test]
#[ignore = "theme worker submission and preparation timing"]
fn theme_worker_preparation_profile() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let css = fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../modules/themes/liquid-glass/theme.css")).unwrap();
    fs::write(dir.path().join("theme.css"), css).unwrap();
    let mut shell = Shell::new();
    let graph = graph_with_theme_source(dir.path(), "glass", "theme.css");
    shell.installed_module_graph = Some(graph.clone());
    let mut settings = shell.settings.clone();
    settings.theme.active = "@mesh/test-theme:glass".into();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let mut preparation = Vec::new();
    let mut submission = Vec::new();
    let mut validation = Vec::new();
    let mut commit = Vec::new();
    let mut total = Vec::new();
    for _ in 0..10 {
        let start = std::time::Instant::now();
        std::hint::black_box(crate::shell::prepare_theme_state_for_graph(&settings, &graph).unwrap());
        preparation.push(start.elapsed().as_secs_f64() * 1000.0);
        let transaction_started = std::time::Instant::now();
        let start = transaction_started;
        shell.apply_set_theme("@mesh/test-theme:glass", None).unwrap();
        submission.push(start.elapsed().as_secs_f64() * 1000.0);
        let message = rx.blocking_recv().unwrap();
        let started = std::time::Instant::now();
        shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
        validation.push(started.elapsed().as_secs_f64() * 1000.0);
        let message = rx.blocking_recv().unwrap();
        let started = std::time::Instant::now();
        shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
        commit.push(started.elapsed().as_secs_f64() * 1000.0);
        total.push(transaction_started.elapsed().as_secs_f64() * 1000.0);
    }
    eprintln!("theme preparation ms: {preparation:?}; worker submission ms: {submission:?}; validation ms: {validation:?}; commit ms: {commit:?}; transaction ms: {total:?}");
}

#[test]
fn theme_mode_and_token_requests_use_worker_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    shell.apply_set_theme("@mesh/test-theme:async", None).unwrap();
    for _ in 0..2 {
        shell.handle_shell_message(&mut VecDeque::new(), rx.blocking_recv().unwrap()).unwrap();
    }
    shell.apply_set_theme_mode("default").unwrap();
    let prepared = rx.blocking_recv().unwrap();
    assert!(matches!(prepared, crate::shell::ShellMessage::ThemePreparationFinished { .. }));
    shell.handle_shell_message(&mut VecDeque::new(), prepared).unwrap();
    shell.handle_shell_message(&mut VecDeque::new(), rx.blocking_recv().unwrap()).unwrap();
    assert_eq!(shell.settings.theme.mode.as_deref(), Some("default"));
    let tokens = serde_json::json!({"color.surface": "#abcdef"}).as_object().unwrap().clone();
    shell.apply_set_theme_tokens(tokens, false).unwrap();
    let prepared = rx.blocking_recv().unwrap();
    assert!(matches!(prepared, crate::shell::ShellMessage::ThemePreparationFinished { .. }));
    shell.handle_shell_message(&mut VecDeque::new(), prepared).unwrap();
    shell.handle_shell_message(&mut VecDeque::new(), rx.blocking_recv().unwrap()).unwrap();
    assert_eq!(shell.theme.active().token("color.surface").map(ToString::to_string), Some("#abcdef".into()));
}

#[test]
fn crt_material_tracks_the_active_palette_across_all_declaring_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(
        mesh_core_module::package::load_installed_module_graph(
            crate::shell::discovery::test_module_graph_path(),
        )
        .unwrap(),
    );
    for (theme_ref, phosphor, screen) in [
        ("@amber/theme:amber-crt", Some("#ffb000"), Some("#0d0703")),
        ("@phosphor/theme:phosphor", Some("#4dff9a"), Some("#020a05")),
        ("@themes/nord:nord", None, None),
    ] {
        shell
            .apply_set_theme(theme_ref, None)
            .unwrap();
        let theme = shell.theme.active();
        let resolve = |token: &str| {
            theme
                .resolve_token_value(token)
                .unwrap()
                .unwrap_or_else(|| panic!("missing {token} in {theme_ref}"))
                .to_string()
        };
        let foreground = phosphor.map(String::from).unwrap_or_else(|| resolve("color.link"));
        let background = screen.map(String::from).unwrap_or_else(|| resolve("color.background"));
        for module_id in [
            "@amber/crt-material",
            "@amber/tube",
            "@amber/status",
            "@amber/console",
            "@phosphor/workspace",
            "@phosphor/rail",
            "@phosphor/scope",
        ] {
            let prefix = format!("{module_id}.crt");
            assert_eq!(resolve(&format!("{prefix}.phosphor")), foreground, "{prefix}");
            assert_eq!(resolve(&format!("{prefix}.screen")), background, "{prefix}");
        }
        assert!(theme.token("@mesh/clock-widget.crt.phosphor").is_none());
    }
}

#[test]
fn accessibility_tokens_reveal_current_user_glass_overrides_when_cleared() {
    const PANEL: &str = "@glass/material.glass.backdrop.panel";
    const LENS: &str = "@glass/material.glass.backdrop.lens";
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(
        mesh_core_module::package::load_installed_module_graph(
            crate::shell::discovery::test_module_graph_path(),
        )
        .unwrap(),
    );
    shell
        .apply_set_theme("@glass/liquid-theme:liquid-glass", None)
        .unwrap();

    let patch = |shell: &mut Shell, tokens: serde_json::Value, accessibility| {
        shell
            .apply_set_theme_tokens(tokens.as_object().unwrap().clone(), accessibility)
            .unwrap();
    };
    let token = |shell: &Shell, name| shell.theme.active().token(name).map(ToString::to_string);

    patch(&mut shell, serde_json::json!({PANEL: "blur(16px)", LENS: "none"}), false);
    patch(&mut shell, serde_json::json!({PANEL: "none", LENS: "none"}), true);
    assert_eq!(token(&shell, PANEL).as_deref(), Some("none"));
    patch(&mut shell, serde_json::json!({PANEL: "blur(21px)"}), false);
    assert_eq!(token(&shell, PANEL).as_deref(), Some("none"));
    assert_eq!(shell.settings.theme.tokens[PANEL], "blur(21px)");
    patch(&mut shell, serde_json::json!({PANEL: null, LENS: null}), true);
    assert_eq!(token(&shell, PANEL).as_deref(), Some("blur(21px)"));
    assert_eq!(token(&shell, LENS).as_deref(), Some("none"));

    let persisted = mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json"))
        .unwrap();
    assert_eq!(persisted.shell().theme.tokens[PANEL], "blur(21px)");
    assert_eq!(persisted.shell().theme.tokens[LENS], "none");
    assert!(persisted.shell().theme.accessibility_tokens.is_empty());
}

#[test]
fn theme_selection_rejects_changed_control_plane_before_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    shell.apply_set_theme("@mesh/test-theme:async", None).unwrap();
    let message = rx.blocking_recv().expect("preparation completion");
    shell.control_plane_revision.shared += 1;
    shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
    assert!(shell.pending_control_plane_commit.is_none());
    assert_ne!(shell.settings.theme.active, "@mesh/test-theme:async");
    let persisted = mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_ne!(persisted.shell().theme.active, "@mesh/test-theme:async");
}

#[test]
fn theme_selection_rejects_changed_graph_and_profile_before_persistence() {
    let lock = settings_env_lock();
    for change_profile in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let _settings = isolated_settings_file_locked(dir.path(), &lock);
        fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
        let mut shell = Shell::new();
        shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        shell.file_watcher_tx = Some(tx);
        shell.apply_set_theme("@mesh/test-theme:async", None).unwrap();
        let message = rx.blocking_recv().expect("preparation completion");
        if change_profile {
            shell.active_profile_id = Some("other".into());
        } else {
            shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "other", "theme.css"));
        }
        shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
        assert!(shell.pending_control_plane_commit.is_none());
        assert_ne!(shell.settings.theme.active, "@mesh/test-theme:async");
        let persisted = mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
        assert_ne!(persisted.shell().theme.active, "@mesh/test-theme:async");
    }
}

#[test]
fn theme_worker_acknowledges_service_call_only_after_durable_commit() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let mut requests = VecDeque::from([CoreRequest::ServiceCall {
        interface: "mesh.theme".into(),
        command: "set_theme".into(),
        payload: serde_json::json!({"theme_id": "@mesh/test-theme:async"}),
        call_id: 456,
        source_instance_id: "@test/caller".into(),
        source_module_id: "@test/caller".into(),
        source_capabilities: mesh_core_capability::CapabilitySet::from_ids(["service.theme.control"]),
    }]);
    shell.drain_requests(&mut requests).unwrap();
    assert!(shell.pending_service_call_routes.contains_key(&456));
    shell.handle_shell_message(&mut VecDeque::new(), rx.blocking_recv().unwrap()).unwrap();
    assert!(shell.pending_service_call_routes.contains_key(&456));
    shell.handle_shell_message(&mut VecDeque::new(), rx.blocking_recv().unwrap()).unwrap();
    assert!(!shell.pending_service_call_routes.contains_key(&456));
    assert_eq!(shell.settings.theme.active, "@mesh/test-theme:async");
}

#[test]
fn stale_theme_worker_settles_service_call_without_committing() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { --color-surface: #123456; }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_source(dir.path(), "async", "theme.css"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let mut requests = VecDeque::from([CoreRequest::ServiceCall {
        interface: "mesh.theme".into(), command: "set_theme".into(),
        payload: serde_json::json!({"theme_id": "@mesh/test-theme:async"}), call_id: 457,
        source_instance_id: "@test/caller".into(), source_module_id: "@test/caller".into(),
        source_capabilities: mesh_core_capability::CapabilitySet::from_ids(["service.theme.control"]),
    }]);
    shell.drain_requests(&mut requests).unwrap();
    assert!(shell.pending_service_call_routes.contains_key(&457));
    let message = rx.blocking_recv().unwrap();
    shell.activation_generation += 1;
    shell.handle_shell_message(&mut VecDeque::new(), message).unwrap();
    assert!(!shell.pending_service_call_routes.contains_key(&457));
    assert!(shell.pending_control_plane_commit.is_none());
    let persisted = mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    assert_ne!(persisted.shell().theme.active, "@mesh/test-theme:async");
}

#[test]
fn unobserved_theme_change_details_remain_readable() {
    let mut shell = Shell::new();
    shell.sync_theme_service_state().unwrap();
    assert!(!shell.has_interface_event_observers("mesh.theme", "ThemeChanged"));
    assert!(!shell.has_interface_event_observers("mesh.theme", "TokenChanged"));
    shell.theme.update_active(|theme| {
        theme.set_token("color.primary", mesh_core_theme::TokenValue::String("#123456".into()),
            mesh_core_theme::ThemeProvenance::UserOverride);
    });
    shell.sync_theme_service_state().unwrap();
    let change = shell.last_theme_change_details.as_ref().unwrap();
    let descriptor = change.descriptor();
    let page = shell.read_theme_details(&serde_json::json!({"revision": descriptor["revision"]}));
    assert_eq!(page["ok"], true);
    let text = page["data"].as_str().unwrap();
    assert!(text.contains("color.primary"));
}

#[test]
fn token_only_theme_observer_receives_revisioned_event() {
    let summary = Arc::new(Mutex::new(Some(ServiceObservationSummary {
        update_services: Vec::new(),
        cached_update_services: Vec::new(),
        interface_events: vec![ServiceInterfaceEventSubscription {
            service: "theme".into(), event: "TokenChanged".into(),
        }],
        ..Default::default()
    })));
    let state = Arc::new(Mutex::new(IndexedRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(IndexedRecordingComponent::new(
        "@test/theme-token-observer", summary, Arc::clone(&state),
    )));
    shell.sync_theme_service_state().unwrap();
    shell.theme.update_active(|theme| {
        theme.set_token("color.primary", mesh_core_theme::TokenValue::String("#123456".into()),
            mesh_core_theme::ThemeProvenance::UserOverride);
    });
    shell.sync_theme_service_state().unwrap();
    let state = state.lock().unwrap();
    assert!(state.handled.iter().any(|event| matches!(event,
        ServiceEvent::InterfaceEvent { name, payload, .. }
        if name == "TokenChanged" && payload["name"] == "color.primary" && payload["value"] == "#123456"
    )));
    assert!(!state.handled.iter().any(|event| matches!(event,
        ServiceEvent::InterfaceEvent { name, .. } if name == "ThemeChanged"
    )));
}

#[test]
fn authoritative_theme_publication_preserves_pending_bound_fields() {
    let mut shell = Shell::new();
    shell.sync_theme_service_state().unwrap();
    shell.apply_bound_service_state(
        "mesh.theme", "mode", serde_json::json!("pending-mode"),
        Some(mesh_core_backend::CallId::from_raw(975)),
    );
    shell.sync_theme_service_state().unwrap();
    assert_eq!(shell.latest_service_state["mesh.theme"].state["mode"], "pending-mode");
    assert!(shell.pending_bound_service_state.contains_key(&("mesh.theme".into(), "mode".into())));
}

#[test]
fn appearance_and_locale_changes_leave_retiring_surfaces_alone() {
    let mut shell = Shell::new();
    for _ in 0..2 {
        shell
            .components
            .push(super::types::ComponentRuntime::new(Box::new(
                RecordingComponent::new(Arc::default()),
            )));
    }
    shell.components[0].pinned_theme = Some(Arc::new(shell.theme.active().clone()));
    for mark in [
        Shell::mark_components_theme_changed,
        Shell::mark_components_locale_changed,
    ] {
        for runtime in &mut shell.components {
            runtime.parent.force_full_present = false;
        }
        mark(&mut shell).unwrap();
        assert!(!shell.components[0].parent.force_full_present);
        assert!(shell.components[1].parent.force_full_present);
    }
}

#[test]
fn paging_through_published_theme_details_builds_no_payload() {
    let mut shell = Shell::new();
    shell.sync_theme_service_state().unwrap();
    let state = shell.latest_service_state["mesh.theme"].state.clone();
    crate::shell::runtime::THEME_PAYLOAD_BUILDS.with(|count| count.set(0));
    let mut offset = 0;
    loop {
        let page = shell.read_theme_details(&serde_json::json!({
            "revision": state["details"]["revision"], "offset": offset
        }));
        assert_eq!(page["ok"], true, "{page}");
        let Some(next) = page["next_offset"].as_u64() else {
            break;
        };
        offset = next;
    }
    assert!(offset > 0, "the document spans several pages");
    let builds = crate::shell::runtime::THEME_PAYLOAD_BUILDS.with(|count| count.get());
    assert_eq!(builds, 0);
}

#[test]
fn authoritative_theme_publication_builds_payload_once() {
    let mut shell = Shell::new();
    crate::shell::runtime::THEME_PAYLOAD_BUILDS.with(|count| count.set(0));
    shell.sync_theme_service_state().unwrap();
    let builds = crate::shell::runtime::THEME_PAYLOAD_BUILDS.with(|count| count.get());
    assert_eq!(builds, 1, "one committed theme publication builds one snapshot");
}

#[test]
fn shell_theme_context_update_is_a_single_theme_revision_and_restyles_without_remount() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let modules = dir.path().join("modules");
    let theme_dir = modules.join("theme");
    fs::create_dir_all(&theme_dir).unwrap();
    fs::write(
        theme_dir.join("module.json"),
        serde_json::json!({
            "name": "@test/theme", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "theme", "provides": {"themes": [{
                "id": "ctx", "label": "Context", "modes": {"default": "theme.css"},
                "default_mode": "default"
            }]}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        theme_dir.join("theme.css"),
        ":root { --spacing-md: 12px; } @context (density: compact) { :root { --spacing-md: 6px; } }",
    )
    .unwrap();
    let card_dir = modules.join("card");
    fs::create_dir_all(&card_dir).unwrap();
    fs::write(
        card_dir.join("module.json"),
        serde_json::json!({
            "name": "@test/card", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "surface": {"anchor": "top", "layer": "top", "visible_on_start": true}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        card_dir.join("main.mesh"),
        r#"<template><box class="card"><text>{mounted_token}</text></box></template>
<script lang="luau">
mounted_token = "initial-mount"
</script>
<style>
.card { width: 100px; padding: var(--spacing-md); }
@context (density: compact) {
  .card { width: 64px; }
}
</style>"#,
    )
    .unwrap();
    let desk_dir = modules.join("desk");
    fs::create_dir_all(&desk_dir).unwrap();
    fs::write(
        desk_dir.join("module.json"),
        serde_json::json!({
            "name": "@test/desk", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "composition", "compose": {
                "resources": {"theme": "@test/theme"},
                "roots": {"@test/card#default": {"module": "@test/card"}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.path().join("module.json"),
        serde_json::json!({"mesh": {
            "schemaVersion": 1, "modulesDir": "modules", "modules": {
                "@test/theme": {"kind": "theme", "path": "theme"},
                "@test/card": {"kind": "ui", "path": "card"},
                "@test/desk": {"kind": "composition", "path": "desk"}
            }
        }})
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("profiles")).unwrap();
    fs::write(
        dir.path().join("profiles/desk.json"),
        serde_json::json!({
            "schemaVersion": 3, "revision": 1,
            "from": {"module": "@test/desk"},
            "roots": {},
            "settings": {"shell": {"theme": {"active": "@test/theme:ctx"}}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(dir.path().join("active-profile"), "desk\n").unwrap();

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    for _ in 0..3 {
        shell.render_components().unwrap();
        shell
            .presentation_engine
            .testing_set_surface_configured("@test/card#default", true);
    }

    assert_eq!(shell.components.len(), 1);
    let component_ptr_before =
        (&*shell.components[0].component) as *const dyn types::ShellComponent as *const () as usize;
    assert_eq!(
        shell.theme.active().token("spacing.md").unwrap().to_string(),
        "12px"
    );
    let card_width = |shell: &Shell| -> f32 {
        let tree = shell.components[0].component.last_widget_tree().unwrap();
        tree.children[0].layout.width
    };
    assert_eq!(card_width(&shell), 100.0);

    // Update `shell.theme.context` via settings reload.
    let mut store = mesh_core_config::SettingsStore::load_from(&shell.settings_watch.path).unwrap();
    store.set_namespace(
        mesh_core_config::SHELL_NAMESPACE,
        serde_json::json!({ "theme": { "context": { "density": "compact" } } }),
    );
    store.save().unwrap();
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = std::time::Instant::now();
    crate::shell::runtime::THEME_PAYLOAD_BUILDS.with(|count| count.set(0));
    let before_revision = shell.theme.active().revision();
    let mut requests = shell.reload_locale_if_settings_changed().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let after_revision = shell.theme.active().revision();
    let builds = crate::shell::runtime::THEME_PAYLOAD_BUILDS.with(|count| count.get());

    assert_eq!(
        after_revision,
        before_revision + 1,
        "shell.theme.context update must advance theme.revision() by exactly 1"
    );
    assert_eq!(builds, 1, "one theme revision publishes once");
    assert_eq!(
        shell.theme.active().token("spacing.md").unwrap().to_string(),
        "6px"
    );
    assert_eq!(shell.components.len(), 1);
    let component_ptr_after =
        (&*shell.components[0].component) as *const dyn types::ShellComponent as *const () as usize;
    assert_eq!(
        component_ptr_before, component_ptr_after,
        "component instance must be restyled in place without remounting"
    );

    // Re-render and verify the component's @context rule took effect in place.
    for _ in 0..3 {
        shell.render_components().unwrap();
    }
    assert_eq!(card_width(&shell), 64.0);
}

#[test]
fn sounds_follow_the_theme_until_the_user_chooses_a_sound_theme() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(dir.path().join("theme.css"), ":root { }").unwrap();
    let mut shell = Shell::new();
    shell.installed_module_graph = Some(graph_with_theme_recommending(
        dir.path(),
        "glassy",
        "theme.css",
        r#"{"sounds":["@test/missing","@test/glass"]}"#,
    ));
    let pack = |id: &str| mesh_core_resources::SoundPackBindings {
        module_id: format!("@test/{id}"),
        pack_id: id.into(),
        label: id.into(),
        inherits: None,
        cues: [(
            "notification".to_owned(),
            mesh_core_resources::SoundBinding {
                target: mesh_core_resources::SoundTarget::File(format!("/{id}/ping.oga").into()),
                gain: 1.0,
            },
        )]
        .into(),
    };
    Arc::make_mut(&mut shell.resource_snapshot).sounds = mesh_core_resources::SoundRegistry::new(
        vec![pack("calm"), pack("glass"), pack("wood")],
        vec!["@test/calm".into()],
        Vec::new(),
    );
    let state = |shell: &Shell| {
        let resources =
            &shell.latest_service_state["mesh.theme"].state["system_resources"];
        (
            resources["sound_theme"].clone(),
            resources["active_sound_theme"].clone(),
        )
    };

    shell
        .apply_set_theme("@mesh/test-theme:glassy", None)
        .unwrap();
    assert_eq!(shell.settings.sounds.theme, None, "following writes nothing");
    assert_eq!(state(&shell), (serde_json::Value::Null, "@test/glass".into()));

    shell.apply_set_sound_theme("@test/wood").unwrap();
    assert_eq!(state(&shell), ("@test/wood".into(), "@test/wood".into()));

    shell.apply_set_sound_theme("@test/unknown").unwrap();
    assert_eq!(shell.settings.sounds.theme.as_deref(), Some("@test/wood"));

    shell.apply_set_sound_theme("").unwrap();
    assert_eq!(state(&shell), (serde_json::Value::Null, "@test/glass".into()));
}

#[test]
fn keybind_remap_clear_reassign_and_rejection_survive_a_shell_restart() {
    let dir = tempfile::tempdir().unwrap();
    let _env = isolated_settings_file(dir.path());
    let mut shell = Shell::new();
    let surface = "@test/recording";
    let action = |name: &str, key: &str, kind: &str| mesh_core_debug::DebugKeybindEntry {
        surface_id: surface.into(),
        module_id: surface.into(),
        action_id: name.into(),
        scope: "surface".into(),
        key: key.into(),
        accessibility_shortcut: key.into(),
        trigger_kind: kind.into(),
        source: if kind == "auto" {
            "auto".into()
        } else {
            "module_default".into()
        },
        ..Default::default()
    };
    shell.register_component(Box::new(RecordingComponent::with_keybinds(
        Arc::new(Mutex::new(Vec::new())),
        vec![
            action("open", "a", "auto"),
            action("filter", "q", "shortcut"),
            action("select", "123456789", "ordinal"),
        ],
    )));
    let capabilities = mesh_core_capability::CapabilitySet::from_ids(["service.keybinds.control"]);
    let call = |shell: &mut Shell, command: &str, payload: serde_json::Value| {
        shell.dispatch_service_command(
            "mesh.keybinds",
            command,
            &payload,
            "@mesh/keybind-help",
            &capabilities,
        )
    };
    let remap = |shell: &mut Shell, surface: &str, action: &str, key: &str| {
        call(
            shell,
            "remap",
            serde_json::json!({"surface":surface,"action":action,"key":key}),
        )
    };
    for (name, key, reason) in [
        ("open", "q", "shortcut_conflict"),
        ("open", "1", "shortcut_conflict"),
        ("open", "CTRL+H", "shortcut_conflict"),
        ("open", "Tab", "shortcut_reserved"),
        ("open", "Ctrl+C", "shortcut_reserved"),
        ("open", "Ctrl+Ctrl+x", "shortcut_invalid"),
        ("select", "t", "shortcut_ordinal"),
        ("undeclared", "a", "shortcut_unknown_action"),
    ] {
        let response = remap(&mut shell, surface, name, key);
        assert_eq!(response["ok"], false, "{response}");
        assert!(
            response["error"].as_str().unwrap_or("").contains(reason),
            "{name} {key}: {response}"
        );
    }
    for (target, name, key) in [
        ("shell", "help", "ctrl+/"),
        (surface, "open", "Ctrl+Shift+ž"),
        (surface, "filter", "a"),
        (surface, "select", "Alt+3"),
    ] {
        let response = remap(&mut shell, target, name, key);
        assert_eq!(response["ok"], true, "{response}");
    }
    shell
        .apply_set_keyboard_setting(
            "assigned",
            serde_json::json!({"@mesh/dock":{"find":"q","open":"s"}}),
        )
        .unwrap();
    shell
        .apply_set_keyboard_setting("assigned", serde_json::json!({"@mesh/bar":{"launch":"z"}}))
        .unwrap();
    shell
        .apply_set_keyboard_setting("assigned", serde_json::json!({"@mesh/dock":{"find":"w"}}))
        .unwrap();
    assert_eq!(shell.settings.keyboard.assigned["@mesh/dock"].len(), 1);
    assert_eq!(shell.settings.keyboard.assigned["@mesh/bar"]["launch"], "z");
    for (target, name) in [("shell", "help"), (surface, "filter")] {
        let response = call(
            &mut shell,
            "clear",
            serde_json::json!({"surface":target,"action":name}),
        );
        assert_eq!(response["ok"], true, "{response}");
    }
    let response = call(&mut shell, "reassign", serde_json::json!({}));
    assert_eq!(response["ok"], true, "{response}");
    let restarted = Shell::new();
    let keyboard = &restarted.settings.keyboard;
    assert!(keyboard.assigned.is_empty());
    assert!(keyboard.shell_shortcuts.is_empty());
    let overrides = &keyboard.surface_shortcuts[surface];
    assert_eq!(overrides["open"].key.as_deref(), Some("Ctrl+Shift+ž"));
    assert_eq!(overrides["select"].key.as_deref(), Some("Alt+3"));
    assert!(!overrides.contains_key("filter"));
    let persisted =
        mesh_core_config::SettingsStore::load_from(&dir.path().join("settings.json")).unwrap();
    let raw = &persisted.to_value()["shell"]["keyboard"];
    assert!(raw.get("assigned").is_none());
    assert!(raw.get("shell_shortcuts").is_none());
    assert!(raw["surface_shortcuts"][surface].get("filter").is_none());
}

#[test]
fn keybind_preferences_and_assignment_cache_follow_the_user_across_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let _env = isolated_settings_file(dir.path());
    let graph_path = dir.path().join("module.json");
    fs::write(&graph_path, "{}").unwrap();
    let profiles = dir.path().join("profiles");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(profiles.join("default.json"),r#"{"schemaVersion":3,"roots":{},"settings":{"shell":{"keyboard":{"hint_mode":"hold","assigned":{"@mesh/bar":{"old":"w"}}},"i18n":{"locale":"sk-SK"}}}}"#).unwrap();
    fs::write(
        profiles.join("work.json"),
        r#"{"schemaVersion":3,"roots":{},"settings":{}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("active-profile"), "default\n").unwrap();
    let mut shell = Shell::new();
    assert_eq!(shell.active_profile_id.as_deref(), Some("default"));
    for (field, value) in [
        ("key_priority", serde_json::json!("zx")),
        ("hint_mode", serde_json::json!("toggle")),
        ("hint_corner", serde_json::json!("top-left")),
        ("assigned", serde_json::json!({"@mesh/bar":{"find":"z"}})),
        (
            "shell_shortcuts",
            serde_json::json!({"help":{"key":"Ctrl+/"}}),
        ),
    ] {
        shell.apply_set_keyboard_setting(field, value).unwrap();
    }
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path).unwrap();
    let profile = paths.load("default").unwrap();
    assert_eq!(profile.settings["shell"]["i18n"]["locale"], "sk-SK");
    assert_eq!(
        profile.settings["shell"]["keyboard"],
        serde_json::json!({"shell_shortcuts":{"help":{"key":"Ctrl+/"}}})
    );
    fs::write(dir.path().join("active-profile"), "work\n").unwrap();
    let another = Shell::new();
    assert_eq!(another.active_profile_id.as_deref(), Some("work"));
    let keyboard = &another.settings.keyboard;
    assert_eq!(keyboard.key_priority, "zx");
    assert_eq!(keyboard.hint_mode, "toggle");
    assert_eq!(keyboard.hint_corner, "top-left");
    assert_eq!(keyboard.assigned["@mesh/bar"]["find"], "z");
    assert!(keyboard.shell_shortcuts.is_empty());
}

#[test]
fn theme_backdrop_readiness_tracks_startup_failure_and_recovery_at_the_same_path() {
    let dir = tempfile::tempdir().unwrap();
    let _env = isolated_settings_file(dir.path());
    let path = dir.path().join("photo.png");
    let file = path.to_str().unwrap();
    fs::write(
        dir.path().join("settings.json"),
        serde_json::json!({"shell":{"render":{"backdrop":{"image":file}}}}).to_string(),
    )
    .unwrap();
    let check = |shell: &Shell, ready: bool| {
        let state = &shell.latest_service_state["mesh.theme"].state;
        assert_eq!(state["backdrop_image"], file);
        assert_eq!(state["backdrop_ready"], ready);
    };
    let mut shell = Shell::new();
    shell.sync_theme_service_state().unwrap();
    check(&shell, false);
    fs::write(&path, "invalid image").unwrap();
    shell.apply_set_backdrop_image(file).unwrap();
    check(&shell, false);
    {
        let mut encoder = png::Encoder::new(fs::File::create(&path).unwrap(), 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[12, 72, 131]).unwrap();
        writer.finish().unwrap();
    }
    shell.apply_set_backdrop_image(file).unwrap();
    check(&shell, true);
    let mut restarted = Shell::new();
    restarted.sync_theme_service_state().unwrap();
    check(&restarted, true);
    fs::write(&path, "no longer an image").unwrap();
    restarted.apply_set_backdrop_image(file).unwrap();
    check(&restarted, false);
}

use super::super::*;
use super::common::*;
use std::fs;
use std::path::PathBuf;

#[test]
fn shipped_language_popover_reads_locale_from_the_shell_service() {
    let source_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/frontend/language-popover/src/main.mesh");
    let source = fs::read_to_string(source_path).unwrap();

    assert!(
        !source.contains("self.storage") && !source.contains("stored_locale"),
        "language-popover must not restore a stale component-local locale"
    );
}

#[test]
fn shipped_volume_widget_manifest_uses_explicit_localized_keybind_text() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/frontend/volume-widget");
    let loaded = load_module_manifest(&dir).unwrap();

    assert!(
        loaded.diagnostics.iter().all(|diagnostic| {
            !diagnostic
                .message
                .contains("looks like an i18n key but is a raw literal string")
        }),
        "shipped volume widget manifest should not use ambiguous raw i18n keys: {:?}",
        loaded.diagnostics
    );
    assert_eq!(
        loaded.manifest.mesh.i18n.default_locale.as_deref(),
        Some("en")
    );
    assert!(loaded.manifest.mesh.i18n.supported_locales.is_empty());
    assert!(
        loaded
            .manifest
            .mesh
            .contributes
            .i18n
            .iter()
            .any(|entry| entry.locale == "en" && entry.path == "config/i18n/en.json")
    );
    assert!(
        loaded
            .manifest
            .mesh
            .contributes
            .i18n
            .iter()
            .any(|entry| entry.locale == "sk" && entry.path == "config/i18n/sk.json")
    );

    let action = loaded
        .manifest
        .mesh
        .contributes
        .keybinds
        .actions
        .get("mute")
        .expect("volume widget mute keybind");
    assert_eq!(
        action.label,
        Some(crate::manifest::LocalizedText::Translation {
            key: "keybind.mute.label".into(),
            fallback: "Mute audio".into(),
        })
    );
    assert_eq!(
        action.description,
        Some(crate::manifest::LocalizedText::Translation {
            key: "keybind.mute.description".into(),
            fallback: "Toggle audio mute".into(),
        })
    );
    assert_eq!(
        action.category,
        Some(crate::manifest::LocalizedText::Translation {
            key: "keybind.category.audio".into(),
            fallback: "Audio".into(),
        })
    );
}

#[test]
fn shipped_module_graph_loads_repo_module_fixture() {
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();

    assert!(
        graph
            .frontend_modules()
            .into_iter()
            .any(|module| module.id == "@mesh/settings")
    );
    assert!(graph.module("@mesh/composition-editor").is_some());
    let component_ids: std::collections::HashSet<_> = graph
        .modules_by_kind(ModuleKind::Ui)
        .into_iter()
        .filter(|module| !module.manifest.mesh.has_default_placement())
        .map(|module| module.id.as_str())
        .collect();
    assert!(component_ids.contains("@mesh/audio-popover"));
    assert!(component_ids.contains("@mesh/bubble-options"));
    assert!(component_ids.contains("@mesh/quick-settings"));
    assert!(component_ids.contains("@mesh/theme-selector"));
    assert!(graph.module("@mesh/language-popover").unwrap().enabled);
    assert_eq!(
        graph
            .module("@mesh/navigation-bar")
            .unwrap()
            .manifest_source,
        ModuleManifestSource::CanonicalModuleJson
    );
    assert_eq!(
        graph
            .module("@mesh/audio-interface")
            .unwrap()
            .manifest_source,
        ModuleManifestSource::CanonicalModuleJson
    );
    assert_eq!(
        graph.module("@mesh/icons-default").unwrap().manifest_source,
        ModuleManifestSource::CanonicalModuleJson
    );
    assert_eq!(
        graph.declared_interface("mesh.audio").unwrap().module_id,
        "@mesh/audio-interface"
    );
    assert!(
        graph
            .interface_contract("mesh.audio")
            .unwrap()
            .methods
            .iter()
            .any(|method| method.name == "play_sound")
    );
    assert_eq!(graph.backend_providers_for_interface("mesh.audio").len(), 2);
    assert_eq!(
        graph.active_provider("mesh.audio").unwrap().module_id,
        "@mesh/pipewire-audio"
    );
    assert!(
        graph
            .backend_providers_for_interface("mesh.audio")
            .iter()
            .any(|provider| provider.module_id == "@mesh/pulseaudio-audio")
    );
    let layout = graph.layout_entrypoint().unwrap();
    assert_eq!(layout.module_id, "@mesh/navigation-bar");
    assert_eq!(layout.entrypoint_id, "main");
    assert!(graph.frontend_entrypoints().iter().any(|entrypoint| {
        entrypoint.module_id == "@mesh/navigation-bar"
            && entrypoint.source.local_id == "main"
            && entrypoint.path == "src/main.mesh"
    }));
    assert!(
        graph
            .settings_schemas()
            .iter()
            .any(|settings| settings.namespace == "@mesh/navigation-bar")
    );
    let navigation_settings = graph
        .settings_schemas()
        .iter()
        .find(|settings| settings.namespace == "@mesh/navigation-bar")
        .expect("navigation props schema");
    assert_eq!(
        navigation_settings.schema["properties"]["blur_enabled"]["type"],
        serde_json::json!("bool")
    );
    assert_eq!(
        navigation_settings.schema["properties"]["blur_radius"]["type"],
        serde_json::json!("size")
    );
    assert!(
        graph
            .keybind_actions()
            .iter()
            .any(|keybind| keybind.module_id == "@mesh/volume-widget"
                && keybind.action_id == "mute")
    );
    assert!(
        graph
            .icon_requirements()
            .iter()
            .any(|icon| icon.module_id == "@mesh/volume-widget"
                && icon.name == "audio-volume-high"
                && icon.required)
    );
    assert!(
        graph
            .icon_pack_contributions()
            .iter()
            .any(|icon_pack| icon_pack.module_id == "@mesh/icons-default"
                && icon_pack.id == "default")
    );
}

#[test]
fn shipped_graph_approves_hyprland_event_stream_capabilities() {
    let root = RootModuleGraphManifest::from_path(shipped_graph_path()).unwrap();
    let policy = mesh_core_capability::CapabilityPolicy::from_approvals(root.capability_approvals);
    let effective = policy
        .resolve(
            "@mesh/hyprland-wm",
            &[],
            &[
                "exec.argv:nc:[\"-U\",\"*\"]".into(),
                "exec.argv:socat:[\"-\",\"UNIX-CONNECT:*\"]".into(),
            ],
        )
        .unwrap();

    assert!(
        effective
            .granted_ids()
            .any(|id| id == "exec.argv:nc:[\"-U\",\"*\"]")
    );
    assert!(
        effective
            .granted_ids()
            .any(|id| id == "exec.argv:socat:[\"-\",\"UNIX-CONNECT:*\"]")
    );
}

#[test]
fn shipped_debug_inspector_resolves_its_cataloged_activation_capabilities() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let root = RootModuleGraphManifest::from_path(shipped_graph_path()).unwrap();
    let loaded =
        load_module_manifest(&workspace_root.join("modules/frontend/debug-inspector")).unwrap();
    let policy = mesh_core_capability::CapabilityPolicy::from_approvals(root.capability_approvals);
    let effective = policy
        .resolve(
            &loaded.manifest.name,
            &loaded.manifest.mesh.capabilities.required,
            &loaded.manifest.mesh.capabilities.optional,
        )
        .expect("shipped debug inspector capabilities should activate");

    assert_eq!(
        effective.granted_ids().collect::<Vec<_>>(),
        vec![
            "locale.read",
            "service.debug.control",
            "service.debug.read",
            "shell.surface"
        ]
    );
}

#[test]
fn shipped_module_graph_preserves_volume_widget_localized_keybind_text() {
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();
    let keybind = graph
        .keybind_actions()
        .iter()
        .find(|keybind| keybind.module_id == "@mesh/volume-widget" && keybind.action_id == "mute")
        .expect("volume widget mute keybind contribution");

    assert_eq!(
        keybind.label.as_ref(),
        Some(&crate::manifest::LocalizedText::Translation {
            key: "keybind.mute.label".into(),
            fallback: "Mute audio".into(),
        })
    );
    assert_eq!(
        keybind.description.as_ref(),
        Some(&crate::manifest::LocalizedText::Translation {
            key: "keybind.mute.description".into(),
            fallback: "Toggle audio mute".into(),
        })
    );
    assert_eq!(
        keybind.category.as_ref(),
        Some(&crate::manifest::LocalizedText::Translation {
            key: "keybind.category.audio".into(),
            fallback: "Audio".into(),
        })
    );
}

#[test]
fn shipped_module_diagnostics_report_missing_navigation_icon() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let mut navigation =
        load_module_manifest(&workspace_root.join("modules/frontend/navigation-bar")).unwrap();
    // This test isolates icon diagnostics from the graph's required-module
    // activation gate.
    std::sync::Arc::make_mut(&mut navigation.manifest).mesh.uses.modules.clear();
    std::sync::Arc::make_mut(&mut navigation.manifest).mesh.dependencies.modules.clear();
    std::sync::Arc::make_mut(&mut navigation.manifest)
        .mesh
        .icon_requirements
        .required
        .push("missing-shipped-proof-icon".into());
    let icons = load_module_manifest(&workspace_root.join("modules/icon-packs/default")).unwrap();
    let root = root_with_modules(
        &[
            ("@mesh/navigation-bar", ModuleKind::Ui),
            ("@mesh/icons-default", ModuleKind::IconPack),
        ],
        &[],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, vec![navigation, icons]).unwrap();
    let diagnostic = graph
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.status == "missing_required_icon")
        .unwrap();

    assert_eq!(diagnostic.module_id, "@mesh/navigation-bar");
    assert!(
        diagnostic
            .contribution_id
            .as_deref()
            .is_some_and(|id| id.contains("required:missing-shipped-proof-icon"))
    );
}

#[test]
fn shipped_frontend_colors_and_icons_follow_module_contracts() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    for module in [
        "navigation-bar",
        "battery-widget",
        "volume-widget",
        "settings-widget",
        "theme-widget",
        "brightness-widget",
        "xp-shell",
        "settings",
        "monitor-identify",
        "lock-screen",
        "dynamic-island",
        "debug-inspector",
    ] {
        let module_dir = workspace_root.join("modules/frontend").join(module);
        let loaded = load_module_manifest(&module_dir).unwrap();
        let icons = &loaded.manifest.mesh.icon_requirements;
        let mut sources = Vec::new();
        collect_mesh_files(&module_dir.join("src"), &mut sources);
        assert!(!sources.is_empty(), "no components in {module}");
        for path in sources {
            let source = fs::read_to_string(&path).unwrap();
            let scan = installed_graph::scan_mesh_source(&source);
            for icon in scan.icon_names {
                assert!(
                    icons.required.contains(&icon) || icons.optional.contains(&icon),
                    "{} uses undeclared icon '{icon}'",
                    path.display()
                );
            }
            assert!(
                scan.color_literals.is_empty(),
                "{} has literal colours: {:?}",
                path.display(),
                scan.color_literals
            );
        }
    }
}

#[test]
fn shipped_frontend_translation_keys_are_declared() {
    // End-to-end guard for the Luau scan. The substring scanner this replaced
    // matched the `t(` inside `string.format(`, so shipped modules reported
    // format strings such as `%d%%` as undeclared translation keys. Every key
    // the scanner now reports must be a real key in the module's own catalog.
    use crate::package::installed_graph::extract_t_keys_from_mesh_source;

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let frontend_root = workspace_root.join("modules/frontend");
    let mut checked_modules = 0;
    let mut checked_keys = 0;

    for entry in fs::read_dir(&frontend_root).unwrap().flatten() {
        let module_dir = entry.path();
        if !module_dir.is_dir() {
            continue;
        }
        let Ok(loaded) = load_module_manifest(&module_dir) else {
            continue;
        };
        let Some(default_locale) = loaded.manifest.mesh.i18n.default_locale.clone() else {
            continue;
        };
        let Some(contribution) = loaded
            .manifest
            .mesh
            .contributes
            .i18n
            .iter()
            .find(|contribution| contribution.locale == default_locale)
        else {
            continue;
        };
        let Ok(catalog) = fs::read_to_string(module_dir.join(&contribution.path)) else {
            continue;
        };
        let catalog: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&catalog).unwrap();
        checked_modules += 1;

        let mut sources = Vec::new();
        collect_mesh_files(&module_dir.join("src"), &mut sources);
        for source_path in sources {
            let content = fs::read_to_string(&source_path).unwrap();
            for key in extract_t_keys_from_mesh_source(&content) {
                checked_keys += 1;
                assert!(
                    catalog.contains_key(&key),
                    "{} calls t('{key}') but it is not in the '{default_locale}' catalog",
                    source_path.display()
                );
            }
        }
    }

    assert!(
        checked_modules > 0 && checked_keys > 0,
        "expected to check real shipped modules; got {checked_modules} modules, {checked_keys} keys"
    );
}

#[test]
fn shipped_locale_usage_inventory_includes_props_and_manifest_metadata() {
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();

    let audio_keys = graph.localized_keys("@mesh/audio-popover");
    for key in ["var.track_width", "var.track_height", "var.anim_ms"] {
        assert!(
            audio_keys.contains(&key.to_string()),
            "missing prop key {key}"
        );
    }

    let volume_keys = graph.localized_keys("@mesh/volume-widget");
    for key in [
        "keybind.mute.label",
        "keybind.mute.description",
        "keybind.category.audio",
    ] {
        assert!(
            volume_keys.contains(&key.to_string()),
            "missing manifest key {key}"
        );
    }

    let settings_keys = graph.localized_keys("@mesh/settings");
    assert!(
        settings_keys.contains(&"settings.title".to_string()),
        "missing surface metadata key"
    );
}

// cargo test -p mesh-core-module --release -- shipped_module_luau_scan_cost --ignored --nocapture
#[test]
#[ignore = "release-only graph-scan cost measurement"]
fn shipped_module_luau_scan_cost() {
    use crate::package::installed_graph::scan_mesh_source;
    use std::time::Instant;

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let mut sources = Vec::new();
    collect_mesh_files(&workspace_root.join("modules"), &mut sources);
    let contents: Vec<String> = sources
        .iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect();
    let lines: usize = contents.iter().map(|c| c.lines().count()).sum();

    use rayon::prelude::*;
    let shared_started = Instant::now();
    let shared_found: usize = contents
        .par_iter()
        .map(|content| {
            let scan = scan_mesh_source(content);
            scan.icon_names.len()
                + scan.static_calls.t_keys.len()
                + scan.static_calls.publish_channels.len()
                + scan.keybind_subscriptions.len()
        })
        .sum();
    let shared = shared_started.elapsed();

    eprintln!(
        "scanned {} .mesh files ({lines} lines), {shared_found} static scan facts: shared parse {shared:?}",
        contents.len()
    );
}

/// Every shipped theme is a discoverable module contributing through
/// `mesh.contributes.themes`. Themes that live outside a discovery root, or that
/// declare the frontend-only `mesh.theme` section, never reach the graph's
/// theme catalog, which leaves the settings surface offering only the theme
/// that happens to be active.
#[test]
fn shipped_themes_are_discoverable_modules_that_contribute_theme_packs() {
    let themes_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/themes");
    let mut ids = Vec::new();

    for entry in fs::read_dir(&themes_dir).expect("shipped themes directory") {
        let dir = entry.expect("theme directory entry").path();
        if !dir.is_dir() {
            continue;
        }
        let loaded = load_module_manifest(&dir)
            .unwrap_or_else(|error| panic!("{} must be a valid module: {error}", dir.display()));
        assert_eq!(
            loaded.manifest.mesh.kind,
            ModuleKind::Theme,
            "{} must declare mesh.kind theme",
            dir.display()
        );

        let contributions = &loaded.manifest.mesh.contributes.themes;
        assert!(
            !contributions.is_empty(),
            "{} must contribute a theme pack",
            dir.display()
        );
        for theme in contributions {
            assert!(
                !theme.modes.is_empty(),
                "theme {} must declare at least one mode",
                theme.id
            );
            for path in theme.modes.values() {
                assert!(
                    dir.join(path).exists(),
                    "theme {} names a missing stylesheet {path}",
                    theme.id
                );
            }
            ids.push(theme.id.clone());
        }
    }

    ids.sort();
    assert!(
        ids.len() >= 5,
        "the shell ships a choice of themes, found only {ids:?}"
    );
}

#[test]
fn every_shipped_provider_implements_a_typed_contract() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let graph = crate::package::load_authoring_snapshot(&root.join("config/module.json"))
        .expect("shipped graph loads");
    let untyped = graph
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.status == "missing_interface_contract")
        .map(|diagnostic| diagnostic.message.clone())
        .collect::<Vec<_>>();
    assert!(untyped.is_empty(), "{untyped:#?}");
    for backend in graph.backend_modules() {
        for implemented in backend.manifest.mesh.implementations() {
            let interface = mesh_core_service::canonical_interface_name(&implemented.interface);
            assert!(
                graph.active_provider(&interface).is_some()
                    || graph.backend_providers_for_interface(&interface).len() > 1,
                "{interface} from {} has no active provider",
                backend.id
            );
        }
    }
}

#[test]
fn shipped_tray_and_http_providers_have_valid_contracts_and_host_grants() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let catalog = mesh_core_capability::CapabilityCatalog::builtin();
    for directory in [
        "interfaces/tray",
        "backend/status-notifier-tray",
        "backend/open-meteo-weather",
        "backend/mpris-media",
    ] {
        let loaded = load_module_manifest(&root.join("modules").join(directory)).unwrap();
        assert!(
            !loaded
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == ModuleManifestDiagnosticSeverity::Error),
            "{directory}: {:?}",
            loaded.diagnostics
        );
        for capability in loaded
            .manifest
            .mesh
            .capabilities
            .required
            .iter()
            .chain(&loaded.manifest.mesh.capabilities.optional)
        {
            catalog
                .validate(capability)
                .unwrap_or_else(|error| panic!("{directory}: {error}"));
        }
    }
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();
    assert!(
        graph.interface_contract("mesh.tray").is_some(),
        "{:?}",
        graph.diagnostics()
    );
}

#[test]
fn every_shipped_contract_generates_rust_bindings_and_a_descriptor() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let graph = crate::package::load_authoring_snapshot(&root.join("config/module.json"))
        .expect("shipped graph loads");
    assert!(!graph.interface_contracts().is_empty());
    for (interface, contract) in graph.interface_contracts() {
        let compiled = contract
            .compile(mesh_core_service::DeclarationProvenance::unknown())
            .unwrap_or_else(|error| panic!("{interface}: {error}"));
        if let Err(error) = mesh_core_service::generate_rust_bindings(&compiled) {
            panic!("{interface}: {error}");
        }
        serde_json::to_value(compiled.descriptor()).expect("descriptor serializes");
    }
}

#[test]
fn shipped_proxy_event_diagnostics_match_unfiltered_component_parsing() {
    use crate::package::installed_graph::extract_frontend_interface_event_subscriptions;

    let mut files = Vec::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../modules");
    collect_mesh_files(&root, &mut files);
    assert!(!files.is_empty());
    for path in files {
        let source = fs::read_to_string(&path).unwrap();
        let mut expected = mesh_core_component::parse_component(&source)
            .ok()
            .and_then(|component| component.script)
            .map(|script| script.metadata.interface_event_subscriptions)
            .unwrap_or_default();
        expected.sort();
        expected.dedup();
        assert_eq!(
            extract_frontend_interface_event_subscriptions(&source),
            expected,
            "{}",
            path.display()
        );
    }
}

#[test]
fn shipped_components_pass_the_accessibility_lint() {
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();
    let failures: Vec<String> = graph
        .accessibility_diagnostics()
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.status, diagnostic.message))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shipped_modules_have_their_required_capabilities_approved() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let root = RootModuleGraphManifest::from_path(shipped_graph_path()).unwrap();
    let approved = root.capability_approvals.clone();
    let policy = mesh_core_capability::CapabilityPolicy::from_approvals(root.capability_approvals);
    let graph = load_installed_module_graph(shipped_graph_path()).unwrap();
    let catalog = graph.capability_catalog();
    let mut failures = Vec::new();
    for kind in fs::read_dir(workspace_root.join("modules")).unwrap() {
        for module in fs::read_dir(kind.unwrap().path()).unwrap() {
            let dir = module.unwrap().path();
            if !dir.join("module.json").is_file() {
                continue;
            }
            let loaded = load_module_manifest(&dir).unwrap();
            let manifest = &loaded.manifest;
            if !approved.contains_key(&manifest.name) {
                continue;
            }
            if let Err(error) = policy.resolve_in(
                catalog,
                &manifest.name,
                &manifest.mesh.capabilities.required,
                &manifest.mesh.capabilities.optional,
            ) {
                failures.push(format!("{}: {error}", manifest.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shipped_side_docks_follow_the_dock_side_preference() {
    let modules = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../modules");
    let manifests = ["frontend", "compositions"]
        .iter()
        .flat_map(|kind| fs::read_dir(modules.join(kind)).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|dir| dir.join("module.json").is_file())
        .map(|dir| load_module_manifest(&dir).unwrap().manifest)
        .collect::<Vec<_>>();
    let anchors = |composition: &str, side: &str, instances: &[&str]| {
        let profile = ShellProfile::from_json_str(&format!(
            r#"{{"schemaVersion":3,"from":{{"module":"{composition}"}}}}"#
        ))
        .unwrap();
        let resolved = composition::resolve_layout(&profile, manifests.iter().map(|manifest| &**manifest))
            .unwrap()
            .to_profile();
        let store = effective_profile_settings(
            mesh_core_config::SettingsStore::from_value(
                "settings.json",
                serde_json::json!({"shell":{"layout":{"dock_side":side}}}),
            )
            .unwrap(),
            Some(&resolved),
        )
        .unwrap();
        instances
            .iter()
            .map(|instance| {
                store
                    .namespace(instance)
                    .get("surface")
                    .and_then(|surface| surface.get("anchor"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .collect::<Vec<_>>()
    };
    let some = |anchor: &str| Some(anchor.to_owned());

    let bubblegum = ["@mesh/glass-bar#default", "@mesh/glass-notifications#default"];
    for side in ["layout", "left"] {
        assert_eq!(
            anchors("@mesh/bubblegum-desktop", side, &bubblegum),
            [some("left"), some("right")]
        );
    }
    assert_eq!(
        anchors("@mesh/bubblegum-desktop", "right", &bubblegum),
        [some("right"), some("left")]
    );

    let meridian = ["@mesh/meridian-console#default"];
    assert_eq!(anchors("@mesh/meridian-desktop", "left", &meridian), [some("left")]);
    assert_eq!(anchors("@mesh/meridian-desktop", "right", &meridian), [some("right")]);

    assert_eq!(
        anchors(
            "@mesh/phosphor-desktop",
            "right",
            &["@mesh/phosphor-rail#default", "@mesh/phosphor-workspace#default"]
        ),
        [some("right"), some("right")]
    );
    assert_eq!(
        anchors(
            "@mesh/ledger-desktop",
            "right",
            &["@mesh/ledger-workspace#default", "@mesh/glass-notifications#default"]
        ),
        [some("right"), some("left")]
    );
    assert_eq!(
        anchors(
            "@mesh/paper-desktop",
            "right",
            &["@mesh/paper-margin#default", "@mesh/glass-notifications#default"]
        ),
        [some("right"), some("left")]
    );
    assert_eq!(
        anchors(
            "@mesh/zenith-desktop",
            "right",
            &["@mesh/zenith-bar#default", "@mesh/zenith-osd#default"]
        ),
        [some("right"), some("left")]
    );

    // A top bar is a dock too, and no preference moves it or its neighbours.
    assert_eq!(
        anchors(
            "@mesh/liquid-glass-desktop",
            "left",
            &["@mesh/glass-bar#default", "@mesh/glass-notifications#default"]
        ),
        [None, some("right")]
    );
}

#[test]
fn shipped_sound_themes_are_complete_and_every_composition_can_play_them() {
    let modules = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../modules");
    let manifests = |group: &str| {
        fs::read_dir(modules.join(group))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.join("module.json").is_file())
            .map(|path| {
                let text = fs::read_to_string(path.join("module.json")).unwrap();
                (path, serde_json::from_str::<serde_json::Value>(&text).unwrap())
            })
            .collect::<Vec<_>>()
    };
    let mut packs = Vec::new();
    let mut total = 0;
    for (root, manifest) in manifests("sound-packs") {
        let section: crate::manifest::SoundPackSection =
            serde_json::from_value(manifest["mesh"]["sound_pack"].clone()).unwrap();
        section.validate().unwrap();
        for cue in ["notification", "notification-critical", "dialog-error", "desktop-login"] {
            assert!(section.cues.contains_key(cue), "{} lacks {cue}", section.id);
        }
        for cue in section.cues.values() {
            if let crate::manifest::SoundCue::File(file) = cue {
                total += fs::metadata(root.join(file)).unwrap().len();
            }
        }
        packs.push(manifest["name"].clone());
    }
    // A read capability exists only while its interface module is active, and
    // an unknown one keeps the whole provider from starting.
    let provider = fs::read_to_string(modules.join("backend/pipewire-sounds/module.json")).unwrap();
    let uses = serde_json::from_str::<serde_json::Value>(&provider).unwrap()["mesh"]["uses"].take();
    for interface in uses["optionalInterfaces"].as_object().unwrap().keys() {
        let name = interface.trim_start_matches("mesh.");
        assert!(
            interface == "mesh.session-lock"
                || uses["modules"].get(format!("@mesh/{name}-interface")).is_some(),
            "{interface}"
        );
    }
    assert!(packs.len() >= 6 && total < 3 * 1024 * 1024, "{total} bytes");

    let compositions = manifests("compositions");
    let host = RootModuleGraphManifest::from_path(shipped_graph_path()).unwrap().host.unwrap();
    let preset = compositions.iter().find(|(_, manifest)| manifest["name"] == host).unwrap();
    assert_eq!(preset.1["mesh"]["compose"]["providers"]["mesh.sounds"], "@mesh/pipewire-sounds");
    for (root, manifest) in compositions {
        if manifest["name"] == host {
            continue;
        }
        let mesh = &manifest["mesh"];
        let sounds = mesh["compose"]["resources"]["sounds"].as_array().unwrap();
        assert!(sounds.iter().all(|pack| packs.contains(pack)), "{root:?}");
        assert!(
            mesh["extends"].is_string()
                || mesh["compose"]["defaultHost"] == host,
            "{root:?}"
        );
    }
}

/// An unmet optional service silently leaves a feature empty, so a shipped
/// desktop selects a provider for every one its modules use.
#[test]
fn shipped_compositions_load_without_module_health_findings() {
    let installed = load_installed_module_graph(shipped_graph_path()).unwrap();
    let mut findings = Vec::new();
    for composition in installed.modules_by_kind(ModuleKind::Composition) {
        if installed.machine_host() == Some(composition.id.as_str()) {
            continue;
        }
        let id = &composition.id;
        let profile = ShellProfile::from_json_str(&format!(
            r#"{{"schemaVersion":3,"from":{{"module":"{id}"}}}}"#
        ))
        .unwrap();
        let graph =
            load_installed_module_graph_for_profile(shipped_graph_path(), &profile).unwrap();
        findings.extend(
            graph
                .diagnostics()
                .iter()
                .map(|finding| (&finding.status, &finding.message))
                .chain(
                    graph
                        .health()
                        .iter()
                        .map(|finding| (&finding.status, &finding.message)),
                )
                .filter(|(status, message)| {
                    // The lock screen reads market and activity data only
                    // where a desktop already collects it.
                    let chosen_absence = message.contains("mesh.insights");
                    // Depends on the machine the test runs on.
                    let host_binary = matches!(
                        status.as_str(),
                        "missing_required_binary" | "provider_unavailable"
                    );
                    !chosen_absence
                        && !host_binary
                        && (status.contains("missing")
                            || status.contains("unavailable")
                            || status.contains("invalid"))
                })
                .map(|(status, message)| format!("{id}: {status}: {message}")),
        );
    }
    assert!(findings.is_empty(), "{findings:#?}");
}

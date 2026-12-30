use super::common::*;
use super::*;
use std::fs;

#[test]
fn installed_module_graph_exposes_shell_package_choices() {
    let graph = mesh_core_module::package::load_installed_module_graph(
        crate::shell::discovery::test_module_graph_path(),
    )
    .unwrap();

    let invalid_permissions = graph
        .diagnostics()
        .iter()
        .filter(|issue| issue.status == "invalid_service_permission")
        .collect::<Vec<_>>();
    assert!(invalid_permissions.is_empty(), "{invalid_permissions:#?}");
    let catalog = graph.capability_catalog();
    assert_eq!(
        catalog.validate("service.device.read"),
        Ok(mesh_core_capability::PrivilegeLevel::Standard)
    );
    assert_eq!(
        catalog.validate("service.device.rename"),
        Ok(mesh_core_capability::PrivilegeLevel::High)
    );

    assert_eq!(
        graph.declared_interface("mesh.audio").unwrap().module_id,
        "@mesh/audio-interface"
    );
    assert_eq!(
        graph.active_provider("mesh.audio").unwrap().module_id,
        "@mesh/pipewire-audio"
    );
    assert_eq!(graph.backend_providers_for_interface("mesh.audio").len(), 2);
    assert!(
        graph
            .backend_providers_for_interface("mesh.audio")
            .iter()
            .any(|provider| provider.module_id == "@mesh/pulseaudio-audio")
    );
    assert!(
        graph
            .icon_pack_contributions()
            .iter()
            .any(|icon_pack| icon_pack.module_id == "@mesh/icons-default")
    );
    assert_eq!(
        graph.active_provider("mesh.network").unwrap().module_id,
        "@mesh/networkmanager-network"
    );
    assert_eq!(
        graph.active_provider("mesh.power").unwrap().module_id,
        "@mesh/upower-power"
    );
    assert_eq!(
        graph.active_provider("mesh.brightness").unwrap().module_id,
        "@mesh/backlight-brightness"
    );
    assert_eq!(
        graph.backend_providers_for_interface("mesh.network").len(),
        1
    );
    assert_eq!(graph.backend_providers_for_interface("mesh.power").len(), 1);
    assert_eq!(
        graph
            .backend_providers_for_interface("mesh.brightness")
            .len(),
        1
    );
    assert_eq!(
        graph.declared_interface("mesh.device").unwrap().module_id,
        "@mesh/device-interface"
    );
    assert_eq!(
        graph.active_provider("mesh.device").unwrap().module_id,
        "@mesh/device-info"
    );
    assert_eq!(
        graph.backend_providers_for_interface("mesh.device").len(),
        1
    );
    assert!(
        graph
            .frontend_modules()
            .iter()
            .any(|module| module.id == "@mesh/navigation-bar")
    );
    assert!(
        graph
            .frontend_modules()
            .iter()
            .all(|module| module.id != "@mesh/text-selection-proof")
    );
    assert_eq!(
        graph.module("@mesh/text-selection-proof").unwrap().enabled,
        false
    );

    let layout = graph.layout_entrypoint().unwrap();
    assert_eq!(layout.module_id, "@mesh/navigation-bar");
    assert_eq!(layout.entrypoint_id, "main");

    let mut shell = Shell::new();
    shell.register_interfaces_from_graph(&graph);
    let contracts = shell.interfaces.contracts_for("mesh.audio");
    assert!(contracts.iter().any(|contract| {
        contract.interface == "mesh.audio"
            && contract
                .state_fields
                .iter()
                .any(|field| field.name == "available")
    }));
    let providers = shell.interfaces.providers_for("mesh.audio");
    assert_eq!(providers.len(), 2);
    assert!(providers.iter().any(|provider| {
        provider.provider_module == "@mesh/pipewire-audio"
            && provider.backend_name == "pipewire"
            && provider.base_module.as_deref() == Some("@mesh/audio-interface")
    }));
    assert!(providers.iter().any(|provider| {
        provider.provider_module == "@mesh/pulseaudio-audio"
            && provider.backend_name == "pulseaudio"
            && provider.base_module.as_deref() == Some("@mesh/audio-interface")
    }));
    assert_eq!(
        shell
            .interfaces
            .resolve("mesh.audio", None)
            .provider
            .as_ref()
            .map(|provider| provider.provider_module.as_str()),
        Some("@mesh/pipewire-audio"),
        "resolution must use the graph-selected provider rather than registry priority"
    );
}

#[test]
fn graph_settings_reject_the_same_surface_enum_values_as_surface_config() {
    let graph = graph_from_json(
        r#"{
            "modulesDir": "modules",
            "modules": {
                "@test/frontend": {
                    "kind": "ui",
                    "path": "frontend",
                    "enabled": true
                }
            }
        }"#,
        vec![
            r#"{
                "name": "@test/frontend",
                "version": "0.1.0",
                "mesh": {
                    "apiVersion": "0.1",
                    "kind": "ui",
                    "entry": "src/main.mesh"
                }
            }"#,
        ],
    );
    let mut store = mesh_core_config::SettingsStore::from_value(
        "/tmp/mesh-graph-surface-schema-parity.json",
        serde_json::json!({
            "@test/frontend": {
                "surface": {
                    "role": "popup",
                    "anchor": "botom",
                    "layer": "overly",
                    "keyboard_mode": "exclusive-ish"
                }
            }
        }),
    )
    .unwrap();

    crate::shell::discovery::register_graph_settings_schemas(&mut store, &graph).unwrap();

    assert_eq!(
        store.namespace("@test/frontend")["surface"],
        serde_json::json!({})
    );
    for key in ["role", "anchor", "layer", "keyboard_mode"] {
        assert!(
            store
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.key_path == format!("surface.{key}")),
            "graph schema should diagnose invalid surface.{key}"
        );
    }
}

#[test]
fn graph_interface_catalog_replaces_stale_providers_and_excludes_disabled_candidates() {
    let first = graph_from_json(
        r#"{
            "modulesDir": "modules",
            "modules": {
                "@test/example-interface": {
                    "kind": "interface",
                    "path": "example-interface",
                    "enabled": true
                },
                "@test/old-backend": {
                    "kind": "backend",
                    "path": "old-backend",
                    "enabled": true
                }
            },
            "providers": { "test.example": "@test/old-backend" }
        }"#,
        vec![
            r#"{
                "name": "@test/example-interface",
                "version": "1.0.0",
                "mesh": {
                    "apiVersion": "0.1",
                    "kind": "interface",
                    "interface": {
                        "name": "test.example",
                        "version": "1.0",
                        "domain": "example",
                        "contract": { "methods": { "read": "() -> boolean" } }
                    }
                }
            }"#,
            r#"{
                "name": "@test/old-backend",
                "version": "1.0.0",
                "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "implements": [{
                        "interface": "test.example",
                        "version": "1.0",
                        "provider": "old",
                        "priority": 10
                    }]
                }
            }"#,
        ],
    );
    let second = graph_from_json(
        r#"{
            "modulesDir": "modules",
            "modules": {
                "@test/example-interface": {
                    "kind": "interface",
                    "path": "example-interface",
                    "enabled": true
                },
                "@test/old-backend": {
                    "kind": "backend",
                    "path": "old-backend",
                    "enabled": false
                }
            },
            "providers": { "test.example": "@test/old-backend" }
        }"#,
        vec![
            r#"{
                "name": "@test/example-interface",
                "version": "1.0.0",
                "mesh": {
                    "apiVersion": "0.1",
                    "kind": "interface",
                    "interface": {
                        "name": "test.example",
                        "version": "1.0",
                        "domain": "example",
                        "contract": { "methods": { "read": "() -> boolean" } }
                    }
                }
            }"#,
            r#"{
                "name": "@test/old-backend",
                "version": "1.0.0",
                "mesh": {
                    "apiVersion": "0.1",
                    "kind": "backend",
                    "entrypoints": { "main": "src/main.luau" },
                    "implements": [{
                        "interface": "test.example",
                        "version": "1.0",
                        "provider": "old",
                        "priority": 10
                    }]
                }
            }"#,
        ],
    );

    let mut shell = Shell::new();
    shell.commit_installed_module_graph(first).unwrap();
    assert_eq!(
        shell
            .interfaces
            .providers_for("test.example")
            .iter()
            .map(|provider| provider.provider_module.as_str())
            .collect::<Vec<_>>(),
        vec!["@test/old-backend"]
    );

    shell.commit_installed_module_graph(second).unwrap();
    assert!(
        shell.interfaces.providers_for("test.example").is_empty(),
        "a disabled provider from the replacement graph must not inherit the previous registry entry"
    );
    assert!(
        shell
            .interfaces
            .providers_for("mesh.theme")
            .iter()
            .any(|provider| { provider.provider_module == "@mesh/shell" }),
        "core-owned providers must survive graph catalog replacement"
    );
}

#[test]
fn load_frontend_components_respects_disabled_debug_inspector() {
    let _lock = settings_env_lock();
    let root = tempfile::tempdir().unwrap();
    let mut graph: serde_json::Value = serde_json::from_slice(
        &fs::read(crate::shell::discovery::test_module_graph_path()).unwrap(),
    )
    .unwrap();
    graph["mesh"]["disabled"] = serde_json::json!(["@mesh/debug-inspector"]);
    let graph_path = root.path().join("module.json");
    fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();

    unsafe { std::env::set_var("MESH_MODULE_GRAPH_PATH", &graph_path) };
    let mut shell = Shell::new();
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let result = shell.load_frontend_components();
    unsafe { std::env::remove_var("MESH_MODULE_GRAPH_PATH") };
    result.unwrap();

    assert!(
        !shell
            .installed_module_graph
            .as_ref()
            .unwrap()
            .module("@mesh/debug-inspector")
            .unwrap()
            .enabled
    );
    assert!(
        !shell
            .effective_capabilities
            .contains_key("@mesh/debug-inspector")
    );
    assert!(
        shell
            .frontend_catalog
            .snapshot()
            .catalog
            .module("@mesh/debug-inspector")
            .is_none()
    );
    assert!(
        shell
            .components
            .iter()
            .all(|runtime| runtime.surface_id != "@mesh/debug-inspector"),
        "a disabled inspector must remain an ordinary module"
    );
}

#[test]
fn load_frontend_components_loads_enabled_debug_inspector() {
    let _lock = settings_env_lock();
    let root = tempfile::tempdir().unwrap();
    let mut graph: serde_json::Value = serde_json::from_slice(
        &fs::read(crate::shell::discovery::test_module_graph_path()).unwrap(),
    )
    .unwrap();
    graph["mesh"]["disabled"]
        .as_array_mut()
        .unwrap()
        .retain(|id| id != "@mesh/debug-inspector");
    let graph_path = root.path().join("module.json");
    fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();

    unsafe { std::env::set_var("MESH_MODULE_GRAPH_PATH", &graph_path) };
    let mut shell = Shell::new();
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let result = shell.load_frontend_components();
    unsafe { std::env::remove_var("MESH_MODULE_GRAPH_PATH") };
    result.unwrap();

    assert!(
        shell
            .effective_capabilities
            .contains_key("@mesh/debug-inspector")
    );
    assert!(
        shell
            .frontend_catalog
            .snapshot()
            .catalog
            .module("@mesh/debug-inspector")
            .is_some()
    );
    assert!(
        shell
            .components
            .iter()
            .any(|runtime| runtime.surface_id == "@mesh/debug-inspector")
    );
}

#[test]
fn showing_a_surface_hides_the_visible_members_of_its_exclusive_group() {
    use mesh_core_frontend_runtime::catalog::{FrontendCatalog, FrontendCatalogEntry};
    use mesh_core_frontend_runtime::component::testing::minimal_test_manifest;

    let mut shell = Shell::new();
    let mut modules = HashMap::new();
    for (id, group) in [
        ("@test/settings", Some("overlay")),
        ("@test/dashboard", Some("overlay")),
        ("@test/notes", Some("notes")),
        ("@test/bar", None),
    ] {
        let mut manifest = minimal_test_manifest(id);
        manifest.surface_layout = Some(mesh_core_module::manifest::SurfaceLayoutSection {
            exclusive_group: group.map(str::to_string),
            ..Default::default()
        });
        let compiled = mesh_core_frontend::CompiledFrontendModule {
            manifest,
            source_path: "src/main.mesh".into(),
            component: mesh_core_component::parse_component("<template><box /></template>")
                .unwrap()
                .into(),
            public_props: Default::default(),
            local_components: HashMap::new(),
            module_component_imports: HashMap::new(),
            watched_paths: Vec::new(),
            source_bytes: Default::default(),
        };
        modules.insert(
            id.to_string(),
            FrontendCatalogEntry {
                module_dir: ".".into(),
                compiled: compiled.into(),
            },
        );
        shell.register_component(Box::new(NamedComponent::new(id)));
    }
    shell.frontend_catalog.replace(
        FrontendCatalog {
            modules,
            ..Default::default()
        },
        None,
    );
    let visible = |shell: &Shell, id: &str| {
        shell
            .core
            .surfaces
            .get(id)
            .is_some_and(|state| state.visible)
    };
    let show = |shell: &mut Shell, id: &str| {
        shell
            .apply_request(CoreRequest::ShowSurface {
                surface_id: id.into(),
            })
            .unwrap();
    };

    show(&mut shell, "@test/bar");
    show(&mut shell, "@test/settings");
    show(&mut shell, "@test/notes");
    assert!(visible(&shell, "@test/settings") && visible(&shell, "@test/bar"));
    show(&mut shell, "@test/dashboard");
    assert!(visible(&shell, "@test/dashboard"));
    assert!(!visible(&shell, "@test/settings"), "a group peer hides");
    assert!(visible(&shell, "@test/notes"), "another group is untouched");
    assert!(visible(&shell, "@test/bar"), "an ungrouped surface is untouched");

    shell
        .apply_request(CoreRequest::ToggleSurface {
            surface_id: "@test/settings".into(),
        })
        .unwrap();
    assert!(visible(&shell, "@test/settings"));
    assert!(!visible(&shell, "@test/dashboard"), "toggling a member on hides its peers");
}

#[test]
fn surface_requests_reach_roots_through_their_manifest_alias() {
    let _lock = settings_env_lock();
    let root = tempfile::tempdir().unwrap();
    let mut graph: serde_json::Value = serde_json::from_slice(
        &fs::read(crate::shell::discovery::test_module_graph_path()).unwrap(),
    )
    .unwrap();
    graph["mesh"]["disabled"]
        .as_array_mut()
        .unwrap()
        .retain(|id| id != "@mesh/debug-inspector");
    let graph_path = root.path().join("module.json");
    fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();

    unsafe { std::env::set_var("MESH_MODULE_GRAPH_PATH", &graph_path) };
    let mut shell = Shell::new();
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    let result = shell.load_frontend_components();
    unsafe { std::env::remove_var("MESH_MODULE_GRAPH_PATH") };
    result.unwrap();

    let inspector = shell
        .components
        .iter()
        .find(|runtime| runtime.component.id() == "@mesh/debug-inspector")
        .map(|runtime| runtime.surface_id.to_string())
        .expect("the inspector root is loaded");
    assert_eq!(
        shell.resolve_surface_targets("inspector".into()),
        vec![inspector.clone()]
    );
    use crate::shell::types::{IpcFocusResponse, ShellMessage};
    for (name, known) in [
        ("inspector", true),
        ("@mesh/debug-inspector", true),
        (inspector.as_str(), true),
        ("no-such-alias", false),
    ] {
        let (response, mut received) = tokio::sync::oneshot::channel();
        let mut pending = std::collections::VecDeque::new();
        shell
            .handle_shell_message(
                &mut pending,
                ShellMessage::IpcFocus {
                    surface_id: name.into(),
                    response,
                },
            )
            .unwrap();
        let result = received.try_recv().unwrap();
        if known {
            assert_eq!(result, IpcFocusResponse::Queued);
            assert!(matches!(
                &pending.pop_front().unwrap().request,
                CoreRequest::FocusSurface { surface_id } if surface_id == &inspector
            ));
        } else {
            assert_eq!(result, IpcFocusResponse::UnknownSurface(name.into()));
        }
        assert!(pending.is_empty());
    }
    let visible = |shell: &Shell| {
        shell
            .core
            .surfaces
            .get(&inspector)
            .is_some_and(|state| state.visible)
    };
    let before = visible(&shell);
    shell
        .apply_request(CoreRequest::ToggleSurface {
            surface_id: "inspector".into(),
        })
        .unwrap();
    assert_eq!(visible(&shell), !before);
    assert!(
        !shell.core.surfaces.contains_key("inspector"),
        "an alias must not create a phantom surface state"
    );
    assert_eq!(
        shell.resolve_surface_targets("no-such-alias".into()),
        vec!["no-such-alias".to_string()]
    );
}

#[test]
fn missing_active_profile_is_explicit_legacy_composition() {
    let root = tempfile::tempdir().unwrap();
    let graph_path = root.path().join("module.json");
    let (mode, profile) = startup_composition(&graph_path);
    assert_eq!(mode, ShellCompositionMode::LegacyNoProfile);
    assert_eq!(mode.service_name(), "legacy_no_profile");
    assert!(profile.is_none());
}

#[test]
fn valid_active_profile_is_explicit_configured_composition() {
    let root = tempfile::tempdir().unwrap();
    let graph_path = root.path().join("module.json");
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path).unwrap();
    fs::create_dir_all(paths.profiles_dir()).unwrap();
    fs::write(
        paths.profile_path("default").unwrap(),
        serde_json::to_vec(&mesh_core_module::package::ShellProfile::new()).unwrap(),
    )
    .unwrap();
    fs::write(root.path().join("active-profile"), "default\n").unwrap();

    let (mode, profile) = startup_composition(&graph_path);
    assert_eq!(
        mode,
        ShellCompositionMode::ConfiguredProfile {
            id: "default".into()
        }
    );
    assert_eq!(profile.map(|(id, _)| id).as_deref(), Some("default"));
}

#[test]
fn invalid_configured_profile_enters_recovery_instead_of_legacy_mode() {
    let root = tempfile::tempdir().unwrap();
    let graph_path = root.path().join("module.json");
    fs::write(root.path().join("active-profile"), "missing\n").unwrap();
    let (mode, profile) = startup_composition(&graph_path);
    assert!(matches!(&mode, ShellCompositionMode::Recovery { .. }));
    assert!(profile.is_none());
    assert!(
        mode.recovery_reason()
            .is_some_and(|reason| reason.contains("configured shell profile"))
    );
}

#[test]
fn invalid_initial_graph_enters_explicit_recovery_without_discovering_modules() {
    let root = tempfile::tempdir().unwrap();
    let graph_path = root.path().join("module.json");
    fs::write(&graph_path, "{\"mesh\":").unwrap();

    let mut shell = Shell::new();
    shell.discover_modules_at(&graph_path);

    assert!(matches!(
        shell.composition_mode,
        ShellCompositionMode::Recovery { .. }
    ));
    assert!(shell.installed_module_graph.is_none());
    assert_eq!(shell.modules.len(), 0);
    assert!(
        shell
            .diagnostics
            .snapshot()
            .into_iter()
            .flat_map(|module| module.instances)
            .flat_map(|instance| instance.active_issues)
            .any(|issue| {
                issue.issue_code.contains("configured_composition_recovery")
                    && issue.message.contains("configured shell graph/profile")
            })
    );
}

#[test]
fn invalid_live_graph_keeps_last_known_good_composition_active() {
    let mut shell = Shell::new();
    let last_known_good = graph_from_json(
        r#"{
            "modulesDir": "modules",
            "modules": {
                "@test/old": {
                    "kind": "ui",
                    "path": "old",
                    "enabled": true
                }
            }
        }"#,
        vec![
            r#"{
                "name": "@test/old",
                "version": "0.1.0",
                "mesh": { "apiVersion": "0.1", "kind": "ui" }
            }"#,
        ],
    );
    shell.installed_module_graph = Some(last_known_good);

    let root = tempfile::tempdir().unwrap();
    let invalid_graph = root.path().join("module.json");
    fs::write(&invalid_graph, "{\"mesh\":").unwrap();
    shell.discover_modules_at(&invalid_graph);
    assert!(
        shell
            .installed_module_graph
            .as_ref()
            .is_some_and(|graph| graph.module("@test/old").is_some())
    );
}

#[test]
fn invalid_graph_reload_keeps_the_last_known_good_graph() {
    let mut shell = Shell::new();
    let last_known_good = graph_from_json(
        r#"{
            "modulesDir": "modules",
            "modules": {
                "@test/old": {
                    "kind": "ui",
                    "path": "old",
                    "enabled": true
                }
            }
        }"#,
        vec![
            r#"{
                "name": "@test/old",
                "version": "0.1.0",
                "mesh": { "apiVersion": "0.1", "kind": "ui" }
            }"#,
        ],
    );
    shell.installed_module_graph = Some(last_known_good);

    let root = tempfile::tempdir().unwrap();
    let invalid_graph = root.path().join("module.json");
    fs::write(&invalid_graph, "{\"mesh\":").unwrap();

    assert!(
        shell
            .reload_installed_module_graph_at(&invalid_graph)
            .is_err()
    );
    assert!(
        shell
            .installed_module_graph
            .as_ref()
            .is_some_and(|graph| graph.module("@test/old").is_some()),
        "a rejected graph candidate must not replace the active graph"
    );
}

fn locale_graph_fixture(root: &std::path::Path) -> InstalledModuleGraph {
    let module_root = root.join("locale-module");
    fs::create_dir_all(module_root.join("config/i18n")).unwrap();
    let manifest = ModuleManifest::from_json_str(
        r#"{
            "name": "@test/locale",
            "version": "0.1.0",
            "mesh": {
                "apiVersion": "0.1",
                "kind": "library",
                "provides": {
                    "i18n": [
                        { "id": "en", "locale": "en", "path": "config/i18n/en.json" }
                    ]
                }
            }
        }"#,
    )
    .unwrap();
    let loaded = LoadedModuleManifest {
        manifest: manifest.into(),
        path: module_root.join("module.json"),
        source: ModuleManifestSource::CanonicalModuleJson,
        diagnostics: Vec::new(),
        source_digest: None,
    };
    let root_manifest = RootModuleGraphManifest::from_json_str(
        r#"{
            "name": "@mesh/test-config",
            "version": "0.1.0",
            "mesh": {
                "schemaVersion": 1,
                "modulesDir": "modules",
                "modules": {
                    "@test/locale": {
                        "kind": "library",
                        "path": "locale-module",
                        "enabled": true
                    }
                }
            }
        }"#,
    )
    .unwrap();
    InstalledModuleGraph::from_parts(root_manifest, vec![loaded]).unwrap()
}

#[test]
fn graph_locale_commit_replaces_catalog_and_retains_last_known_good_on_failure() {
    let root = tempfile::tempdir().unwrap();
    let catalog_path = root.path().join("locale-module/config/i18n/en.json");
    fs::create_dir_all(catalog_path.parent().unwrap()).unwrap();
    fs::write(&catalog_path, r#"{ "hello": "Hello" }"#).unwrap();
    let graph = locale_graph_fixture(root.path());

    let mut shell = Shell::new();
    shell.commit_installed_module_graph(graph.clone()).unwrap();
    let revision = shell.locale.catalog_snapshot().revision();
    assert_eq!(
        shell
            .locale
            .module_translator("@test/locale")
            .translate("hello"),
        Some("Hello")
    );

    fs::write(&catalog_path, "{ malformed").unwrap();
    let replacement = locale_graph_fixture(root.path());
    assert!(shell.commit_installed_module_graph(replacement).is_err());
    assert_eq!(shell.locale.catalog_snapshot().revision(), revision);
    assert_eq!(
        shell
            .locale
            .module_translator("@test/locale")
            .translate("hello"),
        Some("Hello")
    );
    assert!(
        shell
            .installed_module_graph
            .as_ref()
            .is_some_and(|active| active.module("@test/locale").is_some())
    );
}

#[test]
fn graph_theme_commit_rejects_bad_css_before_swapping_graph_or_watch() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("theme.css"),
        ":root { --color-surface: #123456; }",
    )
    .unwrap();
    let graph = graph_with_theme_source(dir.path(), "graph-theme", "theme.css");
    let theme_id = "@mesh/test-theme:graph-theme";

    let mut shell = Shell::new();
    shell.settings.theme.active = theme_id.to_string();
    shell.commit_installed_module_graph(graph.clone()).unwrap();
    let previous_watch = shell.theme_watch.clone();
    let previous_watch_set = shell.file_watch_set.clone();
    assert!(
        shell
            .file_watch_set
            .paths
            .iter()
            .any(|path| path.ends_with("theme.css"))
    );

    fs::write(dir.path().join("theme.css"), "{ malformed").unwrap();
    let replacement = graph_with_theme_source(dir.path(), "graph-theme", "theme.css");

    assert!(shell.commit_installed_module_graph(replacement).is_err());
    assert_eq!(shell.theme.active().id, theme_id);
    assert_eq!(
        shell
            .theme
            .active()
            .token("color.surface")
            .map(ToString::to_string),
        Some("#123456".into())
    );
    assert_eq!(shell.theme_watch.path, previous_watch.path);
    assert_eq!(shell.theme_watch.fingerprint, previous_watch.fingerprint);
    assert_eq!(shell.file_watch_set, previous_watch_set);
    assert!(
        shell
            .installed_module_graph
            .as_ref()
            .is_some_and(|active| active.theme_catalog().get(theme_id).is_some())
    );
}

#[test]
fn graph_theme_descriptor_changes_enter_the_activation_diff() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("theme.css"), ":root {} ").unwrap();
    let before = graph_with_theme_source(dir.path(), "before", "theme.css");
    let after = graph_with_theme_source(dir.path(), "after", "theme.css");

    let diff = before.diff(&after);

    assert!(
        diff.profile_effects
            .iter()
            .any(|effect| effect == "themes changed"),
        "theme descriptor changes must not be treated as an empty graph diff: {diff:?}"
    );
}

#[test]
fn core_crate_boundaries_do_not_regress() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");

    let frontend = manifest_dependencies(&root.join("crates/core/frontend/compiler/Cargo.toml"));
    assert!(!frontend.contains("mesh-core-shell"));
    assert!(!frontend.contains("mesh-core-render"));
    assert!(!frontend.contains("mesh-core-presentation"));

    let frontend_abi = manifest_dependencies(&root.join("crates/core/frontend/abi/Cargo.toml"));
    assert!(frontend_abi.contains("mesh-core-capability"));
    assert!(!frontend_abi.contains("mesh-core-render"));
    assert!(!frontend_abi.contains("mesh-core-wayland"));
    assert!(!frontend_abi.contains("mesh-core-debug"));
    assert!(!frontend_abi.contains("mesh-core-config"));
    assert!(!frontend_abi.contains("mesh-core-shell"));
    assert!(!frontend_abi.contains("mesh-core-presentation"));

    let frontend_adapter =
        manifest_dependencies(&root.join("crates/core/frontend/shell-adapter/Cargo.toml"));
    assert!(frontend_adapter.contains("mesh-core-frontend-abi"));
    assert!(frontend_adapter.contains("mesh-core-render"));
    assert!(frontend_adapter.contains("mesh-core-wayland"));
    assert!(frontend_adapter.contains("mesh-core-debug"));
    assert!(frontend_adapter.contains("mesh-core-config"));
    assert!(!frontend_adapter.contains("mesh-core-presentation"));

    let animation = manifest_dependencies(&root.join("crates/core/ui/animation/Cargo.toml"));
    assert!(animation.contains("mesh-core-elements"));
    assert!(!animation.contains("mesh-core-shell"));
    assert!(!animation.contains("mesh-core-frontend"));
    assert!(!animation.contains("mesh-core-render"));

    let interaction = manifest_dependencies(&root.join("crates/core/ui/interaction/Cargo.toml"));
    assert!(interaction.contains("mesh-core-elements"));
    assert!(!interaction.contains("mesh-core-shell"));
    assert!(!interaction.contains("mesh-core-render"));
    assert!(!interaction.contains("mesh-core-presentation"));

    let render = manifest_dependencies(&root.join("crates/core/frontend/render/Cargo.toml"));
    assert!(render.contains("mesh-core-elements"));
    assert!(render.contains("mesh-core-icon"));
    assert!(!render.contains("mesh-core-shell"));
    assert!(!render.contains("mesh-core-frontend"));
    assert!(!render.contains("mesh-core-presentation"));

    let presentation = manifest_dependencies(&root.join("crates/core/presentation/Cargo.toml"));
    assert!(presentation.contains("mesh-core-render"));
    assert!(presentation.contains("mesh-core-wayland"));
    assert!(!presentation.contains("mesh-core-shell"));
    assert!(!presentation.contains("mesh-core-frontend"));

    let surface_config = manifest_dependencies(&root.join("crates/core/surface-config/Cargo.toml"));
    assert!(surface_config.contains("mesh-core-module"));
    assert!(surface_config.contains("mesh-core-wayland"));
    assert!(!surface_config.contains("mesh-core-shell"));
    assert!(!surface_config.contains("mesh-core-render"));
}

#[test]
fn one_module_with_unresolvable_capabilities_does_not_withhold_grants_from_the_rest() {
    let graph = graph_from_json(
        r#"{
            "modulesDir": "modules",
            "modules": {
                "@test/good": { "kind": "backend", "path": "@test/good", "enabled": true },
                "@test/bad": { "kind": "backend", "path": "@test/bad", "enabled": true }
            }
        }"#,
        vec![
            r#"{ "name": "@test/good", "version": "0.1.0",
                 "mesh": { "apiVersion": "0.1", "kind": "backend", "entry": "main.luau" } }"#,
            r#"{ "name": "@test/bad", "version": "0.1.0",
                 "mesh": { "apiVersion": "0.1", "kind": "backend", "entry": "main.luau" } }"#,
        ],
    );
    let (_good_dir, mut good) = module_instance("@test/good", None);
    let good_manifest = std::sync::Arc::make_mut(&mut good.manifest);
    good_manifest.capabilities.optional = vec!["net.http".into()];
    let (_bad_dir, mut bad) = module_instance("@test/bad", None);
    let bad_manifest = std::sync::Arc::make_mut(&mut bad.manifest);
    bad_manifest.capabilities.required = vec!["service.nonexistent.read".into()];
    let modules = HashMap::from([
        ("@test/good".to_string(), good),
        ("@test/bad".to_string(), bad),
    ]);

    let (granted, failures) = super::super::profile::candidate_capabilities(&graph, &modules);

    assert!(granted.contains_key("@test/good"));
    assert!(!granted.contains_key("@test/bad"));
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0, "@test/bad");
    assert!(
        failures[0]
            .1
            .to_string()
            .contains("service.nonexistent.read")
    );
}

#[test]
fn live_reload_keeps_a_module_whose_manifest_is_mid_edit() {
    let root = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(root.path());
    let module_dir = root.path().join("modules/widget");
    fs::create_dir_all(module_dir.join("src")).unwrap();
    fs::write(
        module_dir.join("src/main.mesh"),
        "<template><box /></template>",
    )
    .unwrap();
    let manifest = module_dir.join("module.json");
    fs::write(
        &manifest,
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
    assert!(shell.modules.contains_key("@test/widget"));

    // Saving a half-typed manifest must not deactivate the module.
    fs::write(&manifest, r#"{"name":"@test/widget","version":"#).unwrap();
    let reloaded = shell
        .reload_installed_module_graph_at(&graph_path)
        .expect("a module mid-edit must not reject the whole graph");
    assert!(reloaded.module("@test/widget").is_some());
    assert!(reloaded.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@test/widget" && diagnostic.status == "module_manifest_retained"
    }));
}

#[test]
fn a_module_update_for_a_newer_runtime_is_held_and_reported() {
    use mesh_core_frontend_runtime::catalog::FrontendCatalog;
    use mesh_core_module::package::{RUNTIME_REVISION, RuntimeHold};

    let root = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(root.path());
    let module_dir = root.path().join("modules/widget");
    fs::create_dir_all(module_dir.join("src")).unwrap();
    let source = module_dir.join("src/main.mesh");
    fs::write(&source, "<template><box /></template>").unwrap();
    let manifest = module_dir.join("module.json");
    fs::write(
        &manifest,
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
    let loaded = shell.installed_module_graph.clone().unwrap();
    let running = FrontendCatalog::from_modules_reusing(&shell.modules, Some(&loaded), None)
        .unwrap();
    let running_source = running
        .module("@test/widget")
        .expect("the widget compiles")
        .compiled
        .source_bytes
        .clone();

    // The update ships a manifest this binary cannot even parse, and new source.
    let required = RUNTIME_REVISION + 1;
    fs::write(
        &manifest,
        format!(
            r#"{{"name":"@test/widget","version":"0.2.0",
                "mesh":{{"apiVersion":"0.1","minRuntime":{required},"kind":"hologram"}}}}"#
        ),
    )
    .unwrap();
    fs::write(&source, "<template><column><box /></column></template>").unwrap();

    // The reconcile a file watcher triggers: nothing to activate, but the
    // graph that records the hold becomes the committed one.
    let epoch = shell.graph_epoch;
    assert!(shell.reconcile_installed_graph().is_empty());
    assert!(!shell.profile_transition_pending());
    assert_eq!(shell.graph_epoch, epoch + 1);
    let held = shell.installed_module_graph.clone().unwrap();
    assert_eq!(held.runtime_incompatibilities().len(), 1);
    assert_eq!(held.runtime_incompatibilities()[0].hold, RuntimeHold::Held);
    assert!(
        shell
            .frontend_catalog
            .snapshot()
            .validation_graph
            .is_some_and(|graph| graph.runtime_hold("@test/widget").is_some()),
        "source reloads validate against the graph that holds the module"
    );
    // Reconciling again changes nothing.
    assert!(shell.reconcile_installed_graph().is_empty());
    assert_eq!(shell.graph_epoch, epoch + 1);
    assert_eq!(
        held.module("@test/widget")
            .map(|module| module.manifest.version.as_str()),
        Some("0.1.0")
    );

    // Nothing compiles the update: the catalog keeps the running compilation
    // and a process without one reports the hold instead of compiling.
    let modules = super::super::discovery::graph_module_instances(&held, &shell.modules);
    let kept =
        FrontendCatalog::from_modules_reusing(&modules, Some(&held), Some(&running)).unwrap();
    assert_eq!(
        kept.module("@test/widget")
            .map(|entry| &entry.compiled.source_bytes),
        Some(&running_source)
    );
    let cold = FrontendCatalog::from_modules_reusing(&modules, Some(&held), None).unwrap();
    assert!(cold.module("@test/widget").is_none());
    assert!(cold.diagnostics.iter().any(|diagnostic| {
        diagnostic.module_id == "@test/widget"
            && diagnostic.category == mesh_core_diagnostics::DiagnosticCategory::Compatibility
    }));

    let state = |shell: &Shell, interface: &str| {
        shell
            .latest_service_state
            .get(interface)
            .map(|latest| (*latest.state).clone())
            .unwrap_or_else(|| panic!("{interface} state was published"))
    };
    // This test binary is the binary on disk, so restarting would not help.
    shell.sync_packages_service_state().unwrap();
    let runtime = state(&shell, "mesh.packages")["runtime"].clone();
    assert_eq!(
        runtime,
        serde_json::json!({
            "revision": RUNTIME_REVISION,
            "installed_revision": RUNTIME_REVISION,
            "remedy": "update",
            "modules": [{
                "module_id": "@test/widget",
                "module_name": "Widget",
                "required_revision": required,
                "hold": "held",
                "remedy": "update",
            }],
        })
    );
    shell.sync_diagnostics_service_state().unwrap();
    let issue = state(&shell, "mesh.diagnostics")["issues"][0].clone();
    assert_eq!(issue["module_id"], "@test/widget");
    assert_eq!(issue["category"], "compatibility");
    assert_eq!(issue["severity"], "warning");
    assert_eq!(issue["remedy"], "update");
    assert_eq!(
        issue["summary"],
        "Update MESH, then restart it. Its earlier version keeps running."
    );

    // A newer binary on disk turns both into a restart prompt.
    shell.installed_runtime =
        super::super::runtime_compat::InstalledRuntime::reporting(Some(required));
    shell.refresh_packages_service_state().unwrap();
    let runtime = state(&shell, "mesh.packages")["runtime"].clone();
    assert_eq!(runtime["installed_revision"], required);
    assert_eq!(runtime["remedy"], "restart");
    assert_eq!(runtime["modules"][0]["remedy"], "restart");
    shell.sync_diagnostics_service_state().unwrap();
    let issue = state(&shell, "mesh.diagnostics")["issues"][0].clone();
    assert_eq!(issue["remedy"], "restart");
    assert_eq!(
        issue["summary"],
        "Restart MESH to load the update. Its earlier version keeps running."
    );

    // An update this binary can run clears the hold and the prompt.
    fs::write(
        &manifest,
        format!(
            r#"{{"name":"@test/widget","version":"0.2.0",
                "mesh":{{"apiVersion":"0.1","minRuntime":{RUNTIME_REVISION},"kind":"ui","entry":"src/main.mesh"}}}}"#
        ),
    )
    .unwrap();
    let updated = shell.reload_installed_module_graph_at(&graph_path).unwrap();
    assert!(updated.runtime_incompatibilities().is_empty());
    shell.refresh_packages_service_state().unwrap();
    assert_eq!(
        state(&shell, "mesh.packages")["runtime"]["remedy"],
        serde_json::Value::Null
    );
    shell.sync_diagnostics_service_state().unwrap();
    assert_eq!(state(&shell, "mesh.diagnostics")["issues"], serde_json::json!([]));
}

#[test]
fn a_held_backend_restarts_from_the_script_it_last_started_with() {
    use mesh_core_module::package::RUNTIME_REVISION;

    let root = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(root.path());
    let module_dir = root.path().join("modules/clock");
    fs::create_dir_all(&module_dir).unwrap();
    let manifest = module_dir.join("module.json");
    fs::write(
        &manifest,
        r#"{"name":"@test/clock","version":"0.1.0",
            "mesh":{"apiVersion":"0.1","kind":"backend","entry":"main.luau"}}"#,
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
    let candidate = |source: &str| BackendLaunchCandidate {
        module_id: "@test/clock".to_string(),
        interface: "test.clock".to_string(),
        service_name: "clock".to_string(),
        entrypoint_path: module_dir.join("main.luau"),
        script_name: "@test/clock/main.luau".to_string(),
        script_source: source.to_string(),
        capabilities: mesh_core_capability::CapabilitySet::from_ids(std::iter::empty::<String>()),
        settings: serde_json::json!({}),
        command_registry: None,
        event_registry: None,
        demand: Default::default(),
        observes: Vec::new(),
    };

    let loaded = shell.installed_module_graph.clone().unwrap();
    let mut unheld = candidate("-- update");
    shell.hold_backend_source(&loaded, &mut unheld).unwrap();
    assert_eq!(unheld.script_source, "-- update");

    fs::write(
        &manifest,
        format!(
            r#"{{"name":"@test/clock","version":"0.2.0",
                "mesh":{{"apiVersion":"0.1","minRuntime":{},"kind":"backend","entry":"main.luau"}}}}"#,
            RUNTIME_REVISION + 1
        ),
    )
    .unwrap();
    let held = shell.reload_installed_module_graph_at(&graph_path).unwrap();

    // Never started in this process: there is no earlier script to run.
    let mut never_started = candidate("-- update");
    let refused = shell
        .hold_backend_source(&held, &mut never_started)
        .unwrap_err();
    assert_eq!(refused.status, "runtime_held");
    assert_eq!(refused.provider_id.as_deref(), Some("@test/clock"));

    shell
        .started_backend_sources
        .insert("@test/clock".into(), "-- running".into());
    let mut restart = candidate("-- update");
    shell.hold_backend_source(&held, &mut restart).unwrap();
    assert_eq!(restart.script_source, "-- running");
}

#[test]
fn a_restart_is_requested_only_through_its_request() {
    let mut shell = Shell::new();
    assert!(!shell.restart_requested());
    shell.apply_request(CoreRequest::RestartShell).unwrap();
    assert!(shell.restart_requested());
    assert!(shell.shutdown_started);

    let mut stopping = Shell::new();
    stopping.apply_request(CoreRequest::Shutdown).unwrap();
    stopping.apply_request(CoreRequest::RestartShell).unwrap();
    assert!(!stopping.restart_requested(), "a shutdown is not turned into a restart");
}

#[test]
fn filesystem_graph_changes_are_retried_after_candidate_commit_or_abort() {
    let lock = settings_env_lock();
    for commit in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let _settings = isolated_settings_file_locked(root.path(), &lock);
        let modules = root.path().join("modules");
        fs::create_dir_all(&modules).unwrap();
        fs::write(root.path().join("module.json"),
            r#"{"name":"@test/config","version":"0.1.0","mesh":{"schemaVersion":1,"modulesDir":"modules","modules":{}}}"#).unwrap();
        let mut shell = Shell::new();
        shell.discover_modules();
        let candidate = shell.load_installed_module_graph_candidate().unwrap();
        shell.hold_legacy_graph_candidate_for_test(candidate);

        for name in ["first", "latest"] {
            let dir = modules.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("module.json"), format!(
                r#"{{"name":"@test/{name}","version":"0.1.0","mesh":{{"apiVersion":"0.1","kind":"library"}}}}"#
            )).unwrap();
            shell.reconcile_installed_graph();
        }
        assert!(shell.pending_graph_reconciliation);
        assert!(shell.retry_pending_graph_reconciliation().is_empty());

        if !commit {
            shell
                .pending_resource_preparation
                .as_ref()
                .unwrap()
                .resource_job
                .retire();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let mut requests = shell.poll_pending_resource_preparation();
            requests.extend(shell.retry_pending_graph_reconciliation());
            shell.drain_requests(&mut requests).unwrap();
            if !shell.pending_graph_reconciliation && !shell.profile_transition_pending() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "graph reconciliation did not finish"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let active = shell.installed_module_graph.as_ref().unwrap();
        assert!(active.module("@test/first").is_some());
        assert!(active.module("@test/latest").is_some());
    }
}

pub(super) fn composition_switch_fixture(dir: &Path) {
    let modules = dir.join("modules");
    let theme = modules.join("theme");
    fs::create_dir_all(&theme).unwrap();
    fs::write(
        theme.join("module.json"),
        serde_json::json!({
            "name": "@test/theme", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "theme", "provides": {"themes": [{
                "id": "fixture", "label": "Fixture", "modes": {"default": "theme.css"},
                "default_mode": "default"
            }]}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        theme.join("theme.css"),
        ":root { --color-background: #123456; }",
    )
    .unwrap();
    let base = modules.join("base");
    fs::create_dir_all(&base).unwrap();
    fs::write(
        base.join("module.json"),
        serde_json::json!({
            "name": "@test/base", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "composition", "compose": {
                "resources": {"theme": "@test/theme"},
                "settings": {"shell": {"render": {"blur": {"passes": 3}}}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    for name in ["first", "second"] {
        let frontend = modules.join(name);
        fs::create_dir_all(&frontend).unwrap();
        fs::write(
            frontend.join("module.json"),
            serde_json::json!({
                "name": format!("@test/{name}"), "version": "1.0.0",
                "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                    "surface": {"role": "layer", "width": 200, "height": 40}}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            frontend.join("main.mesh"),
            "<template><box><text>Shell</text></box></template>",
        )
        .unwrap();
        let composition = modules.join(format!("{name}-shell"));
        fs::create_dir_all(&composition).unwrap();
        fs::write(
            composition.join("module.json"),
            serde_json::json!({
                "name": format!("@test/{name}-shell"), "version": "1.0.0",
                "mesh": {"apiVersion": "0.1", "kind": "composition", "extends": "@test/base", "compose": {
                    "roots": {format!("@test/{name}#default"): {"module": format!("@test/{name}")}},
                    "settings": {"shell": {"fonts": {"ui_family": name}}}
                }}
            })
            .to_string(),
        )
        .unwrap();
    }
    fs::write(
        dir.join("module.json"),
        serde_json::json!({"mesh": {
            "schemaVersion": 1, "modulesDir": "modules", "modules": {
                "@test/theme": {"kind": "theme", "path": "theme"},
                "@test/base": {"kind": "composition", "path": "base"},
                "@test/first": {"kind": "ui", "path": "first"},
                "@test/second": {"kind": "ui", "path": "second"},
                "@test/first-shell": {"kind": "composition", "path": "first-shell"},
                "@test/second-shell": {"kind": "composition", "path": "second-shell"}
            }
        }})
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(dir.join("profiles")).unwrap();
    for name in ["first", "second"] {
        fs::write(
            dir.join(format!("profiles/{name}.json")),
            serde_json::json!({
                "schemaVersion": 3, "revision": 7,
                "from": {"module": format!("@test/{name}-shell")}
            })
            .to_string(),
        )
        .unwrap();
    }
    fs::write(dir.join("active-profile"), "first\n").unwrap();
}

#[test]
fn profile_scoped_settings_write_does_not_reactivate_the_graph() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();

    let mut requests = shell.apply_set_locale("sk-SK").unwrap();
    shell.drain_requests(&mut requests).unwrap();

    assert!(shell.reconcile_installed_graph().is_empty());
    assert!(!shell.profile_transition_pending());
}

#[test]
fn settings_write_keeps_composition_settings_and_resolves_an_undeclared_mode() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    assert_eq!(shell.settings_store.shell().fonts.ui_family.as_deref(), Some("first"));

    // The fixture theme declares only "default": a shared "light" preference
    // must not make the theme candidate invalid.
    let mut requests = shell.apply_set_theme_mode("light").unwrap();
    shell.drain_requests(&mut requests).unwrap();

    assert_eq!(shell.settings.theme.mode.as_deref(), Some("light"));
    assert_eq!(shell.theme.active_snapshot().mode, "default");
    assert_eq!(
        shell.settings_store.shell().fonts.ui_family.as_deref(),
        Some("first"),
        "a profile settings write dropped the composition's settings layer"
    );
}

#[test]
fn idle_profile_authoring_edits_reconcile_without_graph_changes() {
    let lock = settings_env_lock();
    for change in ["pointer", "remove", "profile"] {
        let dir = tempfile::tempdir().unwrap();
        let _settings = isolated_settings_file_locked(dir.path(), &lock);
        composition_switch_fixture(dir.path());
        let mut shell = Shell::new();
        shell.presentation_engine =
            mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
        shell.discover_modules();
        shell.resolve_modules().unwrap();
        shell.load_frontend_components().unwrap();
        let mut requests = shell.mount_components().unwrap();
        shell.drain_requests(&mut requests).unwrap();
        assert!(shell.reconcile_installed_graph().is_empty());
        assert!(!shell.profile_transition_pending());
        match change {
            "pointer" => fs::write(dir.path().join("active-profile"), "second\n").unwrap(),
            "remove" => fs::remove_file(dir.path().join("active-profile")).unwrap(),
            "profile" => fs::write(
                dir.path().join("profiles/first.json"),
                serde_json::json!({"schemaVersion": 3, "revision": 7,
                    "from": {"module": "@test/second-shell"}})
                .to_string(),
            )
            .unwrap(),
            _ => unreachable!(),
        }
        let mut requests = shell.reconcile_installed_graph();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            requests.extend(shell.poll_pending_resource_preparation());
            requests.extend(shell.retry_pending_graph_reconciliation());
            shell.drain_requests(&mut requests).unwrap();
            if !shell.pending_graph_reconciliation && !shell.profile_transition_pending() {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut handoff = shell.finish_profile_handoff();
        shell.drain_requests(&mut handoff).unwrap();
        match change {
            "pointer" => assert_eq!(shell.active_profile_id.as_deref(), Some("second")),
            "remove" => assert_eq!(shell.active_profile_id, None),
            "profile" => assert_eq!(shell.components[0].surface_id, "@test/second#default"),
            _ => unreachable!(),
        }
        assert!(shell.reconcile_installed_graph().is_empty());
        assert!(!shell.profile_transition_pending());
    }
}

fn mounted_composition_shell(dir: &Path) -> Shell {
    composition_switch_fixture(dir);
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell
}

fn configured_layer(shell: &Shell, surface_id: &str) -> mesh_core_presentation::SurfaceConfig {
    shell
        .presentation_engine
        .testing_surface_configs()
        .into_iter()
        .find(|(id, _)| id == surface_id)
        .unwrap_or_else(|| panic!("{surface_id} was never configured"))
        .1
}

fn settle_frames(shell: &mut Shell, surface_id: &str) {
    for _ in 0..4 {
        shell.render_components().unwrap();
        shell
            .presentation_engine
            .testing_set_surface_configured(surface_id, true);
    }
}

fn show_first_root(shell: &mut Shell) -> String {
    let surface_id = shell.components[0].surface_id.clone();
    let mut requests = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: surface_id.clone(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    settle_frames(shell, &surface_id);
    surface_id
}

#[test]
fn a_profile_switch_initializes_candidates_with_their_declared_libraries() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let library = dir.path().join("modules/lib");
    fs::create_dir_all(library.join("lib")).unwrap();
    fs::write(
        library.join("module.json"),
        serde_json::json!({
            "name": "@test/lib", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "library",
                "provides": {"libraries": [{"namespace": "@test/lib", "path": "lib"}]}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        library.join("lib/greeting.luau"),
        "return { text = 'from library' }",
    )
    .unwrap();
    fs::write(
        dir.path().join("modules/second/module.json"),
        serde_json::json!({
            "name": "@test/second", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "surface": {"role": "layer", "width": 200, "height": 40},
                "uses": {"modules": {"@test/lib": ">=1.0.0"}}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.path().join("modules/second/main.mesh"),
        "<script>local greeting = require('@test/lib/greeting')\ntext = greeting.text</script>\
         <template><box><text>{text}</text></box></template>",
    )
    .unwrap();
    let graph_path = dir.path().join("module.json");
    let mut root: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&graph_path).unwrap()).unwrap();
    root["mesh"]["modules"]["@test/lib"] = serde_json::json!({"kind": "library", "path": "lib"});
    fs::write(&graph_path, root.to_string()).unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();

    let mut requests = shell.apply_switch_profile("second");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let diagnostics = format!("{:?}", shell.diagnostics.snapshot());
        assert!(
            !diagnostics.contains("no Luau library"),
            "a candidate component failed to resolve its library: {diagnostics}"
        );
        if shell.active_profile_id.as_deref() == Some("second") {
            break;
        }
        requests.extend(shell.poll_pending_resource_preparation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_module_json_placement_edit_reaches_the_running_surface() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let surface_id = show_first_root(&mut shell);
    assert_eq!(
        configured_layer(&shell, &surface_id).edge,
        Some(mesh_core_wayland::Edge::Top)
    );

    fs::write(
        dir.path().join("modules/first/module.json"),
        serde_json::json!({
            "name": "@test/first", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "surface": {"role": "layer", "anchor": "bottom", "width": 200, "height": 40}}
        })
        .to_string(),
    )
    .unwrap();
    let mut requests = shell.reconcile_installed_graph();
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        requests.extend(shell.poll_pending_resource_preparation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    show_first_root(&mut shell);

    assert_eq!(
        configured_layer(&shell, &surface_id).edge,
        Some(mesh_core_wayland::Edge::Bottom)
    );
}

#[test]
fn a_quarantined_component_recovers_its_root_surface_styles_on_reload() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let source = |marker: &str| {
        format!(
            "<template><box class=\"root\"><text>{marker}</text></box></template>\
             <style>.root {{ margin-top: 30px; exclusive-zone: none; height: 40px; }}</style>"
        )
    };
    let main = dir.path().join("modules/first/main.mesh");
    fs::write(&main, source("healthy")).unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let surface_id = show_first_root(&mut shell);
    let healthy = configured_layer(&shell, &surface_id);
    assert_eq!((healthy.margin_top, healthy.exclusive_zone), (30, 0));

    for _ in 0..crate::shell::types::COMPONENT_FAILURES_BEFORE_QUARANTINE {
        shell.contain_component_failure(0, "tick", "injected failure");
    }
    assert!(shell.component_is_quarantined(0));
    settle_frames(&mut shell, &surface_id);

    std::thread::sleep(Duration::from_millis(20));
    fs::write(&main, source("recovered")).unwrap();
    shell.next_frontend_reload_check = Instant::now();
    shell.reload_frontend_components_if_changed().unwrap();
    assert!(
        !shell.component_is_quarantined(0),
        "the source edit recovers it"
    );
    settle_frames(&mut shell, &surface_id);

    let recovered = configured_layer(&shell, &surface_id);
    assert_eq!(
        (recovered.margin_top, recovered.exclusive_zone),
        (30, 0),
        "the recovered root's margin and exclusive zone reach the compositor"
    );
}

#[test]
fn a_recovered_component_catches_up_on_what_changed_while_it_was_quarantined() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let main = dir.path().join("modules/first/main.mesh");
    let source = |marker: &str| {
        format!(
            r#"<template><box><text>{marker} {{seen_label}} {{seen_visible}}</text></box></template>
<props>{{ label = {{ type = "string", default = "default" }} }}</props>
<script lang="luau">
seen_label = ""
seen_visible = "hidden"
function init(self)
    seen_label = props.label
    seen_visible = if surface.visible then "shown" else "hidden"
end
</script>"#
        )
    };
    fs::write(&main, source("healthy")).unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let surface_id = show_first_root(&mut shell);
    let mut requests = shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: surface_id.clone(),
        })
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    for _ in 0..crate::shell::types::COMPONENT_FAILURES_BEFORE_QUARANTINE {
        shell.contain_component_failure(0, "tick", "injected failure");
    }
    assert!(shell.component_is_quarantined(0));

    let mut settings = (*shell.settings_store).clone();
    settings.set_namespace(
        &surface_id,
        serde_json::json!({
            "surface": { "anchor": "bottom" },
            "props": { "global": { "label": "changed" } }
        }),
    );
    shell.settings_store = Arc::new(settings);
    shell.apply_settings_to_components().unwrap();
    show_first_root(&mut shell);

    std::thread::sleep(Duration::from_millis(20));
    fs::write(&main, source("recovered")).unwrap();
    shell.next_frontend_reload_check = Instant::now();
    shell.reload_frontend_components_if_changed().unwrap();
    assert!(!shell.component_is_quarantined(0));
    settle_frames(&mut shell, &surface_id);

    assert_eq!(
        configured_layer(&shell, &surface_id).edge,
        Some(mesh_core_wayland::Edge::Bottom)
    );
    let tree = shell.components[0].component.last_widget_tree().unwrap();
    assert!(
        format!("{tree:?}").contains("recovered changed shown"),
        "{tree:?}"
    );
}

#[test]
fn source_that_does_not_compile_leaves_the_running_component_alone() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let main = dir.path().join("modules/first/main.mesh");
    fs::write(&main, "<template><text>good</text></template>").unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let surface_id = show_first_root(&mut shell);
    let reload_errors = |shell: &Shell| {
        shell
            .diagnostics
            .active_issues()
            .iter()
            .filter(|issue| issue.issue_code.ends_with(":reload"))
            .count()
    };

    std::thread::sleep(Duration::from_millis(20));
    fs::write(&main, "<template><Missing /></template>").unwrap();
    for _ in 0..crate::shell::types::COMPONENT_FAILURES_BEFORE_QUARANTINE + 1 {
        shell.next_frontend_reload_check = Instant::now();
        shell.reload_frontend_components_if_changed().unwrap();
    }
    assert!(!shell.component_is_quarantined(0));
    assert_eq!(shell.components[0].failure_count, 0);
    assert_eq!(reload_errors(&shell), 1);
    settle_frames(&mut shell, &surface_id);

    fs::write(&main, "<template><text>fixed</text></template>").unwrap();
    shell.next_frontend_reload_check = Instant::now();
    shell.reload_frontend_components_if_changed().unwrap();
    assert_eq!(reload_errors(&shell), 0);
}

#[test]
fn a_multi_slot_edit_with_one_invalid_slot_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let profile_path = dir.path().join("profiles/first.json");
    let before = fs::read(&profile_path).unwrap();
    let generation = shell.latest_service_state["mesh.composition"].state["generation"]
        .as_str()
        .unwrap()
        .to_string();

    let error = shell
        .apply_node_slot_edits(
            "first",
            vec![
                (
                    "@test/first#default".into(),
                    "start".into(),
                    Some(serde_json::json!([])),
                ),
                (
                    "@test/first#default".into(),
                    "end".into(),
                    Some(serde_json::json!("not a node list")),
                ),
            ],
            &generation,
        )
        .unwrap_err();

    assert!(error.to_string().contains("invalid_node_props"), "{error}");
    assert_eq!(fs::read(&profile_path).unwrap(), before);
}

#[test]
fn live_reconcile_reads_the_graph_on_a_worker_and_activates_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let packages = &shell.latest_service_state["mesh.packages"].state;
    assert_eq!(packages["profiles"], serde_json::json!(["first", "second"]));
    assert_eq!(packages["active_profile"], "first");
    let details = &packages["profile_details"];
    assert_eq!(details["first"]["composition"], "@test/first-shell");
    assert_eq!(details["second"]["composition"], "@test/second-shell");
    assert_eq!(details["first"]["theme"], shell.theme.active().id);
    assert_eq!(
        details["second"]["roots"][0]["instance"],
        "@test/second#default"
    );
    assert_eq!(details["second"]["roots"][0]["anchor"], "top");

    // Only an edited profile is resolved again.
    let resolved = shell.profile_summaries.resolved;
    shell.sync_packages_service_state().unwrap();
    assert_eq!(shell.profile_summaries.resolved, resolved);
    let second = dir.path().join("profiles/second.json");
    let original = fs::read_to_string(&second).unwrap();
    fs::write(&second, "{ not a profile").unwrap();
    shell.sync_packages_service_state().unwrap();
    assert_eq!(shell.profile_summaries.resolved, resolved + 1);
    let packages = &shell.latest_service_state["mesh.packages"].state;
    assert!(packages["profile_details"].get("second").is_none());
    assert_eq!(packages["profiles"], serde_json::json!(["first", "second"]));
    fs::write(
        &second,
        serde_json::json!({
            "schemaVersion": mesh_core_module::package::PROFILE_SCHEMA_VERSION,
            "roots":{"@test/second#extra":{"module":"@test/second","surface":{"anchor":"right"}}}
        })
        .to_string(),
    )
    .unwrap();
    shell.sync_packages_service_state().unwrap();
    let details = &shell.latest_service_state["mesh.packages"].state["profile_details"];
    assert_eq!(
        details["second"]["roots"][0]["anchor"], "right",
        "{details}"
    );
    assert!(details["second"]["roots"][0]["designed_anchor"].is_null());
    fs::write(&second, original).unwrap();
    shell.sync_packages_service_state().unwrap();
    let details = &shell.latest_service_state["mesh.packages"].state["profile_details"];
    assert_eq!(details["second"]["composition"], "@test/second-shell");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    fs::write(dir.path().join("active-profile"), "second\n").unwrap();

    let mut requests = shell.reconcile_installed_graph();
    assert!(requests.is_empty());
    assert!(shell.pending_graph_load.is_some(), "the read is in flight");
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));

    let message = rx.blocking_recv().expect("graph load completion");
    assert!(matches!(
        message,
        crate::shell::ShellMessage::GraphCandidateLoaded { .. }
    ));
    shell.handle_shell_message(&mut requests, message).unwrap();
    assert!(shell.pending_graph_load.is_none());
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.active_profile_id.as_deref() != Some("second") {
        if let Ok(message) = rx.try_recv() {
            shell.handle_shell_message(&mut requests, message).unwrap();
        }
        requests.extend(shell.poll_pending_resource_preparation());
        requests.extend(shell.retry_pending_graph_reconciliation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        shell.latest_service_state["mesh.packages"].state["active_profile"],
        "second"
    );
}

#[test]
fn reconcile_requests_during_a_graph_read_coalesce_into_one_rerun() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);

    shell.reconcile_installed_graph();
    let first = shell.graph_load_ticket;
    shell.reconcile_installed_graph();
    shell.reconcile_installed_graph();
    assert_eq!(
        shell.graph_load_ticket, first,
        "no second worker while one reads"
    );
    assert!(shell.pending_graph_load.as_ref().unwrap().rerun);

    let message = rx.blocking_recv().unwrap();
    shell
        .handle_shell_message(&mut VecDeque::new(), message)
        .unwrap();
    assert_eq!(shell.graph_load_ticket, first + 1, "one rerun reads again");
    let message = rx.blocking_recv().unwrap();
    shell
        .handle_shell_message(&mut VecDeque::new(), message)
        .unwrap();
    assert!(shell.pending_graph_load.is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn a_rejected_candidate_is_not_rebuilt_until_its_inputs_change() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    fs::write(dir.path().join("active-profile"), "second\n").unwrap();

    // Whether the reconcile started an activation, which is then made to fail.
    let attempt = |shell: &mut Shell| {
        shell.reconcile_installed_graph();
        let Some(pending) = shell.pending_resource_preparation.as_ref() else {
            return false;
        };
        pending.resource_job.retire();
        let deadline = Instant::now() + Duration::from_secs(10);
        while shell.profile_transition_pending() {
            let mut requests = shell.poll_pending_resource_preparation();
            shell.drain_requests(&mut requests).unwrap();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
        true
    };

    assert!(attempt(&mut shell));
    assert!(!attempt(&mut shell), "nothing changed since the rejection");

    fs::write(
        dir.path().join("modules/second/main.mesh"),
        "<template><box><text>Repaired shell</text></box></template>",
    )
    .unwrap();
    assert!(attempt(&mut shell), "an edited source is a new candidate");
    assert!(!attempt(&mut shell));

    shell.attempted_reconciliation.as_mut().unwrap().expire_for_test();
    assert!(attempt(&mut shell), "a passing cause gets another try");
    assert!(!attempt(&mut shell));
}

#[test]
fn a_candidate_rejected_for_its_settings_is_tried_when_they_are_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let settings = dir.path().join("settings.json");
    fs::write(&settings, "{ not json").unwrap();
    fs::write(dir.path().join("active-profile"), "second\n").unwrap();

    shell.reconcile_installed_graph();
    assert!(!shell.profile_transition_pending());
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));

    fs::write(&settings, "{}").unwrap();
    shell.reconcile_installed_graph();
    assert!(shell.profile_transition_pending(), "the repair is a new input");
}

#[test]
fn a_change_held_back_after_a_rejection_is_tried_without_another_event() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    fs::write(dir.path().join("active-profile"), "second\n").unwrap();
    let reject = |shell: &mut Shell| {
        let pending = shell.pending_resource_preparation.as_ref().unwrap();
        pending.resource_job.retire();
        let deadline = Instant::now() + Duration::from_secs(10);
        while shell.profile_transition_pending() {
            let mut requests = shell.poll_pending_resource_preparation();
            shell.drain_requests(&mut requests).unwrap();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    shell.reconcile_installed_graph();
    reject(&mut shell);
    shell.retry_pending_graph_reconciliation();
    assert!(!shell.profile_transition_pending(), "a rejection alone is not retried");
    assert!(shell.rejected_reconciliation_deadline().is_none());

    shell.reconcile_installed_graph();
    shell.retry_pending_graph_reconciliation();
    assert!(!shell.profile_transition_pending(), "too soon");
    assert!(shell.rejected_reconciliation_deadline().is_some());

    shell.attempted_reconciliation.as_mut().unwrap().expire_for_test();
    shell.retry_pending_graph_reconciliation();
    assert!(shell.profile_transition_pending());
    assert!(shell.rejected_reconciliation_deadline().is_none());
}

#[test]
fn a_graph_read_that_raced_a_commit_is_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);

    shell.reconcile_installed_graph();
    let first = shell.graph_load_ticket;
    shell.graph_epoch += 1;
    let message = rx.blocking_recv().unwrap();
    shell
        .handle_shell_message(&mut VecDeque::new(), message)
        .unwrap();
    assert_eq!(shell.graph_load_ticket, first + 1, "stale read is redone");
}

#[test]
fn retired_watcher_event_reconciles_current_profile() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.file_watch_set = crate::shell::file_watch::WatchSet::new(2, Vec::new());
    fs::write(dir.path().join("active-profile"), "second\n").unwrap();
    let mut requests = VecDeque::new();
    shell
        .handle_shell_message(
            &mut requests,
            super::types::ShellMessage::FilesystemChanged {
                generation: 1,
                paths: None,
            },
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        requests.extend(shell.poll_pending_resource_preparation());
        requests.extend(shell.retry_pending_graph_reconciliation());
        shell.drain_requests(&mut requests).unwrap();
        if !shell.pending_graph_reconciliation && !shell.profile_transition_pending() {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(shell.active_profile_id.as_deref(), Some("second"));
}

#[test]
fn a_root_mounted_again_under_its_id_keeps_reporting_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let root = |shell: &Shell| {
        shell
            .components
            .iter()
            .position(|runtime| runtime.surface_id == "@test/first#default")
            .unwrap()
    };
    let reported = |shell: &Shell, message: &str| {
        format!("{:?}", shell.diagnostics.snapshot()).contains(message)
    };

    let manifest = dir.path().join("modules/first/module.json");
    let mut module: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    module["version"] = "1.0.1".into();
    fs::write(&manifest, module.to_string()).unwrap();
    let mut requests = shell.reconcile_installed_graph();
    let deadline = Instant::now() + Duration::from_secs(10);
    let index = root(&shell);
    shell.contain_component_failure(index, "tick", "raised while the replacement prepares");
    while shell.profile_transition_pending() {
        assert!(reported(&shell, "raised while the replacement prepares"));
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the reactivation did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    assert!(
        !reported(&shell, "raised while the replacement prepares"),
        "the changed root was mounted again"
    );

    let index = root(&shell);
    shell.contain_component_failure(index, "tick", "raised by the replacement");
    assert!(reported(&shell, "raised by the replacement"));
}

#[test]
fn package_changes_are_refused_while_an_activation_is_prepared() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    shell.hold_profile_candidate_for_test("second");

    let source = tempfile::tempdir().unwrap();
    fs::write(
        source.path().join("module.json"),
        serde_json::json!({"name": "@test/extra", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh"}})
        .to_string(),
    )
    .unwrap();
    fs::write(source.path().join("main.mesh"), "<template><box/></template>").unwrap();
    let install = shell.apply_install_module(
        source.path().to_str().unwrap(),
        None,
        false,
        false,
        false,
        None,
    );
    let uninstall = shell.apply_uninstall_module("@test/first", true);
    for refused in [install, uninstall] {
        assert!(refused.unwrap_err().to_string().contains("still being applied"));
    }
    shell.begin_profile_activation("first", None);

    assert_eq!(
        shell
            .pending_resource_preparation
            .as_ref()
            .map(|pending| pending.profile_id.as_str()),
        Some("second"),
        "the prepared candidate is intact"
    );
    assert!(dir.path().join("modules/first/module.json").exists());

    shell.pending_resource_preparation = None;
    shell.pending_profile_write = Some(crate::shell::runtime::PendingProfileWrite {
        worker: std::thread::spawn(|| {}),
        call_ids: Vec::new(),
        restore_pointer: None,
    });
    assert!(shell.apply_uninstall_module("@test/first", true).is_err());
}

#[test]
fn deferred_profile_changes_survive_candidate_commit_and_abort() {
    let lock = settings_env_lock();
    for commit in [true, false] {
        for change in ["pointer", "remove", "profile"] {
            let dir = tempfile::tempdir().unwrap();
            let _settings = isolated_settings_file_locked(dir.path(), &lock);
            composition_switch_fixture(dir.path());
            let mut shell = Shell::new();
            shell.presentation_engine =
                mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
            shell.discover_modules();
            shell.resolve_modules().unwrap();
            shell.load_frontend_components().unwrap();
            let mut requests = shell.mount_components().unwrap();
            shell.drain_requests(&mut requests).unwrap();
            shell.hold_profile_candidate_for_test("first");
            match change {
                "pointer" => fs::write(dir.path().join("active-profile"), "second\n").unwrap(),
                "remove" => fs::remove_file(dir.path().join("active-profile")).unwrap(),
                "profile" => fs::write(
                    dir.path().join("profiles/first.json"),
                    serde_json::json!({"schemaVersion": 3, "revision": 8,
                        "from": {"module": "@test/second-shell"}})
                    .to_string(),
                )
                .unwrap(),
                _ => unreachable!(),
            }
            shell.reconcile_installed_graph();
            if !commit {
                shell
                    .pending_resource_preparation
                    .as_ref()
                    .unwrap()
                    .resource_job
                    .retire();
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let mut requests = shell.poll_pending_resource_preparation();
                requests.extend(shell.retry_pending_graph_reconciliation());
                shell.drain_requests(&mut requests).unwrap();
                if !shell.pending_graph_reconciliation && !shell.profile_transition_pending() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "reconciliation did not finish for {change}"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut handoff = shell.finish_profile_handoff();
            shell.drain_requests(&mut handoff).unwrap();
            match change {
                "pointer" => {
                    assert_eq!(
                        fs::read_to_string(dir.path().join("active-profile"))
                            .unwrap()
                            .trim(),
                        "second"
                    );
                    assert_eq!(shell.active_profile_id.as_deref(), Some("second"));
                }
                "remove" => {
                    assert!(!dir.path().join("active-profile").exists());
                    assert_eq!(shell.active_profile_id, None);
                }
                "profile" => {
                    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
                    assert_eq!(shell.components[0].surface_id, "@test/second#default");
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn the_previous_profile_stays_on_screen_until_the_new_one_submits() {
    check_profile_handoff(false);
}

#[test]
fn reduced_motion_retires_the_previous_profile_at_the_first_submission() {
    check_profile_handoff(true);
}

fn check_profile_handoff(reduced: bool) {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let old = "@test/first#default";
    let new = "@test/second#default";
    let mut shown = shell
        .set_surface_visibility_now(old.to_string(), true)
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    let mut requests = shell.apply_switch_profile("second");
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the switch did not commit");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    let mounted = |shell: &Shell, id: &str| {
        shell.components.iter().any(|r| r.surface_id == id && r.mounted)
    };
    assert!(mounted(&shell, old) && mounted(&shell, new));
    shell.settings.motion.reduced = reduced;
    let mut shown = shell
        .set_surface_visibility_now(new.to_string(), true)
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    assert!(shell.surface_is_effectively_visible(new));
    let mut requests = shell.advance_profile_handoff();
    shell.drain_requests(&mut requests).unwrap();
    assert!(
        shell
            .core
            .surfaces
            .get(old)
            .is_some_and(|state| state.visible),
        "the old shell waits for the new one's first frame"
    );
    let index = shell.components.iter().position(|runtime| runtime.surface_id == new).unwrap();
    shell.components[index].painted = true;
    let mut requests = shell.advance_profile_handoff();
    shell.drain_requests(&mut requests).unwrap();
    assert!(
        shell.core.surfaces[old].closing_until.is_none(),
        "a prewarmed frame waiting on its configure must not expose a blank desktop"
    );
    shell.note_profile_frame(index);
    let mut requests = shell.advance_profile_handoff();
    shell.drain_requests(&mut requests).unwrap();
    if reduced {
        assert!(!mounted(&shell, old));
        assert!(mounted(&shell, new));
        assert!(shell.profile_handoff_deadline().is_none());
        return;
    }
    assert!(
        shell
            .core
            .surfaces
            .get(old)
            .is_some_and(|state| state.closing_until.is_some()),
        "the old shell fades out instead of vanishing"
    );
    std::thread::sleep(Duration::from_millis(350));
    let mut requests = shell.complete_due_surface_transitions().unwrap();
    requests.extend(shell.advance_profile_handoff());
    shell.drain_requests(&mut requests).unwrap();
    assert!(!mounted(&shell, old), "the old shell retires once hidden");
    assert!(mounted(&shell, new));
    assert!(shell.profile_handoff_deadline().is_none());
}

#[test]
fn a_profile_switch_does_not_replay_its_own_pointer_write() {
    // The switch rewrites the active-profile pointer, and the watcher reports
    // that while the switch is still pending. Replaying the deferred event as
    // a forced reconciliation re-activated the profile just committed.
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let mut requests = shell.apply_switch_profile("second");
    shell.reconcile_installed_graph();
    assert!(shell.pending_graph_reconciliation);
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the switch did not commit");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.active_profile_id.as_deref(), Some("second"));
    let generation = shell.activation_generation;
    let mut requests = shell.retry_pending_graph_reconciliation();
    shell.drain_requests(&mut requests).unwrap();
    assert!(!shell.pending_graph_reconciliation);
    assert!(!shell.profile_transition_pending());
    assert!(shell.pending_resource_preparation.is_none());
    assert_eq!(shell.activation_generation, generation);
}

#[test]
fn composition_startup_and_live_switch_have_identical_roots_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.components.len(), 1);
    assert_eq!(shell.components[0].surface_id, "@test/first#default");
    assert_eq!(shell.settings.fonts.ui_family.as_deref(), Some("first"));
    assert_eq!(
        shell.settings_store.to_value()["shell"]["theme"]["active"],
        "@test/theme"
    );
    assert_eq!(
        shell.settings_store.to_value()["shell"]["render"]["blur"]["passes"],
        3
    );
    let initial_settings = shell.settings_store.to_value();
    for (generation, name, previous) in [(1, "second", "first"), (2, "first", "second")] {
        let (sender, mut receiver) = tokio::sync::oneshot::channel();
        let mut requests = shell.apply_switch_profile_with_ack(name, Some(sender));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            shell.drain_requests(&mut requests).unwrap();
            if shell.pending_resource_preparation.is_none()
                && shell.pending_profile_switch.is_none()
            {
                break;
            }
            assert!(Instant::now() < deadline, "profile switch did not finish");
            std::thread::sleep(Duration::from_millis(1));
            requests.extend(shell.poll_pending_resource_preparation());
        }
        let acknowledgement = receiver.try_recv().unwrap();
        assert!(
            matches!(
                acknowledgement,
                super::super::types::IpcProfileSwitchResponse::Committed { .. }
            ),
            "{acknowledgement:?}"
        );
        let mut handoff = shell.finish_profile_handoff();
        shell.drain_requests(&mut handoff).unwrap();
        assert_eq!(shell.components.len(), 1);
        assert_eq!(
            shell.components[0].surface_id,
            format!("@test/{name}#default")
        );
        assert!(
            shell
                .presentation_engine
                .testing_destroyed_surfaces()
                .contains(&format!("@test/{previous}#default"))
        );
        let snapshot = shell.active_snapshot().unwrap();
        assert_eq!(snapshot.generation(), generation);
        assert_eq!(snapshot.profile_revision(), Some(7));
        assert_eq!(
            snapshot.roots().get(&format!("@test/{name}#default")),
            Some(&format!("@test/{name}"))
        );
        assert_eq!(shell.settings.fonts.ui_family.as_deref(), Some(name));
        let mut restarted = Shell::new();
        restarted.discover_modules();
        restarted.resolve_modules().unwrap();
        restarted.load_frontend_components().unwrap();
        assert_eq!(restarted.components.len(), 1);
        assert_eq!(
            restarted.components[0].surface_id,
            shell.components[0].surface_id
        );
        assert_eq!(
            restarted.settings_store.to_value(),
            shell.settings_store.to_value()
        );
    }
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = Instant::now();
    let mut requests = shell.reload_locale_if_settings_changed().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.settings_store.to_value(), initial_settings);
    fs::write(
        dir.path().join("profiles/broken.json"),
        serde_json::json!({
            "schemaVersion": 3, "from": {"module": "@test/missing"}
        })
        .to_string(),
    )
    .unwrap();
    let (sender, mut receiver) = tokio::sync::oneshot::channel();
    shell.apply_switch_profile_with_ack("broken", Some(sender));
    assert!(matches!(
        receiver.try_recv().unwrap(),
        super::super::types::IpcProfileSwitchResponse::Rejected { .. }
    ));
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
    assert_eq!(shell.components[0].surface_id, "@test/first#default");
    assert_eq!(shell.settings_store.to_value(), initial_settings);
    assert_eq!(
        fs::read_to_string(dir.path().join("active-profile"))
            .unwrap()
            .trim(),
        "first"
    );
    let paths =
        mesh_core_module::package::ProfilePaths::from_root_graph(&dir.path().join("module.json"))
            .unwrap();
    assert!(paths.load("first").unwrap().roots.is_empty());
    assert!(paths.load("second").unwrap().settings.is_empty());
}

#[test]
fn composition_startup_preserves_user_deltas_and_theme_precedence() {
    let dir = tempfile::tempdir().unwrap();
    composition_switch_fixture(dir.path());
    let graph_path = dir.path().join("module.json");
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path).unwrap();
    let profile_path = paths.profile_path("first").unwrap();
    fs::write(
        &profile_path,
        serde_json::json!({
            "schemaVersion": 3, "revision": 9,
            "from": {"module": "@test/first-shell"},
            "roots": {"@test/first#default": {"active": false}},
            "settings": {"shell": {"fonts": {"ui_family": "user"}}}
        })
        .to_string(),
    )
    .unwrap();
    let (mode, profile) = startup_composition(&graph_path);
    assert!(matches!(
        mode,
        ShellCompositionMode::ConfiguredProfile { .. }
    ));
    let (_, mut profile) = profile.unwrap();
    assert_eq!(profile.revision, 9);
    assert!(!profile.roots["@test/first#default"].is_active());
    let shared = mesh_core_config::SettingsStore::from_value(
        dir.path().join("settings.json"),
        serde_json::json!({"shell": {"theme": {"active": "user-theme"}}}),
    )
    .unwrap();
    let effective =
        super::super::discovery::effective_profile_settings(shared.clone(), Some(&profile))
            .unwrap();
    assert_eq!(effective.to_value()["shell"]["fonts"]["ui_family"], "user");
    assert_eq!(effective.to_value()["shell"]["render"]["blur"]["passes"], 3);
    assert_eq!(
        effective.to_value()["shell"]["theme"]["active"],
        "user-theme"
    );
    profile.settings.insert(
        "shell".into(),
        serde_json::json!({"theme": {"active": "pinned-theme"}}),
    );
    let pinned =
        super::super::discovery::effective_profile_settings(shared, Some(&profile)).unwrap();
    assert_eq!(
        pinned.to_value()["shell"]["theme"]["active"],
        "pinned-theme"
    );
}

#[test]
fn unavailable_startup_composition_enters_recovery() {
    let dir = tempfile::tempdir().unwrap();
    composition_switch_fixture(dir.path());
    fs::remove_file(dir.path().join("modules/first-shell/module.json")).unwrap();
    let (mode, profile) = startup_composition(&dir.path().join("module.json"));
    assert!(matches!(mode, ShellCompositionMode::Recovery { .. }));
    assert!(profile.is_none());
}

#[test]
fn remounted_surface_reads_unchanged_packages_on_first_paint() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let path = dir.path().join("module.json");
    let mut graph: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    graph["mesh"]["capabilityApprovals"] =
        serde_json::json!({"@test/first": ["service.packages.read"]});
    fs::write(&path, graph.to_string()).unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let module = dir.path().join("modules/first");
    fs::write(
        module.join("main.mesh"),
        r#"<script lang="luau">
local packages = require("mesh.packages")
function installed() return #(packages.profiles or {}) end
</script>
<template><box><text>{installed()}</text></box></template>"#,
    )
    .unwrap();
    fs::write(
        module.join("module.json"),
        serde_json::json!({
            "name": "@test/first", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "ui", "entry": "main.mesh",
                "uses": {"interfaces": {"mesh.packages": ">=1.0"},
                         "capabilities": ["service.packages.read"]},
                "surface": {"role": "layer", "anchor": "bottom"}}
        })
        .to_string(),
    )
    .unwrap();
    let mut requests = shell.reconcile_installed_graph();
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        requests.extend(shell.poll_pending_resource_preparation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    let id = show_first_root(&mut shell);
    let component = shell.components.iter().find(|r| r.surface_id == id).unwrap();
    let tree = component.component.last_widget_tree().unwrap();
    let text = tree
        .children
        .first()
        .and_then(|root| root.children.first())
        .and_then(|node| node.attributes.get(mesh_core_elements::Prop::Content));
    assert_eq!(
        text.map(String::as_str),
        Some("2"),
        "root {id} child {:?} diagnostics {:?}",
        tree.children.first().map(|n| (&n.tag, &n.attributes)),
        shell.diagnostics.snapshot()
    );
}

#[test]
fn outgoing_profile_surfaces_keep_their_theme_until_they_retire() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let old = "@test/first#default";
    let new = "@test/second#default";
    let mut shown = shell
        .set_surface_visibility_now(old.to_string(), true)
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    let outgoing_revision = shell.theme.active().revision();
    let mut requests = shell.apply_switch_profile("second");
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the switch did not commit");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    assert_ne!(
        shell.theme.active().revision(),
        outgoing_revision,
        "the switch installs the incoming profile's theme"
    );
    let runtime = |shell: &Shell, id: &str| {
        shell
            .components
            .iter()
            .position(|runtime| runtime.surface_id == id)
            .unwrap()
    };
    let outgoing = runtime(&shell, old);
    assert_eq!(
        shell.components[outgoing]
            .pinned_theme
            .as_ref()
            .map(|theme| theme.revision()),
        Some(outgoing_revision),
        "the outgoing surface keeps painting with its own theme"
    );
    assert!(shell.components[runtime(&shell, new)].pinned_theme.is_none());

    let mut requests = shell.finish_profile_handoff();
    shell.drain_requests(&mut requests).unwrap();
    assert!(!shell.components.iter().any(|runtime| runtime.surface_id == old));
}

#[test]
fn outgoing_profile_surfaces_keep_their_bound_values_until_they_retire() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    fs::write(
        dir.path().join("modules/first/main.mesh"),
        r#"<script lang="luau">armed = false</script>
<template><box><icon name={armed and "object-select" or "system-reboot"} size="16" /><text>{armed and "armed" or "idle"}</text></box></template>"#,
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let old = "@test/first#default";
    let mut shown = shell
        .set_surface_visibility_now(old.to_string(), true)
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    shell.render_components().unwrap();
    let bound = |shell: &Shell| {
        let runtime = shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == old)
            .expect("the outgoing root is still mounted");
        let tree = runtime.component.last_widget_tree().unwrap();
        let root = tree.children.first().unwrap();
        root.children
            .iter()
            .map(|node| {
                node.attributes
                    .get(mesh_core_elements::Prop::Name)
                    .or_else(|| node.attributes.get(mesh_core_elements::Prop::Content))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(bound(&shell), ["system-reboot", "idle"]);

    let mut requests = shell.apply_switch_profile("second");
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the switch did not commit");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    shell.render_components().unwrap();
    assert_eq!(
        bound(&shell),
        ["system-reboot", "idle"],
        "the outgoing surface keeps evaluating its bindings while it fades"
    );
}

#[test]
fn outgoing_profile_surfaces_resolve_their_own_libraries_until_they_retire() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let library = dir.path().join("modules/lib");
    fs::create_dir_all(library.join("lib")).unwrap();
    fs::write(
        library.join("module.json"),
        serde_json::json!({
            "name": "@test/lib", "version": "1.0.0",
            "mesh": {"apiVersion": "0.1", "kind": "library",
                "provides": {"libraries": [{"namespace": "@test/lib", "path": "lib"}]}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(library.join("lib/init.luau"), "return { label = 'from-lib' }").unwrap();
    let root = dir.path().join("module.json");
    let mut graph: serde_json::Value = serde_json::from_str(&fs::read_to_string(&root).unwrap()).unwrap();
    graph["mesh"]["modules"]["@test/lib"] = serde_json::json!({"kind": "library", "path": "lib"});
    fs::write(&root, graph.to_string()).unwrap();
    let first = dir.path().join("modules/first");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(first.join("module.json")).unwrap()).unwrap();
    manifest["mesh"]["uses"] = serde_json::json!({"modules": {"@test/lib": "^1"}});
    fs::write(first.join("module.json"), manifest.to_string()).unwrap();
    // The child mounts only after the switch has committed, so its runtime is
    // created while the incoming profile's catalog is published.
    fs::write(
        first.join("lib-value.mesh"),
        r#"<script lang="luau">local lib = require("@test/lib")
label = lib.label</script>
<template><text>{label}</text></template>"#,
    )
    .unwrap();
    fs::write(
        first.join("main.mesh"),
        r#"<script lang="luau">local LibValue = require("./lib-value.mesh")
show = false
task.delay(1000, function() show = true end)</script>
<template><box>{#if show}<LibValue />{/if}<text>Shell</text></box></template>"#,
    )
    .unwrap();
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let old = "@test/first#default";
    let mut shown = shell
        .set_surface_visibility_now(old.to_string(), true)
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    shell.render_components().unwrap();

    let mut requests = shell.apply_switch_profile("second");
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the switch did not commit");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();
    assert!(
        shell.components.iter().any(|runtime| runtime.surface_id == old),
        "the outgoing root is still mounted while it fades"
    );

    clock.advance(Duration::from_millis(1100));
    let mut ticked = shell.tick_components().unwrap();
    shell.drain_requests(&mut ticked).unwrap();
    shell.render_components().unwrap();
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == old)
        .expect("the outgoing root is still mounted");
    let mut texts = Vec::new();
    mesh_core_frontend_runtime::component::testing::collect_text_content(
        runtime.component.last_widget_tree().unwrap(),
        &mut texts,
    );
    assert!(
        texts.iter().any(|text| text == "from-lib"),
        "the child created after the switch resolves the outgoing profile's library: {texts:?}"
    );
}

#[test]
fn a_profile_root_that_fails_to_parse_is_left_out_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    fs::write(
        dir.path().join("modules/second/main.mesh"),
        "<<<<<<< HEAD\n<template><box><text>Shell</text></box></template>\n=======\n>>>>>>> theirs\n",
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();

    let mut requests = shell.apply_switch_profile("second");
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        shell.drain_requests(&mut requests).unwrap();
        requests.extend(shell.poll_pending_resource_preparation());
        assert!(Instant::now() < deadline, "the switch did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
    shell.drain_requests(&mut requests).unwrap();

    assert_eq!(
        shell.active_profile_id.as_deref(),
        Some("second"),
        "the switch commits without the broken root"
    );
    assert!(
        !shell
            .components
            .iter()
            .any(|runtime| runtime.surface_id == "@test/second#default")
    );
    let snapshot = shell.diagnostics.snapshot();
    assert!(
        format!("{snapshot:?}").contains("frontend_load_failed"),
        "the failure is reported against the module"
    );
}

#[test]
fn a_switch_requested_during_another_transition_waits_and_the_latest_wins() {
    use super::super::types::IpcProfileSwitchResponse;
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
    // Stands in for the transition in flight: the previous switch's durable
    // pointer write, a prepared candidate, or startup's provider preparation.
    shell.pending_profile_write = Some(crate::shell::runtime::PendingProfileWrite {
        worker: std::thread::spawn(|| {}),
        call_ids: Vec::new(),
        restore_pointer: None,
    });

    let (superseded_sender, mut superseded) = tokio::sync::oneshot::channel();
    let mut requests = shell.apply_switch_profile_with_ack("first", Some(superseded_sender));
    shell.drain_requests(&mut requests).unwrap();
    assert!(
        superseded.try_recv().is_err(),
        "a waiting switch is not answered yet"
    );
    let (latest_sender, mut latest) = tokio::sync::oneshot::channel();
    let mut requests = shell.apply_switch_profile_with_ack("second", Some(latest_sender));
    shell.drain_requests(&mut requests).unwrap();
    assert!(matches!(
        superseded.try_recv().unwrap(),
        IpcProfileSwitchResponse::Superseded { profile_id, superseded_by, .. }
            if profile_id == "first" && superseded_by == "second"
    ));
    assert_eq!(shell.next_profile_id().as_deref(), Some("first"));
    assert!(shell.start_queued_profile_switch().is_empty());
    assert!(!shell.profile_transition_pending());
    assert!(latest.try_recv().is_err());

    shell
        .pending_profile_write
        .take()
        .unwrap()
        .worker
        .join()
        .unwrap();
    let mut requests = shell.start_queued_profile_switch();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        shell.drain_requests(&mut requests).unwrap();
        if !shell.profile_transition_pending() {
            break;
        }
        assert!(Instant::now() < deadline, "the queued switch did not commit");
        std::thread::sleep(Duration::from_millis(1));
        requests.extend(shell.poll_pending_resource_preparation());
    }
    let outcome = latest.try_recv().unwrap();
    assert!(
        matches!(
            &outcome,
            IpcProfileSwitchResponse::Committed { profile_id, .. } if profile_id == "second"
        ),
        "{outcome:?}"
    );
    assert_eq!(shell.active_profile_id.as_deref(), Some("second"));
    assert!(shell.queued_profile_switch.is_none());
}

#[test]
fn live_switch_uses_candidate_approvals_and_keeps_the_desktop_on_denial() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    composition_switch_fixture(dir.path());
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();
    let mut requests = shell.mount_components().unwrap();
    shell.drain_requests(&mut requests).unwrap();

    let manifest = dir.path().join("modules/second/module.json");
    let mut module: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    module["mesh"]["uses"] = serde_json::json!({"capabilities":["locale.read"]});
    fs::write(manifest, module.to_string()).unwrap();
    let graph = dir.path().join("module.json");
    let mut root: serde_json::Value = serde_json::from_slice(&fs::read(&graph).unwrap()).unwrap();
    for approved in [false, true] {
        if approved {
            root["mesh"]["capabilityApprovals"] = serde_json::json!({"@test/second":["locale.read"]});
            fs::write(&graph, root.to_string()).unwrap();
        }
        let mut requests = shell.apply_switch_profile("second");
        let deadline = Instant::now() + Duration::from_secs(10);
        while shell.profile_transition_pending() {
            shell.drain_requests(&mut requests).unwrap();
            requests.extend(shell.poll_pending_resource_preparation());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        shell.drain_requests(&mut requests).unwrap();
        let expected = if approved { "second" } else { "first" };
        assert_eq!(shell.active_profile_id.as_deref(), Some(expected));
        assert!(shell.components.iter().any(|runtime| {
            runtime.surface_id == format!("@test/{expected}#default")
        }));
    }
    assert!(shell.effective_capabilities["@test/second"]
        .granted_ids()
        .any(|id| id == "locale.read"));
}

/// Runs loop turns of a shell with its message channel until `done`.
fn pump_live_switch(
    shell: &mut Shell,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::shell::ShellMessage>,
    done: impl Fn(&Shell) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut requests = VecDeque::new();
    while !done(shell) {
        if let Ok(message) = rx.try_recv() {
            shell.handle_shell_message(&mut requests, message).unwrap();
        }
        requests.extend(shell.commit_profile_switch_when_ready());
        requests.extend(shell.poll_pending_resource_preparation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline, "the live switch did not progress");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn live_composition_shell(
    dir: &Path,
) -> (
    Shell,
    tokio::sync::mpsc::UnboundedReceiver<crate::shell::ShellMessage>,
) {
    let mut shell = mounted_composition_shell(dir);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    (shell, rx)
}

fn stored_pointer(dir: &Path) -> String {
    fs::read_to_string(dir.join("active-profile")).unwrap().trim().to_owned()
}

#[test]
fn a_live_switch_reads_its_candidate_and_saves_its_pointer_on_workers() {
    use super::super::types::IpcProfileSwitchResponse;
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let (mut shell, mut rx) = live_composition_shell(dir.path());

    let (first, mut superseded) = tokio::sync::oneshot::channel();
    assert!(shell.apply_switch_profile_with_ack("second", Some(first)).is_empty());
    assert!(shell.pending_profile_load.is_some(), "the read is in flight");
    assert!(shell.pending_resource_preparation.is_none());
    let (second, mut outcome) = tokio::sync::oneshot::channel();
    shell.apply_switch_profile_with_ack("second", Some(second));
    assert!(matches!(
        superseded.try_recv().unwrap(),
        IpcProfileSwitchResponse::Superseded { .. }
    ));

    pump_live_switch(&mut shell, &mut rx, |shell| shell.pending_profile_write.is_some());
    assert!(shell.pending_profile_switch.is_some());
    assert!(shell.durable_write_pending(), "settings writes wait for the pointer");
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
    assert!(outcome.try_recv().is_err());

    pump_live_switch(&mut shell, &mut rx, |shell| !shell.profile_transition_pending());
    assert!(matches!(
        outcome.try_recv().unwrap(),
        IpcProfileSwitchResponse::Committed { .. }
    ));
    assert_eq!(shell.active_profile_id.as_deref(), Some("second"));
    assert_eq!(stored_pointer(dir.path()), "second");
}

#[test]
fn a_switch_aborted_while_its_pointer_is_written_restores_the_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let (mut shell, mut rx) = live_composition_shell(dir.path());

    shell.apply_switch_profile("second");
    pump_live_switch(&mut shell, &mut rx, |shell| shell.pending_profile_write.is_some());
    shell.abort_profile_transition("a candidate provider failed".into());
    assert!(!shell.profile_transition_pending());
    assert!(shell.profile_switch_must_wait(), "the write still owns the pointer");
    pump_live_switch(&mut shell, &mut rx, |shell| shell.pending_profile_write.is_none());

    assert_eq!(stored_pointer(dir.path()), "first");
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
}

#[test]
fn a_live_switch_yields_to_a_pointer_written_while_it_was_prepared() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let (mut shell, mut rx) = live_composition_shell(dir.path());
    fs::copy(
        dir.path().join("profiles/second.json"),
        dir.path().join("profiles/third.json"),
    )
    .unwrap();

    shell.apply_switch_profile("second");
    fs::write(dir.path().join("active-profile"), "third\n").unwrap();
    pump_live_switch(&mut shell, &mut rx, |shell| !shell.profile_transition_pending());

    assert_eq!(stored_pointer(dir.path()), "third");
    assert_eq!(shell.active_profile_id.as_deref(), Some("first"));
    assert!(shell.pending_graph_reconciliation);
}

#[test]
fn a_settings_write_that_lands_during_a_switch_survives_it() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let (mut shell, mut rx) = live_composition_shell(dir.path());

    shell.apply_switch_profile("second");
    pump_live_switch(&mut shell, &mut rx, |shell| {
        shell.pending_resource_preparation.is_some()
    });
    fs::write(
        dir.path().join("settings.json"),
        r#"{"revision":7,"shell":{"fonts":{"base_size":19}}}"#,
    )
    .unwrap();
    shell.next_shell_settings_reload_check = Instant::now();
    let mut requests = shell.reload_locale_if_settings_changed().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.settings.fonts.base_size, Some(19));

    pump_live_switch(&mut shell, &mut rx, |shell| !shell.profile_transition_pending());
    assert_eq!(shell.active_profile_id.as_deref(), Some("second"));
    let mut requests = shell.reload_locale_if_settings_changed().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.settings.fonts.base_size, Some(19));
    assert_eq!(shell.settings.fonts.ui_family.as_deref(), Some("second"));
}

fn run_edit(shell: &mut Shell, action: &str, edits: serde_json::Value) {
    let payload = serde_json::json!({
        "action": action, "profile_id":"first", "edits": edits,
        "expected_generation": shell.latest_service_state["mesh.composition"].state["generation"],
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let mut requests = shell.start_composition_edit(&payload, None).unwrap();
    if matches!(action, "preview" | "cancel") {
        assert!(shell.pending_profile_write.is_none());
    } else {
        assert!(shell.pending_profile_write.is_some());
        let message = rx.blocking_recv().unwrap();
        shell.handle_shell_message(&mut requests, message).unwrap();
    }
    shell.drain_requests(&mut requests).unwrap();
    pump_live_switch(shell, &mut rx, |shell| !shell.profile_transition_pending());
    shell.file_watcher_tx = None;
    let mut handoff = shell.finish_profile_handoff();
    shell.drain_requests(&mut handoff).unwrap();
}

#[test]
fn composition_preview_survives_shared_settings_but_yields_to_external_profile_changes() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let shared = dir.path().join("settings.json");
    let profile = dir.path().join("profiles/first.json");
    let original = fs::read(&profile).unwrap();
    let css = "@test/first::part(frame) { opacity: 0.6; }";
    let edits = json!([{"op":"stylesheet","css":css}]);
    let changed = |shell: &mut Shell, path: &Path| {
        let mut requests = VecDeque::new();
        shell
            .handle_shell_message(
                &mut requests,
                super::types::ShellMessage::FilesystemChanged {
                    generation: shell.file_watch_set.generation,
                    paths: Some(vec![path.to_owned()]),
                },
            )
            .unwrap();
        shell.drain_requests(&mut requests).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while shell.profile_transition_pending() || shell.pending_graph_reconciliation {
            requests.extend(shell.poll_pending_resource_preparation());
            requests.extend(shell.retry_pending_graph_reconciliation());
            shell.drain_requests(&mut requests).unwrap();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut handoff = shell.finish_profile_handoff();
        shell.drain_requests(&mut handoff).unwrap();
    };

    run_edit(&mut shell, "preview", edits.clone());
    assert!(shell.configured_profile_matches_authoring());
    let epoch = shell.graph_epoch;
    fs::write(&shared, r#"{"shell":{"fonts":{"base_size":19}}}"#).unwrap();
    changed(&mut shell, &shared);
    shell.settings_watch.modified_at = None;
    shell.next_shell_settings_reload_check = Instant::now();
    let mut requests = shell.reload_locale_if_settings_changed().unwrap();
    shell.drain_requests(&mut requests).unwrap();
    assert_eq!(shell.graph_epoch, epoch);
    assert_eq!(shell.settings.fonts.base_size, Some(19));
    assert_eq!(shell.settings.theme.stylesheet, css);
    assert!(shell.composition_editor.previewing());
    run_edit(&mut shell, "cancel", json!([]));
    assert_eq!(fs::read(&profile).unwrap(), original);

    run_edit(&mut shell, "preview", edits);
    let mut external: serde_json::Value = serde_json::from_slice(&original).unwrap();
    external["settings"] = json!({"shell":{"fonts":{"base_size":22}}});
    fs::write(&profile, external.to_string()).unwrap();
    assert!(!shell.configured_profile_matches_authoring());
    changed(&mut shell, &profile);
    assert!(!shell.composition_editor.previewing());
    assert_eq!(shell.settings.fonts.base_size, Some(22));
    assert!(shell.settings.theme.stylesheet.is_empty());
    assert!(shell.configured_profile_matches_authoring());
}

#[test]
fn composition_edit_previews_cancel_confirm_and_replay_across_mounts() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let path = dir.path().join("profiles/first.json");
    let before = fs::read(&path).unwrap();
    let generation = shell.latest_service_state["mesh.composition"].state["generation"].clone();
    let copy = json!({"op":"duplicate","source":"@test/first#default","instance":"@test/first#copy"});
    let mounted = |shell: &Shell| shell.components.iter().any(|c| c.surface_id == "@test/first#copy");
    for invalid in [
        json!({"op":"prop","instance":"@test/first#copy","name":"private","value":2}),
        json!({"op":"stylesheet","css":"* { broken"}),
    ] {
        let request = json!({"profile_id":"first","action":"apply","edits":[copy,invalid],"expected_generation":generation});
        assert!(shell.start_composition_edit(&request, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!mounted(&shell));
    }
    let css = "@test/first::part(frame) { opacity: 0.6; }";
    run_edit(&mut shell, "preview", json!([copy,{"op":"stylesheet","css":css,"append":true}]));
    assert!(mounted(&shell));
    assert_eq!(shell.settings_store.shell().theme.stylesheet.trim(), css);
    assert_eq!(shell.latest_service_state["mesh.composition"].state["previewing"], true);
    assert_eq!(fs::read(&path).unwrap(), before);
    run_edit(&mut shell, "cancel", json!([]));
    assert!(shell.settings_store.shell().theme.stylesheet.is_empty());
    assert!(!mounted(&shell));
    assert_eq!(fs::read(&path).unwrap(), before);
    run_edit(&mut shell, "preview", json!([copy]));
    run_edit(&mut shell, "confirm", json!([]));
    assert!(mounted(&shell));
    assert_ne!(fs::read(&path).unwrap(), before);
    assert_eq!(shell.latest_service_state["mesh.composition"].state["can_undo"], true);
    let stale = json!({"profile_id":"first","action":"undo","expected_generation":generation});
    assert!(shell.start_composition_edit(&stale, None).is_err());
    run_edit(&mut shell, "undo", json!([]));
    assert!(!mounted(&shell));
    assert_eq!(shell.latest_service_state["mesh.composition"].state["can_redo"], true);
    run_edit(&mut shell, "redo", json!([]));
    assert!(mounted(&shell));
    run_edit(&mut shell, "apply", json!([{
        "op":"replace","source":"@test/first#copy","instance":"@test/second#extra"
    }]));
    assert!(!mounted(&shell));
    assert!(shell.components.iter().any(|c| c.surface_id == "@test/second#extra"));
}

#[test]
fn root_edits_are_atomic_and_revision_checked() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let path = dir.path().join("profiles/first.json");
    let before = fs::read(&path).unwrap();
    let generation = shell.latest_service_state["mesh.composition"].state["generation"]
        .as_str()
        .unwrap()
        .to_string();
    let mount = serde_json::json!({"instance":"@test/second#extra","anchor":"left","active":true});
    for invalid in [
        mount.clone(),
        serde_json::json!({"instance":"@test/theme#oops","active":true}),
        serde_json::json!({"instance":"@test/first#bad","active":true,"anchor":"outside"}),
        serde_json::json!({"instance":"@test/first#bad","active":true,"grants":["exec"]}),
    ] {
        assert!(
            shell
                .apply_root_edits("first", serde_json::json!([mount, invalid]), &generation)
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    let changes = serde_json::json!([mount,{"instance":"@test/first#default","active":false}]);
    let mut requests = shell
        .apply_root_edits("first", changes.clone(), &generation)
        .unwrap();
    shell.drain_requests(&mut requests).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.profile_transition_pending() {
        requests.extend(shell.poll_pending_resource_preparation());
        shell.drain_requests(&mut requests).unwrap();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut handoff = shell.finish_profile_handoff();
    shell.drain_requests(&mut handoff).unwrap();
    assert!(
        shell
            .components
            .iter()
            .any(|c| c.surface_id == "@test/second#extra")
    );
    let profile = &shell.latest_service_state["mesh.packages"].state["profile_details"]["first"];
    assert_eq!(profile["roots"].as_array().unwrap().len(), 1);
    assert_eq!(profile["roots"][0]["anchor"], "left");
    assert!(
        shell
            .apply_root_edits("first", changes, &generation)
            .unwrap_err()
            .to_string()
            .contains("generation_conflict")
    );
}

#[test]
fn profile_details_follow_shared_module_and_instance_placement() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let path = dir.path().join("settings.json");
    for (owner, edge) in [("@test/second", "bottom"), ("@test/second#default", "left")] {
        fs::write(&path, serde_json::json!({
            (owner): {"surface": {"anchor": edge}}
        }).to_string()).unwrap();
        shell.sync_packages_service_state().unwrap();
        let details = &shell.latest_service_state["mesh.packages"].state["profile_details"];
        assert_eq!(details["second"]["roots"][0]["anchor"], edge, "{details}");
        assert_eq!(details["second"]["roots"][0]["designed_anchor"], "top");
    }
}

#[test]
fn live_package_worker_reports_a_local_registry_refusal_without_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let registry = dir.path().join("index.json");
    fs::write(&registry, r#"{"schemaVersion":1,"packages":{}}"#).unwrap();
    let _registry = EnvGuard::set("MESH_REGISTRY", &registry);
    let path = dir.path().join("module.json");
    let before = fs::read(&path).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let mut requests = shell
        .apply_install_module("@test/missing@^1", None, true, false, false, None)
        .unwrap();
    assert!(shell.pending_profile_write.is_some());
    let message = rx.blocking_recv().unwrap();
    let crate::shell::ShellMessage::ProfileWriteFinished { result: Err(error), .. } = &message else {
        panic!("missing registry entry must be refused");
    };
    assert!(error.contains("not in the registry"), "{error}");
    shell.handle_shell_message(&mut requests, message).unwrap();
    assert!(shell.pending_profile_write.is_none());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn live_package_worker_publishes_only_on_completion_and_can_remove_again() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    assert!(
        shell
            .apply_install_module("@invalid", None, true, false, false, None)
            .is_err()
    );
    assert!(shell.pending_profile_write.is_none());
    let source = tempfile::tempdir().unwrap();
    fs::write(
        source.path().join("module.json"),
        serde_json::json!({
            "name":"@test/extra","version":"1.0.0",
            "mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        source.path().join("main.mesh"),
        "<template><box/></template>",
    )
    .unwrap();
    for installing in [true, false] {
        let mut requests = if installing {
            shell.apply_install_module(source.path().to_str().unwrap(), None, true, false, false, None)
        } else {
            shell.apply_uninstall_module("@test/extra", false)
        }
        .unwrap();
        assert!(shell.pending_profile_write.is_some());
        assert_eq!(
            shell
                .installed_module_graph
                .as_ref()
                .unwrap()
                .module("@test/extra")
                .is_some(),
            !installing
        );
        assert!(shell.apply_uninstall_module("@test/extra", false).is_err());
        let message = rx.blocking_recv().unwrap();
        if let crate::shell::ShellMessage::ProfileWriteFinished {
            result: Err(error), ..
        } = &message
        {
            panic!("{error}");
        }
        shell.handle_shell_message(&mut requests, message).unwrap();
        shell.drain_requests(&mut requests).unwrap();
        assert!(shell.pending_profile_write.is_none());
        assert_eq!(
            shell
                .installed_module_graph
                .as_ref()
                .unwrap()
                .module("@test/extra")
                .is_some(),
            installing
        );
    }
}

#[test]
fn live_package_preview_rejects_stale_approval_and_cancellation_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mounted_composition_shell(dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    shell.file_watcher_tx = Some(tx);
    let source = tempfile::tempdir().unwrap();
    let path = source.path().to_str().unwrap();
    let root = dir.path().join("module.json");
    let before = fs::read(&root).unwrap();
    fs::write(source.path().join("module.json"), r#"{"name":"@test/extra","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#).unwrap();
    let response = shell.query_packages("plan_install", &serde_json::json!({"source":path}), 50);
    assert_eq!(response["queued"], true);
    let preview = rx.blocking_recv().unwrap();
    let crate::shell::ShellMessage::PackageQueryFinished { result: Ok(plan), .. } = &preview else {
        panic!("preview failed: {preview:?}");
    };
    assert_eq!(plan["steps"][0]["module_id"], "@test/extra");
    let review_id = plan["review_id"].as_str().unwrap().to_string();
    let mut requests = Default::default();
    shell.handle_shell_message(&mut requests, preview).unwrap();
    assert_eq!(fs::read(&root).unwrap(), before);
    fs::write(source.path().join("changed"),"new source").unwrap();
    let mut requests = shell.apply_install_module(path,None,true,false,false,Some(review_id)).unwrap();
    let stale = rx.blocking_recv().unwrap();
    assert!(matches!(&stale, crate::shell::ShellMessage::ProfileWriteFinished { result: Err(error), .. } if error.contains("plan changed")));
    shell.handle_shell_message(&mut requests, stale).unwrap();
    assert_eq!(fs::read(&root).unwrap(), before);

    let mut requests = shell.apply_install_module(path,None,true,false,false,None).unwrap();
    shell.pending_profile_write.as_mut().unwrap().call_ids.push(51);
    let completed = rx.blocking_recv().unwrap();
    assert!(matches!(&completed, crate::shell::ShellMessage::ProfileWriteFinished { result: Ok(_), .. }));
    shell.cancel_package_job(51);
    shell.handle_shell_message(&mut requests, completed).unwrap();
    assert_eq!(fs::read(&root).unwrap(), before);
    assert!(shell.installed_module_graph.as_ref().unwrap().module("@test/extra").is_none());
}

use super::*;
use mesh_core_frontend_shell_adapter::ComponentContext;
use crate::component::FrontendSurfaceComponent;
use crate::component::catalog::{
    FrontendCatalogEntry, ResolvedExtensionPointContribution, contribution_entry_key,
    extension_point_key,
};
use mesh_core_capability::CapabilitySet;
use mesh_core_component::parse_component;
use mesh_core_diagnostics::Diagnostics;
use mesh_core_elements::Prop;
use mesh_core_elements::style::Display;
use mesh_core_frontend::{
    CompiledFrontendModule, compile_frontend_entrypoint, compile_frontend_module,
};
use mesh_core_locale::LocaleEngine;
use mesh_core_module::manifest::{
    CapabilitiesSection, CompatibilitySection, DependenciesSection, EntrypointsSection,
};
use mesh_core_module::{ExportsSection, Manifest, ModuleSection, ModuleType};
use mesh_core_scripting::ScriptContext;
use mesh_core_service::contract::ContractStateField;
use mesh_core_service::{
    ContractCapabilities, InterfaceArgument, InterfaceCatalog, InterfaceContract, InterfaceEvent,
    InterfaceMethod, InterfaceProvider, parse_contract_version,
};
use mesh_core_theme::{Theme, default_theme};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub fn service_request_parts(
    request: &CoreRequest,
) -> Option<(&str, &str, &serde_json::Value)> {
    match request {
        CoreRequest::ServiceCall {
            interface,
            command,
            payload,
            ..
        } => Some((interface, command, payload)),
        _ => None,
    }
}

/// A settings store with no user overrides — the state of a fresh install.
///
/// Tests that need overrides build their own store with
/// [`test_settings_store_with`] rather than writing files into a module
/// directory, which no longer carries user settings.
pub fn test_settings_store() -> Arc<mesh_core_config::SettingsStore> {
    Arc::new(mesh_core_config::SettingsStore::default())
}

/// A settings store holding one namespace's overrides.
pub fn test_settings_store_with(
    namespace: &str,
    overrides: serde_json::Value,
) -> Arc<mesh_core_config::SettingsStore> {
    let mut store = mesh_core_config::SettingsStore::default();
    store.set_namespace(namespace, overrides);
    Arc::new(store)
}

pub fn audio_network_catalog() -> InterfaceCatalog {
    let mut catalog = InterfaceCatalog::default();
    catalog.register_contract(InterfaceContract {
        interface: "mesh.audio".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: vec![
            ContractStateField {
                name: "available".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "percent".into(),
                field_type: "float".into(),
                description: None,
                default: Some(serde_json::json!(0)),
                ..Default::default()
            },
            ContractStateField {
                name: "muted".into(),
                field_type: "boolean".into(),
                description: None,
                default: Some(serde_json::json!(false)),
                ..Default::default()
            },
        ],
        methods: vec![
            InterfaceMethod {
                name: "set_volume".into(),
                args: vec![
                    InterfaceArgument {
                        name: "device_id".into(),
                        arg_type: "string".into(),
                    },
                    InterfaceArgument {
                        name: "percent".into(),
                        arg_type: "float".into(),
                    },
                ],
                returns: None,
                coalesce: false.into(),
                state_binding: Some(mesh_core_service::StateBinding {
                    field: "percent".into(),
                    from_arg: Some("percent".into()),
                    toggle: false,
                }),
            },
            InterfaceMethod {
                name: "set_muted".into(),
                args: vec![
                    InterfaceArgument {
                        name: "device_id".into(),
                        arg_type: "string".into(),
                    },
                    InterfaceArgument {
                        name: "muted".into(),
                        arg_type: "boolean".into(),
                    },
                ],
                returns: None,
                coalesce: true.into(),
                state_binding: Some(mesh_core_service::StateBinding {
                    field: "muted".into(),
                    from_arg: Some("muted".into()),
                    toggle: false,
                }),
            },
            InterfaceMethod {
                name: "volume_up".into(),
                args: Vec::new(),
                returns: None,
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "volume_down".into(),
                args: Vec::new(),
                returns: None,
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "toggle_mute".into(),
                args: Vec::new(),
                returns: None,
                coalesce: false.into(),
                state_binding: None,
            },
        ],
        events: vec![InterfaceEvent {
            name: "VolumeChanged".into(),
            payload: vec![
                InterfaceArgument {
                    name: "device_id".into(),
                    arg_type: "string".into(),
                },
                InterfaceArgument {
                    name: "level".into(),
                    arg_type: "float".into(),
                },
            ],
        }],
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.audio".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/audio-interface".into()),
        provider_module: "@mesh/pipewire-audio".into(),
        backend_name: "PipeWire".into(),
        priority: 100,
    });
    catalog.register_contract(InterfaceContract {
        interface: "mesh.network".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: Vec::new(),
        methods: vec![
            InterfaceMethod {
                name: "set_wifi_enabled".into(),
                args: vec![InterfaceArgument {
                    name: "enabled".into(),
                    arg_type: "boolean".into(),
                }],
                returns: None,
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "connect".into(),
                args: vec![InterfaceArgument {
                    name: "connection_id".into(),
                    arg_type: "string".into(),
                }],
                returns: None,
                coalesce: false.into(),
                state_binding: None,
            },
        ],
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.network".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/network-interface".into()),
        provider_module: "@mesh/networkmanager-network".into(),
        backend_name: "NetworkManager".into(),
        priority: 100,
    });
    catalog.register_contract(InterfaceContract {
        interface: "mesh.theme".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: [
            ("current", "string"),
            ("theme_id", "string"),
            ("mode", "string?"),
            ("modes", "object[]"),
            ("color_scheme", "string?"),
            ("contrast", "string?"),
            ("tokens", "object?"),
            ("provenance", "object?"),
            ("revision", "string?"),
            ("is_dark", "boolean"),
            ("themes", "object[]"),
            ("scope", "string"),
            ("can_pin", "boolean"),
            ("binding", "string?"),
            ("available", "string[]"),
            ("system_resources", "object"),
        ]
        .into_iter()
        .map(|(name, field_type)| ContractStateField {
            name: name.into(),
            field_type: field_type.into(),
            description: None,
            ..Default::default()
        })
        .collect(),
        methods: vec![
            InterfaceMethod {
                name: "list_font_families".into(),
                args: vec![
                    InterfaceArgument {
                        name: "offset".into(),
                        arg_type: "int?".into(),
                    },
                    InterfaceArgument {
                        name: "limit".into(),
                        arg_type: "int?".into(),
                    },
                ],
                returns: Some("Result".into()),
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "set_theme".into(),
                args: vec![
                    InterfaceArgument {
                        name: "theme_id".into(),
                        arg_type: "string".into(),
                    },
                    InterfaceArgument {
                        name: "scope".into(),
                        arg_type: "string?".into(),
                    },
                ],
                returns: Some("Result".into()),
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "set_mode".into(),
                args: vec![InterfaceArgument {
                    name: "mode".into(),
                    arg_type: "string".into(),
                }],
                returns: Some("Result".into()),
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "set_icon_theme".into(),
                args: vec![InterfaceArgument {
                    name: "theme_id".into(),
                    arg_type: "string".into(),
                }],
                returns: Some("Result".into()),
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "set_sound_theme".into(),
                args: vec![InterfaceArgument {
                    name: "theme_id".into(),
                    arg_type: "string".into(),
                }],
                returns: Some("Result".into()),
                coalesce: false.into(),
                state_binding: None,
            },
            InterfaceMethod {
                name: "set_font_family".into(),
                args: vec![InterfaceArgument {
                    name: "family".into(),
                    arg_type: "string".into(),
                }],
                returns: Some("Result".into()),
                coalesce: false.into(),
                state_binding: None,
            },
        ],
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.theme".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/theme-interface".into()),
        provider_module: "@mesh/shell-theme".into(),
        backend_name: "Shell Theme".into(),
        priority: 100,
    });
    catalog
}

pub fn event_only_audio_network_catalog() -> InterfaceCatalog {
    let mut catalog = InterfaceCatalog::default();
    catalog.register_contract(InterfaceContract {
        interface: "mesh.audio".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: vec![ContractStateField {
            name: "percent".into(),
            field_type: "float".into(),
            description: None,
            ..Default::default()
        }],
        methods: Vec::new(),
        events: vec![InterfaceEvent {
            name: "VolumeChanged".into(),
            payload: vec![InterfaceArgument {
                name: "level".into(),
                arg_type: "float".into(),
            }],
        }],
        types: HashMap::new(),
        capabilities: ContractCapabilities {
            events: HashMap::from([("VolumeChanged".into(), vec!["service.audio.events".into()])]),
            ..ContractCapabilities::default()
        },
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.audio".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/audio-interface".into()),
        provider_module: "@mesh/pipewire-audio".into(),
        backend_name: "PipeWire".into(),
        priority: 100,
    });
    catalog
}

pub fn audio_network_power_catalog() -> InterfaceCatalog {
    let mut catalog = audio_network_catalog();
    catalog.register_contract(InterfaceContract {
        interface: "mesh.power".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: Vec::new(),
        methods: Vec::new(),
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.power".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/power-interface".into()),
        provider_module: "@mesh/upower-power".into(),
        backend_name: "UPower".into(),
        priority: 100,
    });
    catalog
}

/// Catalog covering every interface the shipped navigation-bar children
/// `require(...)`: audio, network, theme, power, plus brightness, hyprland, and
/// media. Without these the brightness/now-playing/etc. child components fail to
/// resolve their interface and render wide error text, overflowing the bar so
/// the right-cluster buttons land off-surface and become un-hit-testable.
pub fn navigation_bar_catalog() -> InterfaceCatalog {
    let mut catalog = navigation_bar_catalog_without_wm();
    catalog
        .try_register_contract(shipped_contract("wm"))
        .expect("shipped mesh.wm contract should register");
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.wm".into(),
        version: Some("1.1".into()),
        base_module: Some("@mesh/wm-interface".into()),
        provider_module: "@mesh/hyprland-wm".into(),
        backend_name: "Hyprland".into(),
        priority: 100,
    });
    catalog
}

/// The navigation services with no window manager, so the start slot's
/// `mesh.wm` components cannot be created.
pub fn navigation_bar_catalog_without_wm() -> InterfaceCatalog {
    let mut catalog = audio_network_power_catalog();
    catalog.register_contract(shipped_contract("audio-devices"));
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.audio-devices".into(),
        version: Some("1.2".into()),
        base_module: Some("@mesh/audio-devices-interface".into()),
        provider_module: "@mesh/wpctl-audio-devices".into(),
        backend_name: "PipeWire".into(),
        priority: 100,
    });
    for (interface, base_module, provider_module, backend_name) in [
        (
            "mesh.brightness",
            "@mesh/brightness-interface",
            "@mesh/backlight-brightness",
            "Backlight",
        ),
        (
            "mesh.hyprland",
            "@mesh/hyprland-interface",
            "@mesh/hyprland-wm",
            "Hyprland",
        ),
        (
            "mesh.media",
            "@mesh/media-interface",
            "@mesh/mpris-media",
            "MPRIS",
        ),
    ] {
        let (state_fields, methods) = if interface == "mesh.brightness" {
            (
                vec![ContractStateField {
                    name: "level".into(),
                    field_type: "float".into(),
                    description: None,
                    ..Default::default()
                }],
                vec![
                    InterfaceMethod {
                        name: "set".into(),
                        args: vec![InterfaceArgument {
                            name: "level".into(),
                            arg_type: "float".into(),
                        }],
                        returns: None,
                        coalesce: true.into(),
                        state_binding: Some(mesh_core_service::StateBinding {
                            field: "level".into(),
                            from_arg: Some("level".into()),
                            toggle: false,
                        }),
                    },
                    InterfaceMethod {
                        name: "increase".into(),
                        args: vec![InterfaceArgument {
                            name: "amount".into(),
                            arg_type: "float".into(),
                        }],
                        returns: None,
                        coalesce: false.into(),
                        state_binding: None,
                    },
                    InterfaceMethod {
                        name: "decrease".into(),
                        args: vec![InterfaceArgument {
                            name: "amount".into(),
                            arg_type: "float".into(),
                        }],
                        returns: None,
                        coalesce: false.into(),
                        state_binding: None,
                    },
                ],
            )
        } else {
            (Vec::new(), Vec::new())
        };
        catalog
            .try_register_contract(InterfaceContract {
                interface: interface.into(),
                version: parse_contract_version("1.0").unwrap(),
                state_fields,
                methods,
                events: Vec::new(),
                types: HashMap::new(),
                capabilities: ContractCapabilities::default(),
            })
            .unwrap_or_else(|error| {
                panic!("invalid navigation interface contract {interface}: {error}")
            });
        catalog.register_provider(InterfaceProvider {
            interface: interface.into(),
            version: Some("1.0".into()),
            base_module: Some(base_module.into()),
            provider_module: provider_module.into(),
            backend_name: backend_name.into(),
            priority: 100,
        });
    }
    catalog
}

fn shipped_contract(directory: &str) -> InterfaceContract {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/interfaces")
        .join(directory)
        .join("module.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let declaration = &manifest["mesh"]["interface"];
    mesh_core_service::parse_interface_contract(
        declaration["name"].as_str().unwrap(),
        declaration["version"].as_str().unwrap(),
        &declaration["contract"],
    )
    .expect("shipped interface contract should parse")
}

pub fn debug_catalog() -> InterfaceCatalog {
    let mut catalog = InterfaceCatalog::default();
    catalog.register_contract(InterfaceContract {
        interface: "mesh.debug".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: vec![
            ContractStateField {
                name: "inspected_element".into(),
                field_type: "object".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "element_picker_enabled".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "overlay_enabled".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "layout_bounds_enabled".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "profiling_enabled".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "profiling_session_id".into(),
                field_type: "int".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "modules".into(),
                field_type: "any[]".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "module_graph".into(),
                field_type: "any[]".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "interfaces".into(),
                field_type: "any[]".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "backend_runtimes".into(),
                field_type: "any[]".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "active_surfaces".into(),
                field_type: "any[]".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "benchmarks".into(),
                field_type: "object".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "profiling".into(),
                field_type: "object".into(),
                description: None,
                ..Default::default()
            },
        ],
        methods: vec![
            ("toggle_overlay", Vec::new()),
            ("toggle_layout_bounds", Vec::new()),
            ("toggle_element_picker", Vec::new()),
            ("open_source", vec![("path", "string"), ("line", "int?")]),
            ("toggle_profiling", Vec::new()),
            ("run_benchmark", vec![("scenario_id", "string")]),
        ]
        .into_iter()
        .map(|(name, args)| InterfaceMethod {
            name: name.into(),
            args: args
                .into_iter()
                .map(|(name, arg_type)| InterfaceArgument {
                    name: name.into(),
                    arg_type: arg_type.into(),
                })
                .collect(),
            returns: Some("Result".into()),
            coalesce: false.into(),
            state_binding: None,
        })
        .collect(),
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.debug".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/debug".into()),
        provider_module: "@mesh/core-debug".into(),
        backend_name: "Shell".into(),
        priority: 100,
    });
    catalog
}

pub fn make_audio_ctx() -> ScriptContext {
    let caps = CapabilitySet::from_ids(["service.audio.read", "service.audio.control"]);
    let mut ctx = ScriptContext::new("@mesh/panel", caps).unwrap();
    ctx.set_interface_catalog(audio_network_catalog());
    ctx
}

pub fn make_network_ctx() -> ScriptContext {
    let caps = CapabilitySet::from_ids([
        "shell.surface",
        "service.network.read",
        "service.network.control",
    ]);
    let mut ctx = ScriptContext::new("@mesh/quick-settings", caps).unwrap();
    ctx.set_interface_catalog(audio_network_catalog());
    ctx
}

pub fn shipped_component_script(source: &str) -> String {
    parse_component(source)
        .unwrap()
        .script
        .expect("shipped component should contain a script block")
        .source
}

pub fn assert_no_legacy_service_callbacks(source_name: &str, source: &str) {
    for forbidden in ["mesh.service.bind", "mesh.service.on", ".on_change("] {
        assert!(
            !source.contains(forbidden),
            "{source_name} must not teach or use legacy service callback API {forbidden}"
        );
    }
}

pub fn minimal_test_manifest(id: &str) -> Manifest {
    Manifest {
        package: ModuleSection {
            id: id.to_string(),
            name: None,
            version: "0.1.0".into(),
            module_type: ModuleType::Surface,
            api_version: "0.1".into(),
            license: None,
            description: None,
            authors: Vec::new(),
            repository: None,
        },
        compatibility: CompatibilitySection::default(),
        dependencies: DependenciesSection::default(),
        capabilities: CapabilitiesSection::default(),
        entrypoints: EntrypointsSection {
            main: Some("src/main.mesh".into()),
        },
        accessibility: None,
        keybinds: mesh_core_module::KeybindsSection::default(),
        actions: Default::default(),
        i18n: None,
        theme: None,
        service: None,
        provides: Vec::new(),
        interface: None,
        interfaces: Vec::new(),
        extensions: Vec::new(),
        exports: ExportsSection::default(),
        hosted_extension_points: HashMap::new(),
        extension_point_contributions: HashMap::new(),
        assets: None,
        icons: None,
        icon_pack: None,
        icon_requirements: mesh_core_module::IconRequirementsSection::default(),
        translations: HashMap::new(),
        surface_layout: None,
    }
}

/// Declare `id` in the component's manifest as an action that calls `handler`.
pub fn declare_action(component: &mut FrontendSurfaceComponent, id: &str, handler: &str) {
    component.compiled.manifest.actions.insert(
        id.into(),
        mesh_core_module::ActionContribution {
            label: mesh_core_module::LocalizedText::Literal(id.into()),
            description: None,
            handler: handler.into(),
            args: Vec::new(),
            focus: true,
        },
    );
}

pub fn test_frontend_component(source: &str) -> FrontendSurfaceComponent {
    test_frontend_component_with_catalog(source, InterfaceCatalog::default(), &[])
}

/// Surface with locally imported `.mesh` children, so tests can exercise child
/// runtimes that are only instantiated once the template renders them.
pub fn test_frontend_component_with_local_components(
    source: &str,
    local_components: &[(&str, &str)],
    interface_catalog: InterfaceCatalog,
    required_capabilities: &[&str],
) -> FrontendSurfaceComponent {
    let mut manifest = minimal_test_manifest("@test/reactive-surface");
    manifest.capabilities.required = required_capabilities
        .iter()
        .map(|capability| (*capability).to_string())
        .collect();
    let compiled = CompiledFrontendModule {
        manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(source).unwrap().into(),
        public_props: Default::default(),
        local_components: local_components
            .iter()
            .map(|(name, source)| ((*name).to_string(), parse_component(source).unwrap().into()))
            .collect(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    // The catalog points back at this surface so local PascalCase components
    // resolve during render.
    let catalog = FrontendCatalog {
        modules: HashMap::from([(
            "@test/reactive-surface".to_string(),
            FrontendCatalogEntry {
                module_dir: PathBuf::from("."),
                compiled: compiled.clone().into(),
            },
        )]),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        PathBuf::from("."),
        catalog,
        interface_catalog,
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: "@test/reactive-surface".into(),
            surface_id: "@test/reactive-surface".into(),
            diagnostics: Diagnostics::new("@test/reactive-surface"),
        })
        .unwrap();
    component.visible = true;
    component
}

pub fn test_frontend_component_with_manifest(
    source: &str,
    manifest: Manifest,
) -> FrontendSurfaceComponent {
    let component_id = manifest.package.id.clone();
    let compiled = CompiledFrontendModule {
        manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(source).unwrap().into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::new(),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        PathBuf::from("."),
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: component_id.clone(),
            surface_id: component_id.clone(),
            diagnostics: Diagnostics::new(component_id),
        })
        .unwrap();
    component.visible = true;
    component
}

pub fn buffer_pixel(buffer: &PixelBuffer, x: u32, y: u32) -> [u8; 4] {
    let offset = (y * buffer.stride() + x * 4) as usize;
    [
        buffer.data()[offset],
        buffer.data()[offset + 1],
        buffer.data()[offset + 2],
        buffer.data()[offset + 3],
    ]
}

pub fn themed_primary(id: &str, primary_hex: &str) -> Theme {
    let mut theme = default_theme();
    theme.id = id.to_string();
    theme.name = id.to_string();
    theme.tokens_mut().insert(
        "color.primary".into(),
        mesh_core_theme::TokenValue::String(primary_hex.to_string()),
    );
    theme
}

/// A mode of the shipped `material` theme, loaded from its stylesheet.
pub fn shipped_default_theme_mode(mode: &str) -> Theme {
    let theme_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .join("modules/themes/material");
    let source = mesh_core_theme::ThemeSourceHandle::new(theme_root, format!("{mode}.css"))
        .unwrap_or_else(|err| panic!("failed to describe default theme mode {mode}: {err}"));
    mesh_core_theme::load_theme_from_source(&source, "material", "Material")
        .unwrap_or_else(|err| panic!("failed to load default theme mode {mode}: {err}"))
}

/// A shipped theme pack's mode, named by its stylesheet, composed over the
/// themes it extends as the shell's theme catalog loads it.
pub fn shipped_theme_file(local_id: &str, file: &str) -> Theme {
    let themes = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .join("modules/themes")
        .canonicalize()
        .unwrap();
    let mut descriptors = Vec::new();
    let mut wanted = None;
    for entry in std::fs::read_dir(&themes).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(raw) = std::fs::read(dir.join("module.json")) else {
            continue;
        };
        let manifest: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let module = manifest["name"].as_str().unwrap();
        for pack in manifest["mesh"]["contributes"]["themes"].as_array().unwrap() {
            let id = pack["id"].as_str().unwrap();
            let modes = pack["modes"].as_object().unwrap();
            if id == local_id {
                let mode = modes
                    .iter()
                    .find(|(_, path)| path.as_str() == Some(file))
                    .unwrap_or_else(|| panic!("theme {local_id} has no mode in {file}"));
                wanted = Some((format!("{module}:{id}"), mode.0.clone()));
            }
            descriptors.push(
                mesh_core_theme::ThemePackDescriptor::new(
                    format!("{module}:{id}"),
                    module,
                    id,
                    None,
                    &dir,
                    modes
                        .iter()
                        .map(|(mode, path)| (mode.clone(), path.as_str().unwrap().to_string())),
                    pack["default_mode"].as_str().map(str::to_owned),
                )
                .unwrap()
                .with_extends(pack["extends"].as_str().map(str::to_owned))
                .unwrap(),
            );
        }
    }
    let (id, mode) = wanted.unwrap_or_else(|| panic!("no shipped theme {local_id}"));
    mesh_core_theme::ThemeCatalog::from_descriptors(descriptors)
        .unwrap()
        .load_pack(&id, &mode)
        .unwrap()
}

pub fn module_material_theme(
    pack: &mesh_core_theme::Theme,
    module: &str,
) -> mesh_core_theme::Theme {
    use mesh_core_theme::{Theme, ThemeModule, ThemeModuleLayer};
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let material: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("modules/libraries/glass-material/module.json"))
            .unwrap(),
    )
    .unwrap();
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            root.join("modules/frontend")
                .join(module)
                .join("module.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let families = manifest["mesh"]["uses"]["modules"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|id| id.as_str() == "@glass/material")
        .cloned()
        .collect::<Vec<_>>();
    Theme::compose_layers(
        &default_theme(),
        pack,
        &pack.id,
        "dark",
        vec![
            ThemeModuleLayer {
                module_id: "@glass/material".into(),
                module: serde_json::from_value(material["mesh"]["theme"].clone()).unwrap(),
                families: Vec::new(),
            },
            ThemeModuleLayer {
                module_id: if module.starts_with('@') {
                    module.to_owned()
                } else {
                    mesh_core_module::manifest::load_canonical_manifest(
                        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                            .join("../../../..")
                            .join("modules/frontend")
                            .join(module),
                    )
                    .map(|m| m.manifest.package.id)
                    .unwrap_or_else(|_| format!("@mesh/{module}"))
                },
                module: ThemeModule::default(),
                families: families.clone(),
            },
        ],
        &HashMap::new(),
    )
    .unwrap()
}

pub fn test_frontend_component_with_required_icons(
    source: &str,
    required_icons: &[&str],
) -> FrontendSurfaceComponent {
    test_frontend_component_with_icon_check(source, required_icons, false)
}

/// Like [`test_frontend_component_with_required_icons`], optionally skipping
/// the declared-icon check at mount for a later
/// [`FrontendSurfaceComponent::take_deferred_declared_icon_check`].
pub fn test_frontend_component_with_icon_check(
    source: &str,
    required_icons: &[&str],
    defer_icon_check: bool,
) -> FrontendSurfaceComponent {
    let mut manifest = minimal_test_manifest("@test/reactive-surface");
    manifest.icon_requirements.required = required_icons
        .iter()
        .map(|semantic_name| (*semantic_name).to_string())
        .collect();
    let compiled = CompiledFrontendModule {
        manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(source).unwrap().into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::new(),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        PathBuf::from("."),
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    if defer_icon_check {
        component = component.with_deferred_declared_icon_diagnostics();
    }
    component
        .mount(ComponentContext {
            component_id: "@test/reactive-surface".into(),
            surface_id: "@test/reactive-surface".into(),
            diagnostics: Diagnostics::new("@test/reactive-surface"),
        })
        .unwrap();
    component.visible = true;
    component
}

pub fn test_frontend_component_with_catalog(
    source: &str,
    interface_catalog: InterfaceCatalog,
    required_capabilities: &[&str],
) -> FrontendSurfaceComponent {
    let manifest = minimal_test_manifest("@test/reactive-surface");
    let mut manifest = manifest;
    manifest.capabilities.required = required_capabilities
        .iter()
        .map(|capability| (*capability).to_string())
        .collect();
    let compiled = CompiledFrontendModule {
        manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(source).unwrap().into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::new(),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        PathBuf::from("."),
        catalog,
        interface_catalog,
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: "@test/reactive-surface".into(),
            surface_id: "@test/reactive-surface".into(),
            diagnostics: Diagnostics::new("@test/reactive-surface"),
        })
        .unwrap();
    component.visible = true;
    component
}

/// Shipped modules contributing the navigation bar's default items.
pub const NAVIGATION_WIDGET_MODULES: [&str; 10] = [
    "workspaces-widget",
    "window-title-widget",
    "clock-widget",
    "brightness-widget",
    "volume-widget",
    "theme-widget",
    "language-widget",
    "battery-widget",
    "settings-widget",
    "privacy-indicator",
];

/// Add the component modules that loaded modules require, as the shell's graph
/// does, so an import such as `@mesh/settings-kit/row` is never missing.
fn load_component_dependencies(catalog: &mut FrontendCatalog, root: &Path) {
    let dependencies = |entry: &FrontendCatalogEntry| {
        entry
            .compiled
            .manifest
            .required_module_dependencies()
            .iter()
            .map(|dependency| dependency.to_string())
            .collect::<Vec<_>>()
    };
    let mut pending: Vec<String> = catalog.modules.values().flat_map(dependencies).collect();
    while let Some(id) = pending.pop() {
        let Some(name) = id.strip_prefix("@mesh/") else {
            continue;
        };
        let dir = root.join("modules/frontend").join(name);
        if catalog.modules.contains_key(&id) || !dir.is_dir() {
            continue;
        }
        let manifest = mesh_core_module::manifest::load_canonical_manifest(&dir)
            .unwrap_or_else(|error| panic!("{id}: {error}"))
            .manifest;
        if !mesh_core_frontend::is_frontend_module(&manifest) {
            continue;
        }
        let compiled = compile_frontend_module(&manifest, &dir)
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        let entry = FrontendCatalogEntry {
            module_dir: dir,
            compiled: compiled.into(),
        };
        pending.extend(dependencies(&entry));
        catalog.modules.insert(id, entry);
    }
}

pub fn real_frontend_module_component(
    module_id: &str,
    interface_catalog: InterfaceCatalog,
) -> FrontendSurfaceComponent {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let navigation_dir = root.join("modules/frontend/navigation-bar");
    let audio_popover_dir = root.join("modules/frontend/audio-popover");
    let language_popover_dir = root.join("modules/frontend/language-popover");
    let theme_selector_dir = root.join("modules/frontend/theme-selector");
    let quick_settings_dir = root.join("modules/frontend/quick-settings");
    let debug_inspector_dir = root.join("modules/frontend/debug-inspector");
    let settings_dir = root.join("modules/frontend/settings");
    let volume_mixer_dir = root.join("modules/frontend/volume-mixer");

    let navigation_manifest = mesh_core_module::manifest::load_canonical_manifest(&navigation_dir)
        .expect("navigation manifest")
        .manifest;
    let audio_popover_manifest =
        mesh_core_module::manifest::load_canonical_manifest(&audio_popover_dir)
            .expect("audio manifest")
            .manifest;
    let language_popover_manifest =
        mesh_core_module::manifest::load_canonical_manifest(&language_popover_dir)
            .expect("language popover manifest")
            .manifest;
    let theme_selector_manifest =
        mesh_core_module::manifest::load_canonical_manifest(&theme_selector_dir)
            .expect("theme selector manifest")
            .manifest;
    let quick_settings_manifest =
        mesh_core_module::manifest::load_canonical_manifest(&quick_settings_dir)
            .expect("quick settings manifest")
            .manifest;
    let debug_inspector_manifest =
        mesh_core_module::manifest::load_canonical_manifest(&debug_inspector_dir)
            .expect("debug inspector manifest")
            .manifest;
    let settings_manifest = mesh_core_module::manifest::load_canonical_manifest(&settings_dir)
        .expect("settings manifest")
        .manifest;

    let navigation_compiled = CompiledFrontendModule {
        manifest: navigation_manifest,
        source_path: navigation_dir.join("src/main.mesh"),
        component: parse_component(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/navigation-bar/src/main.mesh"
        )))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let audio_popover_compiled = CompiledFrontendModule {
        manifest: audio_popover_manifest,
        source_path: audio_popover_dir.join("src/main.mesh"),
        component: parse_component(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/audio-popover/src/main.mesh"
        )))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let language_popover_compiled = CompiledFrontendModule {
        manifest: language_popover_manifest,
        source_path: language_popover_dir.join("src/main.mesh"),
        component: parse_component(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/language-popover/src/main.mesh"
        )))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::from([(
            "BubbleOptions".into(),
            parse_component(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../../modules/frontend/shared/components/bubble-options.mesh"
            )))
            .unwrap()
            .into(),
        )]),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let theme_selector_compiled = CompiledFrontendModule {
        manifest: theme_selector_manifest,
        source_path: theme_selector_dir.join("src/main.mesh"),
        component: parse_component(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/theme-selector/src/main.mesh"
        )))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::from([(
            "BubbleOptions".into(),
            parse_component(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../../modules/frontend/shared/components/bubble-options.mesh"
            )))
            .unwrap()
            .into(),
        )]),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let quick_settings_compiled = CompiledFrontendModule {
        manifest: quick_settings_manifest,
        source_path: quick_settings_dir.join("src/main.mesh"),
        component: parse_component(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/quick-settings/src/main.mesh"
        )))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let debug_inspector_compiled = CompiledFrontendModule {
        manifest: debug_inspector_manifest,
        source_path: debug_inspector_dir.join("src/main.mesh"),
        component: parse_component(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../modules/frontend/debug-inspector/src/main.mesh"
        )))
        .unwrap().into(),
        public_props: Default::default(),
        local_components: HashMap::from([
            (
                "ElementsView".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/elements-view.mesh"
                )))
                .unwrap().into(),
            ),
            (
                "ViewTabs".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/view-tabs.mesh"
                )))
                .unwrap().into(),
            ),
            (
                "OverviewView".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/overview-view.mesh"
                )))
                .unwrap().into(),
            ),
            (
                "ModulesView".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/modules-view.mesh"
                )))
                .unwrap().into(),
            ),
            (
                "SurfacesView".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/surfaces-view.mesh"
                )))
                .unwrap().into(),
            ),
            (
                "BackendServicesView".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/backend-services-view.mesh"
                )))
                .unwrap().into(),
            ),
            (
                "BenchmarkView".into(),
                parse_component(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../../modules/frontend/debug-inspector/src/components/benchmark-view.mesh"
                )))
                .unwrap().into(),
            ),
        ]),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let settings_compiled = compile_frontend_module(&settings_manifest, &settings_dir)
        .expect("settings module and its local pages should compile");
    let glass_controls_dir = root.join("modules/frontend/glass-controls");
    let glass_controls_manifest =
        mesh_core_module::manifest::load_canonical_manifest(&glass_controls_dir)
            .expect("glass controls manifest")
            .manifest;
    let glass_controls_compiled =
        compile_frontend_module(&glass_controls_manifest, &glass_controls_dir)
            .expect("glass controls module should compile");

    let mut catalog = FrontendCatalog {
        modules: HashMap::from([
            (
                "@mesh/navigation-bar".into(),
                FrontendCatalogEntry {
                    module_dir: navigation_dir.clone(),
                    compiled: navigation_compiled.clone().into(),
                },
            ),
            (
                "@mesh/audio-popover".into(),
                FrontendCatalogEntry {
                    module_dir: audio_popover_dir.clone(),
                    compiled: audio_popover_compiled.clone().into(),
                },
            ),
            (
                "@mesh/language-popover".into(),
                FrontendCatalogEntry {
                    module_dir: language_popover_dir.clone(),
                    compiled: language_popover_compiled.clone().into(),
                },
            ),
            (
                "@mesh/theme-selector".into(),
                FrontendCatalogEntry {
                    module_dir: theme_selector_dir.clone(),
                    compiled: theme_selector_compiled.clone().into(),
                },
            ),
            (
                "@mesh/quick-settings".into(),
                FrontendCatalogEntry {
                    module_dir: quick_settings_dir.clone(),
                    compiled: quick_settings_compiled.clone().into(),
                },
            ),
            (
                "@mesh/debug-inspector".into(),
                FrontendCatalogEntry {
                    module_dir: debug_inspector_dir.clone(),
                    compiled: debug_inspector_compiled.clone().into(),
                },
            ),
            (
                "@mesh/settings".into(),
                FrontendCatalogEntry {
                    module_dir: settings_dir.clone(),
                    compiled: settings_compiled.clone().into(),
                },
            ),
            (
                "@glass/controls".into(),
                FrontendCatalogEntry {
                    module_dir: glass_controls_dir.clone(),
                    compiled: glass_controls_compiled.clone().into(),
                },
            ),
        ]),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut navigation_items = Vec::new();
    let mut widget_locale_roots = Vec::new();
    for widget in NAVIGATION_WIDGET_MODULES {
        let widget_dir = root.join("modules/frontend").join(widget);
        let widget_id = format!("@mesh/{widget}");
        let manifest = mesh_core_module::manifest::load_canonical_manifest(&widget_dir)
            .expect("navigation widget manifest")
            .manifest;
        for contribution in manifest
            .extension_point_contributions
            .get("mesh.navigation.item")
            .into_iter()
            .flatten()
        {
            let compiled = compile_frontend_entrypoint(&manifest, &widget_dir, &contribution.entry)
                .expect("navigation item contribution should compile");
            catalog.extension_point_entries.insert(
                contribution_entry_key(&widget_id, &contribution.id),
                compiled.into(),
            );
            navigation_items.push(ResolvedExtensionPointContribution {
                source_module_id: widget_id.clone(),
                contribution_id: contribution.id.clone(),
                order: contribution.order.unwrap_or(0),
                props_fingerprint: 0,
                props: contribution.props.clone(),
            });
        }
        let compiled = compile_frontend_module(&manifest, &widget_dir)
            .expect("navigation widget module should compile");
        catalog.modules.insert(
            widget_id.clone(),
            FrontendCatalogEntry {
                module_dir: widget_dir.clone(),
                compiled: compiled.into(),
            },
        );
        if widget_dir.join("config/i18n/en.json").exists() {
            widget_locale_roots.push((widget_id, widget_dir));
        }
    }
    catalog.extension_point_contributions.insert(
        extension_point_key("@mesh/navigation-bar", "mesh.navigation.item"),
        navigation_items,
    );
    load_component_dependencies(&mut catalog, &root);

    // Build the same immutable graph-authorized catalog snapshot that the
    // shell supplies to mounted surfaces. Test fixtures do not load a module
    // graph, so these are the explicit catalog contributions for the shipped
    // modules represented by this helper.
    let mut locale = LocaleEngine::new("en");
    let mut sources = Vec::new();
    let widget_locales = widget_locale_roots
        .iter()
        .map(|(id, dir)| (id.as_str(), dir, &["en", "sk"][..]));
    for (id, dir, locales) in [
        ("@mesh/audio-popover", &audio_popover_dir, &["en", "sk"][..]),
        (
            "@mesh/language-popover",
            &language_popover_dir,
            &["en", "sk"],
        ),
        ("@mesh/settings", &settings_dir, &["en", "sk"]),
        ("@mesh/debug-inspector", &debug_inspector_dir, &["en", "sk"]),
        ("@mesh/volume-mixer", &volume_mixer_dir, &["en", "sk"]),
        ("@mesh/theme-selector", &theme_selector_dir, &["en", "sk"]),
        ("@mesh/quick-settings", &quick_settings_dir, &["en", "sk"]),
    ]
    .into_iter()
    .chain(widget_locales)
    {
        for catalog_locale in locales {
            sources.push(
                mesh_core_locale::CatalogSource::module_from_root(
                    id,
                    *catalog_locale,
                    *catalog_locale,
                    dir,
                    format!("config/i18n/{catalog_locale}.json"),
                )
                .expect("shipped locale contribution should have a safe path"),
            );
        }
    }
    let prepared = locale
        .prepare_catalog_snapshot_off_thread(sources, HashMap::new())
        .expect("shipped locale contributions should compile");
    locale.replace_catalog_snapshot(prepared.snapshot());

    let (compiled, module_dir) = if module_id == "@mesh/audio-popover" {
        (audio_popover_compiled, audio_popover_dir)
    } else if module_id == "@mesh/language-popover" {
        (language_popover_compiled, language_popover_dir)
    } else if module_id == "@mesh/theme-selector" {
        (theme_selector_compiled, theme_selector_dir)
    } else if module_id == "@mesh/quick-settings" {
        (quick_settings_compiled, quick_settings_dir)
    } else if module_id == "@mesh/debug-inspector" {
        (debug_inspector_compiled, debug_inspector_dir)
    } else if module_id == "@mesh/settings" {
        (settings_compiled, settings_dir)
    } else {
        (navigation_compiled, navigation_dir)
    };

    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        module_dir,
        catalog,
        interface_catalog,
        test_settings_store(),
    )
    .with_locale_snapshot(locale.snapshot());
    component
        .mount(ComponentContext {
            component_id: module_id.into(),
            surface_id: module_id.into(),
            diagnostics: Diagnostics::new(module_id),
        })
        .unwrap();
    component.visible = true;
    component
}

pub fn runtime_value(
    component: &FrontendSurfaceComponent,
    name: &str,
) -> Option<serde_json::Value> {
    component
        .runtimes
        .lock()
        .unwrap()
        .get(component.root_instance_key())
        .and_then(|runtime| runtime.script_ctx.state().get(name))
}

pub fn runtime_number(component: &FrontendSurfaceComponent, name: &str) -> f64 {
    runtime_value(component, name)
        .and_then(|value| value.as_f64())
        .unwrap_or_else(|| panic!("expected numeric runtime value for {name}"))
}

pub fn runtime_bool(component: &FrontendSurfaceComponent, name: &str) -> bool {
    runtime_value(component, name)
        .and_then(|value| value.as_bool())
        .unwrap_or_else(|| panic!("expected boolean runtime value for {name}"))
}

pub fn rendered_text(component: &FrontendSurfaceComponent) -> Vec<String> {
    let tree = component.last_tree.as_ref().expect("rendered widget tree");
    let mut output = Vec::new();
    collect_text_content(tree, &mut output);
    output
}

/// Panics, naming the failure, when the last rendered tree shows the card a
/// failed component is replaced with.
pub fn assert_no_error_placeholder(component: &FrontendSurfaceComponent) {
    fn find(node: &WidgetNode) -> Option<&WidgetNode> {
        if node.is_error_placeholder() {
            return Some(node);
        }
        node.children.iter().find_map(find)
    }
    let tree = component.last_tree.as_ref().expect("rendered widget tree");
    if let Some(placeholder) = find(tree) {
        panic!(
            "component failure placeholder rendered: {:?}",
            placeholder.attributes.get(Prop::AriaLabel)
        );
    }
}

pub fn event_node(
    tag: &str,
    key: &str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    handlers: &[(&str, &str)],
) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.set_mesh_key(key);
    node.layout.x = x;
    node.layout.y = y;
    node.layout.width = width;
    node.layout.height = height;
    node.event_handlers = handlers
        .iter()
        .map(|(event, handler)| ((*event).into(), (*handler).into()))
        .collect();
    node
}

pub fn event_node_with_attrs(
    tag: &str,
    key: &str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    attrs: &[(&str, &str)],
    handlers: &[(&str, &str)],
) -> WidgetNode {
    let mut node = event_node(tag, key, x, y, width, height, handlers);
    for (name, value) in attrs {
        node.attributes.insert(*name, (*value).into());
    }
    node
}

pub fn root_with(children: Vec<WidgetNode>) -> WidgetNode {
    let mut root = WidgetNode::new("box");
    root.set_mesh_key("root");
    root.layout.width = 240.0;
    root.layout.height = 160.0;
    root.children = children.into();
    root
}

pub fn text_node(
    key: &str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    selectable: bool,
) -> WidgetNode {
    let mut node = WidgetNode::new("text");
    node.set_mesh_key(key);
    node.attributes
        .insert(Prop::Content, "Selectable text".into());
    if selectable {
        node.attributes.insert(Prop::Selectable, "true".into());
    }
    node.layout.x = x;
    node.layout.y = y;
    node.layout.width = width;
    node.layout.height = height;
    node
}

pub fn count_selectable_text_nodes(node: &WidgetNode) -> usize {
    let here = usize::from(
        node.tag == "text"
            && node
                .attributes
                .get(Prop::Selectable)
                .is_some_and(|value| matches!(value.as_str(), "" | "true" | "1")),
    );
    here + node
        .children
        .iter()
        .map(count_selectable_text_nodes)
        .sum::<usize>()
}

pub fn child_with_attrs(tag: &str, attrs: &[(&str, &str)]) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    for (name, value) in attrs {
        node.attributes.insert(*name, (*value).into());
    }
    node
}

pub fn computed_styles(
    node: &WidgetNode,
    styles: &mut Vec<(NodeId, mesh_core_elements::ComputedStyle)>,
) {
    styles.push((node.id, node.computed_style.clone()));
    for child in &node.children {
        computed_styles(child, styles);
    }
}

pub fn first_node_by_tag<'a>(node: &'a WidgetNode, tag: &str) -> Option<&'a WidgetNode> {
    if node.tag == tag {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_by_tag(child, tag))
}

/// First node whose `class` attribute contains `class` as a whitespace-
/// separated token (matching CSS class semantics, not a substring match).
pub fn first_node_by_class<'a>(node: &'a WidgetNode, class: &str) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::Class)
        .is_some_and(|value| value.split_whitespace().any(|token| token == class))
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_by_class(child, class))
}

pub fn first_node_with_ref<'a>(node: &'a WidgetNode, name: &str) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::Ref)
        .is_some_and(|value| value == name)
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_with_ref(child, name))
}

/// Move the pointer to the center of the element with `ref="{name}"`, the way
/// a user reaches a popover trigger.
pub fn hover_ref(
    component: &mut FrontendSurfaceComponent,
    theme: &Theme,
    width: u32,
    height: u32,
    name: &str,
) -> Vec<CoreRequest> {
    let tree = component.last_tree.as_ref().expect("rendered tree");
    let key = first_node_with_ref(tree, name)
        .and_then(WidgetNode::mesh_key)
        .unwrap_or_else(|| panic!("element with ref={name}"));
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, key, 0.0, 0.0).expect("trigger bounds");
    component
        .handle_input(
            theme,
            width,
            height,
            ComponentInput::PointerMove {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
            },
        )
        .unwrap()
}

pub fn first_node_with_click_handler<'a>(
    node: &'a WidgetNode,
    handler: &str,
) -> Option<&'a WidgetNode> {
    let expected = HandlerTarget::from_legacy_serialized(handler);
    if node.event_handlers.get("click").is_some_and(|candidate| {
        candidate.handler() == expected.handler()
            && candidate.instance_key() == expected.instance_key()
    }) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_with_click_handler(child, handler))
}

pub fn node_by_mesh_key<'a>(node: &'a WidgetNode, key: &str) -> &'a WidgetNode {
    find_node_by_mesh_key(node, key).unwrap_or_else(|| panic!("expected node with _mesh_key {key}"))
}

pub fn find_node_by_mesh_key<'a>(node: &'a WidgetNode, key: &str) -> Option<&'a WidgetNode> {
    if node.mesh_key().is_some_and(|value| value == key) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_node_by_mesh_key(child, key))
}

/// Find the first node whose `attr` starts with `prefix` — for attributes that
/// carry a live value, such as an `aria-label` ending in the current level.
pub fn first_node_with_attr_prefix<'a>(
    node: &'a WidgetNode,
    attr: &str,
    prefix: &str,
) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get_by_name(attr)
        .is_some_and(|candidate| candidate.starts_with(prefix))
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_with_attr_prefix(child, attr, prefix))
}

pub fn first_node_with_attr<'a>(
    node: &'a WidgetNode,
    attr: &str,
    value: &str,
) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get_by_name(attr)
        .is_some_and(|candidate| candidate == value)
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_with_attr(child, attr, value))
}

pub fn collect_text_content(node: &WidgetNode, output: &mut Vec<String>) {
    if node.computed_style.display == Display::None {
        return;
    }
    if node.tag == "text" {
        if let Some(content) = node.attributes.get(Prop::Content) {
            output.push(content.clone());
        }
    }
    for child in &node.children {
        collect_text_content(child, output);
    }
}

pub fn rect_matches_bounds(
    rect: (i32, i32, i32, i32),
    bounds: (f32, f32, f32, f32),
) -> bool {
    let left = bounds.0.floor() as i32;
    let top = bounds.1.floor() as i32;
    let right = bounds.2.ceil() as i32;
    let bottom = bounds.3.ceil() as i32;
    rect == (left, top, (right - left).max(1), (bottom - top).max(1))
}

pub fn first_node_with_class_token<'a>(
    node: &'a WidgetNode,
    token: &str,
) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::Class)
        .is_some_and(|class| class.split_whitespace().any(|part| part == token))
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| first_node_with_class_token(child, token))
}

/// Paint into a CPU buffer the test can read back.
pub trait PaintRaster {
    fn paint_raster(
        &mut self,
        theme: &Theme,
        extent: SurfaceExtent,
        buffer: &mut PixelBuffer,
        scale: f32,
    ) -> Result<(), ComponentError>;

    fn paint_child_surface_raster(
        &self,
        node_key: &str,
        buffer: &mut PixelBuffer,
        scale: f32,
        content_offset: (u32, u32),
        exiting: bool,
    ) -> Result<bool, ComponentError>;
}

impl<T: ShellComponent + ?Sized> PaintRaster for T {
    fn paint_raster(
        &mut self,
        theme: &Theme,
        extent: SurfaceExtent,
        buffer: &mut PixelBuffer,
        scale: f32,
    ) -> Result<(), ComponentError> {
        let mut canvas = SurfaceCanvas::from(std::mem::replace(buffer, PixelBuffer::new(1, 1)));
        let result = self.paint(theme, extent, &mut canvas, scale);
        *buffer = std::mem::replace(
            canvas.as_raster_mut().expect("tests paint CPU canvases"),
            PixelBuffer::new(1, 1),
        );
        result
    }

    fn paint_child_surface_raster(
        &self,
        node_key: &str,
        buffer: &mut PixelBuffer,
        scale: f32,
        content_offset: (u32, u32),
        exiting: bool,
    ) -> Result<bool, ComponentError> {
        let mut canvas = SurfaceCanvas::from(std::mem::replace(buffer, PixelBuffer::new(1, 1)));
        let result =
            self.paint_child_surface(node_key, &mut canvas, scale, content_offset, exiting);
        *buffer = std::mem::replace(
            canvas.as_raster_mut().expect("tests paint CPU canvases"),
            PixelBuffer::new(1, 1),
        );
        result
    }
}

/// Resource revisions and asynchronous glyph completions can invalidate a frame
/// between paints even when the fixture itself changes no resource state.
pub fn isolate_frame_test(test_name: &str) -> bool {
    const CHILD_TEST: &str = "MESH_FRAME_TEST_CHILD";
    if std::env::var(CHILD_TEST).as_deref() == Ok(test_name) {
        return false;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(CHILD_TEST, test_name)
        .status()
        .expect("run frame test in a child process");
    assert!(
        status.success(),
        "isolated test {test_name} failed: {status}"
    );
    true
}

/// Register the shell's own contract for a core interface.
pub(crate) fn register_core_interface(catalog: &mut InterfaceCatalog, interface: &str) {
    let builtins = mesh_core_frontend_shell_adapter::builtin_interface_catalog().build();
    let mut version = None;
    for contract in builtins.contracts_for(interface) {
        version = Some(contract.version.to_string());
        catalog.register_contract(contract);
    }
    catalog.register_provider(InterfaceProvider {
        interface: interface.into(),
        version,
        base_module: None,
        provider_module: "@mesh/shell".into(),
        backend_name: "Fixture Core Service".into(),
        priority: 200,
    });
}

pub fn settings_catalog() -> InterfaceCatalog {
    let mut catalog = debug_catalog();

    for interface in [
        "mesh.settings",
        "mesh.packages",
        "mesh.theme",
        "mesh.locale",
        "mesh.keybinds",
    ] {
        register_core_interface(&mut catalog, interface);
    }
    catalog.register_contract(InterfaceContract {
        interface: "mesh.audio".into(),
        version: parse_contract_version("1.0").unwrap(),
        state_fields: vec![
            ContractStateField {
                name: "available".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "percent".into(),
                field_type: "float".into(),
                description: None,
                ..Default::default()
            },
            ContractStateField {
                name: "muted".into(),
                field_type: "boolean".into(),
                description: None,
                ..Default::default()
            },
        ],
        methods: vec![
            InterfaceMethod {
                name: "set_volume".into(),
                args: vec![
                    InterfaceArgument {
                        name: "device_id".into(),
                        arg_type: "string".into(),
                    },
                    InterfaceArgument {
                        name: "percent".into(),
                        arg_type: "float".into(),
                    },
                ],
                returns: None,
                coalesce: true.into(),
                state_binding: Some(mesh_core_service::StateBinding {
                    field: "percent".into(),
                    from_arg: Some("percent".into()),
                    toggle: false,
                }),
            },
            InterfaceMethod {
                name: "set_muted".into(),
                args: vec![
                    InterfaceArgument {
                        name: "device_id".into(),
                        arg_type: "string".into(),
                    },
                    InterfaceArgument {
                        name: "muted".into(),
                        arg_type: "boolean".into(),
                    },
                ],
                returns: None,
                coalesce: true.into(),
                state_binding: None,
            },
        ],
        events: Vec::new(),
        types: HashMap::new(),
        capabilities: ContractCapabilities::default(),
    });
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.audio".into(),
        version: Some("1.0".into()),
        base_module: Some("@mesh/audio-interface".into()),
        provider_module: "@mesh/pipewire-audio".into(),
        backend_name: "PipeWire".into(),
        priority: 100,
    });
    catalog
}

pub mod glass;

pub fn focus_by_label(component: &mut FrontendSurfaceComponent, label: &str) {
    component.focused_key = first_node_with_attr(component.last_tree.as_ref().unwrap(), "aria-label", label).and_then(WidgetNode::mesh_key).map(str::to_owned);
}

pub fn seed_large_resource_catalog(settings: &mut FrontendSurfaceComponent, count: usize) {
    let icon_themes = (0..count)
        .map(|index| {
            serde_json::json!({
                "id": format!("icon-theme-{index:03}"),
                "name": format!("Icon Theme {index:03}"),
                "inherits": ["hicolor"]
            })
        })
        .collect::<Vec<_>>();
    let font_families = (0..count)
        .map(|index| {
            serde_json::json!({
                "name": format!("Font Family {index:03}"),
                "face_count": 4,
                "monospace": index % 5 == 0
            })
        })
        .collect::<Vec<_>>();
    settings
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.theme".into(),
            source_module: "@mesh/core-settings".into(),
            payload: serde_json::json!({
                "current": "mesh-default-dark",
                "theme_id": "mesh-default-dark",
                "is_dark": true,
                "themes": [{ "id": "mesh-default-dark", "label": "MESH Dark" }],
                "available": ["mesh-default-dark"],
                "system_resources": {
                    "active_icon_theme": "icon-theme-000",
                    "active_font_family": "Font Family 000",
                    "icon_themes": icon_themes,
                    "font_families": font_families
                }
            }),
        })
        .unwrap();
    settings.invalidate_script_state();
}

pub fn test_module_graph_path() -> &'static Path {
    static GRAPH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    GRAPH.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../..")
            .canonicalize()
            .unwrap();
        let dir =
            std::env::temp_dir().join(format!("mesh-runtime-test-graph-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut graph: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("config/module.json")).unwrap())
                .unwrap();
        graph["mesh"]["modulesDir"] = PathBuf::from("../".repeat(dir.ancestors().count() - 1))
            .join(root.strip_prefix("/").unwrap())
            .join("modules")
            .to_string_lossy()
            .into_owned()
            .into();
        let path = dir.join("module.json");
        std::fs::write(&path, serde_json::to_vec(&graph).unwrap()).unwrap();
        path
    })
}

pub fn invoke_handler(component: &mut FrontendSurfaceComponent, name: &str, arguments: &[serde_json::Value]) -> Result<Vec<CoreRequest>, ComponentError> {
    component.call_namespaced_handler(name, arguments)
}

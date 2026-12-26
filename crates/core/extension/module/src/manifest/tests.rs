use super::*;
use std::collections::HashMap;

#[test]
fn manifest_localized_text_raw_string_is_literal() {
    let text: LocalizedText = serde_json::from_str(r#""Mute""#).unwrap();

    assert_eq!(text, LocalizedText::Literal("Mute".into()));
    assert_eq!(text.fallback_text(), "Mute");
    assert_eq!(text.translation_key(), None);
    text.validate("mesh.keybinds.mute.label").unwrap();
}

#[test]
fn manifest_localized_text_object_is_translation() {
    let text: LocalizedText =
        serde_json::from_str(r#"{ "t": "keybind.mute.label", "fallback": "Mute" }"#).unwrap();

    assert_eq!(
        text,
        LocalizedText::Translation {
            key: "keybind.mute.label".into(),
            fallback: "Mute".into(),
        }
    );
    assert_eq!(text.fallback_text(), "Mute");
    assert_eq!(text.translation_key(), Some("keybind.mute.label"));
}

#[test]
fn manifest_localized_text_empty_key_is_rejected() {
    let text: LocalizedText = serde_json::from_str(r#"{ "t": " ", "fallback": "Mute" }"#).unwrap();

    let err = text.validate("mesh.keybinds.mute.label").unwrap_err();

    assert!(err.contains("mesh.keybinds.mute.label.t cannot be empty"));
}

#[test]
fn manifest_localized_text_empty_fallback_is_rejected() {
    let text: LocalizedText =
        serde_json::from_str(r#"{ "t": "keybind.mute.label", "fallback": "" }"#).unwrap();

    let err = text.validate("mesh.keybinds.mute.label").unwrap_err();

    assert!(err.contains("mesh.keybinds.mute.label.fallback cannot be empty"));
}

#[test]
fn canonical_module_json_keybinds_round_trip_to_runtime_manifest() {
    let input = r#"{
  "name": "@mesh/panel",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "keybinds": {
      "mute": {
        "trigger": { "kind": "shortcut", "key": "m" },
        "localizedTriggers": {
          "sk": { "kind": "shortcut", "key": "s" }
        }
      }
    }
  }
}"#;

    let parsed = crate::package::ModuleManifest::from_json_str(input).unwrap();
    let manifest = parsed.into_runtime_manifest();
    let action = &manifest.keybinds.actions["mute"];

    assert_eq!(action.trigger.key.as_deref(), Some("m"));
    assert_eq!(action.localized_triggers["sk"].key.as_deref(), Some("s"));
}

#[test]
fn combined_keybind_strings_load_as_key_and_modifiers() {
    let trigger = |json| serde_json::from_str::<KeybindTrigger>(json).unwrap();

    let combined = trigger(r#"{ "key": "Ctrl+shift+Tab", "modifiers": ["ctrl"] }"#);
    assert_eq!(combined.key.as_deref(), Some("Tab"));
    assert_eq!(combined.modifiers, ["ctrl", "shift"]);
    assert_eq!(trigger(r#"{ "key": "+" }"#).key.as_deref(), Some("+"));

    let error = crate::package::ModuleManifest::from_json_str(
        r#"{ "name": "@mesh/panel", "version": "0.1.0", "mesh": { "apiVersion": "0.1", "kind": "ui",
            "keybinds": { "open": { "trigger": { "key": "hyper+t" } } } } }"#,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("unsupported modifier 'hyper'"), "{error}");
}

#[test]
fn ordinal_keybinds_accept_modifiers_and_reject_a_fixed_key() {
    let source = r#"{ "name": "@mesh/panel", "version": "0.1.0",
        "mesh": { "apiVersion": "0.1", "kind": "ui", "contributes": {
            "keybinds": { "open": { "trigger": { "kind":"ordinal", "modifiers":["ctrl"] } } }
        } } }"#;
    let manifest = crate::package::ModuleManifest::from_json_str(source)
        .unwrap()
        .into_runtime_manifest();
    let trigger = &manifest.keybinds.actions["open"].trigger;
    assert_eq!(trigger.kind, KeybindTriggerKind::Ordinal);
    assert_eq!(trigger.modifiers, ["ctrl"]);
    assert!(trigger.key.is_none());
    let invalid = source.replace(r#""modifiers":["ctrl"]"#, r#""key":"1""#);
    let error = crate::package::ModuleManifest::from_json_str(&invalid)
        .unwrap_err()
        .to_string();
    assert!(error.contains("trigger.key must be omitted for an ordinal trigger"), "{error}");
}

#[test]
fn invalid_keybind_declaration_is_rejected() {
    let input = r#"{
  "name": "@mesh/panel",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "keybinds": {
      "mute": {
        "trigger": { "kind": "shortcut", "key": " " }
      }
    }
  }
}"#;

    let err = crate::package::ModuleManifest::from_json_str(input).unwrap_err();

    assert!(err.to_string().contains("trigger.key cannot be empty"));
}

#[test]
fn plus_key_with_modifiers_is_accepted() {
    let input = r#"{
  "name": "@mesh/panel",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "keybinds": {
      "zoom_in": {
        "trigger": { "kind": "shortcut", "key": "+", "modifiers": ["ctrl"] }
      }
    }
  }
}"#;

    crate::package::ModuleManifest::from_json_str(input).unwrap();
}

#[test]
fn parses_canonical_module_json_module_manifest() {
    let dir = std::env::temp_dir().join(format!("mesh-canonical-module-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("module.json"),
        r#"{
  "name": "@mesh/pipewire-audio",
  "version": "0.1.0",
  "description": "PipeWire backend",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "backend",
    "capabilities": { "required": ["exec.argv:wpctl:[\"get-volume\"]"] },
    "i18n": { "defaultLocale": "en", "supportedLocales": ["en", "sk"] },
    "dependencies": {
      "binaries": [{ "name": "wpctl", "reason": "PipeWire control" }]
    },
    "entrypoints": { "main": "src/main.luau" },
    "implements": [
      {
        "interface": "mesh.audio",
        "version": "1.0",
        "baseModule": "@mesh/audio-interface",
        "provider": "pipewire",
        "label": "PipeWire",
        "priority": 100
      }
    ]
  }
}"#,
    )
    .unwrap();

    let loaded = load_canonical_manifest(&dir).unwrap();
    assert_eq!(loaded.path, dir.join("module.json"));
    assert_eq!(loaded.source, ManifestSource::CanonicalModuleJson);
    assert_eq!(loaded.manifest.package.id, "@mesh/pipewire-audio");
    assert_eq!(loaded.manifest.package.module_type, ModuleType::Backend);
    assert_eq!(
        loaded.manifest.entrypoints.main.as_deref(),
        Some("src/main.luau")
    );
    assert_eq!(
        loaded.manifest.capabilities.required,
        vec!["exec.argv:wpctl:[\"get-volume\"]"]
    );
    assert_eq!(loaded.manifest.dependencies.binaries[0].name, "wpctl");
    assert_eq!(
        loaded.manifest.declared_provides()[0]
            .base_module
            .as_deref(),
        Some("@mesh/audio-interface")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn canonical_manifest_loader_resolves_external_interface_contract() {
    let dir = std::env::temp_dir().join(format!(
        "mesh-canonical-external-contract-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("module.json"),
        r#"{
  "name": "@mesh/audio-interface",
  "version": "1.0.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "interface",
    "interface": {
      "name": "mesh.audio",
      "version": "1.0",
      "contract": "contract.json"
    }
  }
}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("contract.json"),
        r#"{
  "state": { "percent": { "type": "float" } },
  "methods": {},
  "events": {},
  "types": {}
}"#,
    )
    .unwrap();

    let loaded = load_canonical_manifest(&dir).unwrap();
    let contract = loaded
        .manifest
        .interface
        .as_ref()
        .and_then(|declaration| declaration.contract.as_ref())
        .expect("resolved contract object");
    assert!(contract.is_object());
    assert!(contract["state"]["percent"].is_object());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn canonical_runtime_loader_routes_legacy_inputs_to_migration_diagnostics() {
    let cases = [
        (
            "package.json",
            r#"{"name":"@mesh/legacy","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui"}}"#,
            "rename package.json to module.json",
        ),
        (
            "mesh.toml",
            "[package]\nid = \"@mesh/legacy\"\nversion = \"1.0.0\"\ntype = \"surface\"\napi_version = \"0.1\"\n",
            "replace mesh.toml with canonical module.json",
        ),
        (
            "module.json",
            r#"{"id":"@mesh/legacy","version":"1.0.0","type":"surface","api_version":"0.1"}"#,
            "replace legacy module.json fields with canonical name/version/mesh",
        ),
    ];

    for (index, (file_name, content, suggested_action)) in cases.into_iter().enumerate() {
        let dir = std::env::temp_dir().join(format!(
            "mesh-canonical-runtime-legacy-{}-{index}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file_name), content).unwrap();

        let error = load_canonical_manifest(&dir).unwrap_err();
        let ManifestError::Canonical(crate::package::ModuleManifestError::Diagnostic {
            diagnostic,
        }) = error
        else {
            panic!("expected migration diagnostic for {file_name}");
        };
        assert_eq!(diagnostic.suggested_action, suggested_action);
        assert_eq!(
            diagnostic.severity,
            crate::package::ModuleManifestDiagnosticSeverity::Error
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn volume_widget_declares_icon_pack_dependency() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/frontend/volume-widget");
    let loaded = super::load_canonical_manifest(&dir).expect("volume-widget manifest should load");
    assert!(
        loaded
            .manifest
            .dependencies
            .icon_packs
            .required
            .iter()
            .any(|id| id == "@mesh/icons-material-symbols"),
        "volume-widget should depend on @mesh/icons-material-symbols",
    );
    assert!(
        loaded
            .manifest
            .icons
            .as_ref()
            .is_none_or(|icons| icons.overrides.is_empty() && !icons.ignore_shell_default)
    );
    assert!(loaded.manifest.icon_pack.is_none());
}

#[test]
fn material_symbols_module_parses_with_font_requirement() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/icon-packs/material-symbols");
    let loaded =
        super::load_canonical_manifest(&dir).expect("material-symbols manifest should load");
    let ip = loaded.manifest.icon_pack.expect("icon_pack section");
    assert_eq!(ip.id, "material-rounded");
    assert_eq!(ip.requires.fonts.len(), 1);
    assert_eq!(ip.requires.fonts[0].family, "Material Symbols Rounded");
    assert_eq!(ip.requires.fonts[0].alias, "ms");
    assert_eq!(
        ip.requires.fonts[0].file.as_deref(),
        Some("assets/MaterialSymbolsRounded.ttf")
    );
    assert!(dir.join("assets/MaterialSymbolsRounded.ttf").is_file());
    assert!(dir.join("codepoints.json").is_file());
    assert!(dir.join("LICENSE.google-material-icons").is_file());
    assert!(ip.axes.fill);
    assert_eq!(
        ip.mappings
            .get("audio-volume-high")
            .map(|mapping| mapping.target.as_str()),
        Some("ms/volume_up")
    );
}

#[test]
fn icon_pack_mappings_preserve_typed_color_policy() {
    let section: IconPackSection = serde_json::from_value(serde_json::json!({
        "id": "brand",
        "kind": "file",
        "covers": {"mesh.brand": ">=1.0"},
        "mappings": {
            "logo": {"target": "brand/logo.svg", "multicolor": true},
            "settings": "hicolor/preferences-system"
        },
        "vocabularies": {
            "@community/weather": {
                "weather-clear": {"target": "brand/sunny.svg", "multicolor": true}
            }
        }
    }))
    .unwrap();

    assert_eq!(section.kind, IconPackSourceKind::File);
    assert_eq!(section.covers["mesh.brand"], ">=1.0");
    assert!(section.mappings["logo"].multicolor);
    assert!(!section.mappings["settings"].multicolor);
    assert!(section.vocabularies["@community/weather"]["weather-clear"].multicolor);
}

#[test]
fn font_pack_mappings_preserve_roles_and_soft_requirements() {
    let section: FontPackSection = serde_json::from_value(serde_json::json!({
        "id": "default",
        "covers": {"latin": "Latin and Latin-1"},
        "requires": {
            "fonts": [{"family": "Inter", "version": ">=4.0"}]
        },
        "faces": [{
            "family": "Inter",
            "file": "fonts/Inter-Regular.ttf",
            "weight": 400,
            "style": "normal",
            "stretch": 100,
            "coverage": ["latin", "latin-ext"]
        }],
        "mappings": {
            "body": "Inter",
            "mono": "JetBrains Mono"
        }
    }))
    .unwrap();

    assert_eq!(section.id, "default");
    assert_eq!(section.covers["latin"], "Latin and Latin-1");
    assert_eq!(section.requires.fonts[0].family, "Inter");
    assert_eq!(section.faces[0].file, "fonts/Inter-Regular.ttf");
    assert_eq!(section.faces[0].coverage, ["latin", "latin-ext"]);
    assert_eq!(section.mappings["body"], "Inter");
    assert_eq!(section.mappings["mono"], "JetBrains Mono");
}

#[test]
fn icons_default_module_parses_as_icon_pack() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../modules/icon-packs/default");
    let loaded = super::load_canonical_manifest(&dir).expect("icons-default manifest should load");
    let icon_pack = loaded.manifest.icon_pack.expect("icon_pack section");
    assert_eq!(icon_pack.id, "default");
    assert_eq!(
        icon_pack
            .mappings
            .get("audio-volume-high")
            .map(|mapping| mapping.target.as_str()),
        Some("hicolor/audio-volume-high")
    );
    assert_eq!(
        icon_pack
            .mappings
            .get("settings")
            .map(|mapping| mapping.target.as_str()),
        Some("hicolor/preferences-system")
    );
}

fn manifest_with_dependencies(
    id: &str,
    dependencies: &[(&str, bool)],
    extension_point_contributions: &[&str],
) -> Manifest {
    Manifest {
        package: ModuleSection {
            id: id.to_string(),
            name: None,
            version: "0.1.0".into(),
            module_type: ModuleType::Widget,
            api_version: "0.1".into(),
            license: None,
            description: None,
            authors: Vec::new(),
            repository: None,
        },
        compatibility: CompatibilitySection::default(),
        dependencies: DependenciesSection {
            modules: dependencies
                .iter()
                .map(|(dependency_id, optional)| {
                    let spec = if *optional {
                        DependencySpec::Detailed {
                            version: ">=0.1.0".into(),
                            optional: Some(true),
                        }
                    } else {
                        DependencySpec::Simple(">=0.1.0".into())
                    };
                    ((*dependency_id).to_string(), spec)
                })
                .collect(),
            ..DependenciesSection::default()
        },
        capabilities: CapabilitiesSection::default(),
        entrypoints: EntrypointsSection {
            main: Some("src/main.mesh".into()),
        },
        accessibility: None,
        keybinds: KeybindsSection::default(),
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
        extension_point_contributions: extension_point_contributions
            .iter()
            .map(|point| {
                (
                    (*point).to_string(),
                    vec![ExtensionPointContribution {
                        id: "contribution".into(),
                        entry: "src/contribution.mesh".into(),
                        order: None,
                        props: serde_json::Map::new(),
                    }],
                )
            })
            .collect(),
        assets: None,
        icons: None,
        icon_pack: None,
        icon_requirements: IconRequirementsSection::default(),
        translations: HashMap::new(),
        surface_layout: None,
    }
}

#[test]
fn detects_required_module_dependency_cycles() {
    let a = manifest_with_dependencies("@mesh/a", &[("@mesh/b", false)], &[]);
    let b = manifest_with_dependencies("@mesh/b", &[("@mesh/a", false)], &[]);

    let err = validate_module_dependency_graph([&a, &b]).unwrap_err();
    match err {
        DependencyGraphError::Cycle { cycle } => {
            assert_eq!(cycle, vec!["@mesh/a", "@mesh/b", "@mesh/a"]);
        }
    }
}

#[test]
fn ignores_optional_dependencies_for_cycle_detection() {
    let a = manifest_with_dependencies("@mesh/a", &[("@mesh/b", true)], &[]);
    let b = manifest_with_dependencies("@mesh/b", &[("@mesh/a", false)], &[]);

    validate_module_dependency_graph([&a, &b]).unwrap();
}

/// A host and its contributor are not a dependency cycle.
///
/// The contributor targets the point's *contract*, not the hosting module, so
/// the adapter pattern — a settings host that renders a page contributed by a
/// module which itself depends on the host's own module — must load. Keying
/// slots by module id used to make this an unloadable cycle.
#[test]
fn host_and_contributor_are_not_a_dependency_cycle() {
    let a = manifest_with_dependencies("@mesh/a", &[("@mesh/b", false)], &[]);
    let b = manifest_with_dependencies("@mesh/b", &[], &["mesh.settings.page"]);

    validate_module_dependency_graph([&a, &b]).unwrap();
}

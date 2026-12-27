use super::super::*;
use super::common::*;
use crate::ModuleType;
use std::collections::HashMap;

#[test]
fn graph_snapshots_share_inventory_but_isolate_discovery_failures() {
    let root = root_with_modules(&[("@me/front", ModuleKind::Ui)], &[], None);
    let module = loaded_module(
        "@me/front",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    let active = InstalledModuleGraph::from_parts(root, vec![module]).unwrap();
    let failure = ModuleGraphDiagnostic {
        module_id: "@me/broken".into(),
        contribution_id: None,
        status: "module_manifest_invalid".into(),
        message: "invalid manifest".into(),
    };
    let candidate = active.clone().with_isolated_modules(vec![failure.clone()]);
    assert!(std::ptr::eq(
        active.module("@me/front").unwrap(),
        candidate.module("@me/front").unwrap(),
    ));
    assert_ne!(candidate.revision(), active.revision());
    assert_eq!(candidate.diagnostics().last(), Some(&failure));
    assert!(!active.diagnostics().contains(&failure));
}

#[test]
fn graph_diff_detects_same_version_manifest_edits() {
    let root = root_with_modules(&[("@me/front", ModuleKind::Ui)], &[], None);
    let module = loaded_module(
        "@me/front",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    let before = InstalledModuleGraph::from_parts(root.clone(), vec![module.clone()]).unwrap();
    let edits: [(&str, fn(&mut ModuleManifest)); 5] = [
        ("entrypoint", |manifest| {
            manifest.mesh.entry = Some("src/changed.mesh".into())
        }),
        ("capability", |manifest| {
            manifest.mesh.uses.capabilities.push("theme.read".into())
        }),
        ("dependency", |manifest| {
            manifest.mesh.uses.modules.insert(
                "@me/library".into(),
                serde_json::from_value(serde_json::json!(">=1.0.0")).unwrap(),
            );
        }),
        ("resource", |manifest| {
            manifest.mesh.uses.resources.icons.push("@me/icons".into())
        }),
        ("contribution", |manifest| {
            manifest.mesh.contributes.layout = serde_json::from_value(serde_json::json!([
                { "id": "extra", "entrypoint": "src/extra.mesh" }
            ]))
            .unwrap();
        }),
    ];
    for (name, edit) in edits {
        let mut changed = module.clone();
        edit(std::sync::Arc::make_mut(&mut changed.manifest));
        let after = InstalledModuleGraph::from_parts(root.clone(), vec![changed]).unwrap();
        assert_eq!(
            before.diff(&after).updated_modules,
            vec!["@me/front"],
            "{name}"
        );
        assert_ne!(before.revision(), after.revision(), "{name}");
    }
    let unchanged = InstalledModuleGraph::from_parts(root, vec![module]).unwrap();
    assert!(before.diff(&unchanged).is_empty());
    assert_eq!(before.revision(), unchanged.revision());
}

#[test]
fn graph_revision_ignores_manifest_map_iteration_order() {
    let root = root_with_modules(&[("@me/front", ModuleKind::Ui)], &[], None);
    let mut module = loaded_module(
        "@me/front",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    for index in 0..16 {
        std::sync::Arc::make_mut(&mut module.manifest).mesh.uses.modules.insert(
            format!("@me/library-{index}"),
            serde_json::from_value(serde_json::json!(">=1.0.0")).unwrap(),
        );
    }
    let bytes = serde_json::to_vec(&module.manifest).unwrap();
    module.manifest = serde_json::from_slice(&bytes).unwrap();
    let before = InstalledModuleGraph::from_parts(root.clone(), vec![module.clone()]).unwrap();
    for _ in 0..16 {
        module.manifest = serde_json::from_slice(&bytes).unwrap();
        let after = InstalledModuleGraph::from_parts(root.clone(), vec![module.clone()]).unwrap();
        assert!(before.diff(&after).is_empty());
        assert_eq!(before.revision(), after.revision());
    }
}

#[test]
fn trust_policy_blocks_untrusted_modules_before_activation() {
    let mut root = root_with_modules(&[("@me/local", ModuleKind::Ui)], &[], None);
    root.trust_policy = TrustPolicy {
        minimum: TrustTier::Verified,
        ..Default::default()
    };
    let graph = InstalledModuleGraph::from_parts(
        root,
        vec![loaded_module(
            "@me/local",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        )],
    )
    .unwrap();

    assert!(!graph.module("@me/local").unwrap().enabled);
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@me/local" && diagnostic.status == "trust_policy_blocked"
    }));
}

#[test]
fn dependency_closure_does_not_reactivate_a_trust_rejected_module() {
    let mut root = root_with_modules(
        &[
            ("@mesh/front", ModuleKind::Ui),
            ("@me/local", ModuleKind::Library),
            ("@mesh/disabled", ModuleKind::Library),
        ],
        &[],
        None,
    );
    root.trust_policy = TrustPolicy {
        minimum: TrustTier::Verified,
        ..Default::default()
    };
    root.modules.get_mut("@mesh/disabled").unwrap().enabled = false;
    let mut front = loaded_module(
        "@mesh/front",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut front.manifest).mesh.dependencies.modules.insert(
        "@me/local".into(),
        serde_json::from_value(serde_json::json!(">=0.1.0")).unwrap(),
    );
    let library = |name: &str| {
        loaded_module(
            name,
            ModuleKind::Library,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        )
    };
    let provenance =
        std::collections::BTreeMap::from(["@mesh/front", "@mesh/disabled"].map(|id| {
            (
                id.to_string(),
                TrustAssessment::accepted(TrustTier::Verified),
            )
        }));
    let graph = InstalledModuleGraph::from_parts_with_provenance(
        root.clone(),
        vec![
            front.clone(),
            library("@me/local"),
            library("@mesh/disabled"),
        ],
        CompositionContext::default(),
        provenance.clone(),
        None,
    )
    .unwrap();

    assert!(!graph.module("@me/local").unwrap().enabled);
    assert!(!graph.module("@mesh/front").unwrap().enabled);
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/front" && diagnostic.status == "module_dependency_blocked"
    }));

    // A trusted dependency that is disabled as a root is still inferred.
    std::sync::Arc::make_mut(&mut front.manifest).mesh.dependencies.modules.clear();
    std::sync::Arc::make_mut(&mut front.manifest).mesh.dependencies.modules.insert(
        "@mesh/disabled".into(),
        serde_json::from_value(serde_json::json!(">=0.1.0")).unwrap(),
    );
    let graph = InstalledModuleGraph::from_parts_with_provenance(
        root,
        vec![front, library("@me/local"), library("@mesh/disabled")],
        CompositionContext::default(),
        provenance,
        None,
    )
    .unwrap();
    assert!(graph.module("@mesh/front").unwrap().enabled);
    assert!(graph.module("@mesh/disabled").unwrap().enabled);
}

#[test]
fn graph_diff_reports_inventory_activation_and_provider_changes() {
    let before_root = root_with_modules(
        &[
            ("@mesh/front", ModuleKind::Ui),
            ("@mesh/back", ModuleKind::Backend),
        ],
        &[("mesh.audio", "@mesh/back")],
        None,
    );
    let before_modules = vec![
        loaded_module(
            "@mesh/front",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/back",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "mesh.audio".into(),
                version: None,
                base_module: None,
                provider: Some("before".into()),
                label: None,
                priority: 10,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        ),
    ];
    let before = InstalledModuleGraph::from_parts(before_root, typed(before_modules)).unwrap();

    let mut after_root = root_with_modules(
        &[
            ("@mesh/front", ModuleKind::Ui),
            ("@mesh/back", ModuleKind::Backend),
            ("@mesh/extra", ModuleKind::Backend),
        ],
        &[("mesh.audio", "@mesh/extra")],
        None,
    );
    after_root.modules.get_mut("@mesh/back").unwrap().enabled = false;
    let after_modules = vec![
        loaded_module(
            "@mesh/front",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/back",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "mesh.audio".into(),
                version: None,
                base_module: None,
                provider: Some("before".into()),
                label: None,
                priority: 10,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/extra",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "mesh.audio".into(),
                version: None,
                base_module: None,
                provider: Some("after".into()),
                label: None,
                priority: 20,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        ),
    ];
    let after = InstalledModuleGraph::from_parts(after_root, typed(after_modules)).unwrap();

    let diff = before.diff(&after);
    assert_eq!(diff.added_modules, vec!["@mesh/extra"]);
    assert_eq!(diff.disabled_modules, vec!["@mesh/back"]);
    assert_eq!(
        diff.provider_changes,
        vec![ProviderChange {
            interface: "mesh.audio".into(),
            before: Some("@mesh/back".into()),
            after: Some("@mesh/extra".into()),
        }]
    );
}

#[test]
fn installed_module_graph_exposes_kind_views_from_single_modules_map() {
    let root = root_with_modules(
        &[
            ("@mesh/front", ModuleKind::Ui),
            ("@mesh/back", ModuleKind::Backend),
            ("@mesh/theme", ModuleKind::Theme),
            ("@mesh/icons", ModuleKind::IconPack),
            ("@mesh/fonts", ModuleKind::FontPack),
            ("@mesh/lang-en", ModuleKind::LanguagePack),
            ("@mesh/backend-kit", ModuleKind::Library),
        ],
        &[],
        None,
    );
    let modules = vec![
        loaded_module(
            "@mesh/front",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/back",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/theme",
            ModuleKind::Theme,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/icons",
            ModuleKind::IconPack,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/fonts",
            ModuleKind::FontPack,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/lang-en",
            ModuleKind::LanguagePack,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/backend-kit",
            ModuleKind::Library,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        ),
    ];

    let graph = InstalledModuleGraph::from_parts(root, modules).unwrap();
    assert_eq!(graph.frontend_modules().len(), 1);
    assert_eq!(graph.backend_modules().len(), 1);
    assert_eq!(graph.theme_modules().len(), 1);
    assert_eq!(graph.icon_modules().len(), 1);
    assert_eq!(graph.font_modules().len(), 1);
    assert_eq!(graph.language_modules().len(), 1);
    assert_eq!(graph.library_modules().len(), 1);
}

#[test]
fn ui_module_type_follows_default_placement() {
    let manifest = |mesh: &str| {
        ModuleManifest::from_json_str(&format!(
            r#"{{"name":"@me/widget","version":"1.0.0","mesh":{{"apiVersion":"0.1",{mesh}}}}}"#
        ))
        .unwrap()
    };
    let embedded = manifest(r#""kind":"ui","entry":"main.mesh""#);
    assert!(!embedded.mesh.has_default_placement());
    assert_eq!(embedded.mesh.module_type(), ModuleType::Component);
    assert!(embedded.mesh.provides.layout.is_empty());
    assert!(embedded.mesh.kind.is_mountable_root());

    let surface = manifest(r#""kind":"ui","entry":"main.mesh","surface":{"anchor":"top"}"#);
    assert!(surface.mesh.has_default_placement());
    assert_eq!(surface.mesh.module_type(), ModuleType::Surface);
    assert_eq!(surface.mesh.provides.layout[0].entrypoint, "main.mesh");

    let fonts = manifest(r#""kind":"font-pack""#);
    assert_eq!(fonts.mesh.module_type(), ModuleType::FontPack);
    assert!(!fonts.mesh.has_default_placement());
}

#[test]
fn retired_frontend_and_component_kinds_reject_with_a_migration_diagnostic() {
    for kind in ["frontend", "component"] {
        let error = ModuleManifest::from_json_str(&format!(
            r#"{{"name":"@me/widget","version":"1.0.0","mesh":{{"apiVersion":"0.1","kind":"{kind}","entry":"main.mesh"}}}}"#
        ))
        .unwrap_err();
        let ModuleManifestError::Diagnostic { diagnostic } = error else {
            panic!("expected a migration diagnostic for {kind}: {error}");
        };
        assert_eq!(diagnostic.field_path.as_deref(), Some("mesh.kind"));
        assert!(diagnostic.message.contains(kind), "{}", diagnostic.message);
        assert!(
            diagnostic.suggested_action.contains("\"kind\": \"ui\""),
            "{}",
            diagnostic.suggested_action
        );
    }
}

#[test]
fn installed_module_graph_rejects_root_module_without_loaded_package() {
    let root = root_with_modules(&[("@mesh/missing", ModuleKind::Ui)], &[], None);
    assert!(InstalledModuleGraph::from_parts(root, vec![]).is_err());
}

#[test]
fn installed_module_graph_blocks_a_frontend_with_a_missing_required_module() {
    let mut dependencies = MeshDependencies::default();
    dependencies.modules.insert(
        "@mesh/missing".into(),
        crate::manifest::DependencySpec::Simple(">=1.0.0".into()),
    );
    let frontend = loaded_module(
        "@mesh/frontend",
        ModuleKind::Ui,
        dependencies,
        vec![],
        MeshContributes::default(),
    );
    let root = root_with_modules(&[("@mesh/frontend", ModuleKind::Ui)], &[], None);

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(!graph.module("@mesh/frontend").unwrap().enabled);
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/frontend"
            && diagnostic.status == "missing_required_module_dependency"
    }));
}

#[test]
fn installed_module_graph_keeps_an_optional_module_dependency_degraded() {
    let mut dependencies = MeshDependencies::default();
    dependencies.modules.insert(
        "@mesh/optional".into(),
        crate::manifest::DependencySpec::Detailed {
            version: ">=1.0.0".into(),
            optional: Some(true),
        },
    );
    let frontend = loaded_module(
        "@mesh/frontend",
        ModuleKind::Ui,
        dependencies,
        vec![],
        MeshContributes::default(),
    );
    let root = root_with_modules(&[("@mesh/frontend", ModuleKind::Ui)], &[], None);

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(graph.module("@mesh/frontend").unwrap().enabled);
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/frontend"
            && diagnostic.status == "optional_module_dependency_missing"
    }));
}

#[test]
fn installed_module_graph_blocks_required_consumers_from_incompatible_provider_versions() {
    let mut frontend_dependencies = MeshDependencies::default();
    frontend_dependencies
        .backend
        .insert("mesh.example".into(), ">=2.0.0".into());
    let frontend = loaded_module(
        "@mesh/frontend",
        ModuleKind::Ui,
        frontend_dependencies,
        vec![],
        MeshContributes::default(),
    );
    let interface = interface_module(
        "@mesh/example-interface",
        "mesh.example",
        "example",
        InterfaceRelationship::Base,
        None,
    );
    let backend = loaded_module(
        "@mesh/backend",
        ModuleKind::Backend,
        MeshDependencies::default(),
        vec![MeshProvidesDeclaration {
            interface: "mesh.example".into(),
            version: Some("1.0".into()),
            base_module: Some("@mesh/example-interface".into()),
            provider: Some("example".into()),
            label: None,
            priority: 100,
            features: Vec::new(),
            demand: Default::default(),
        }],
        MeshContributes::default(),
    );
    let root = root_with_modules(
        &[
            ("@mesh/frontend", ModuleKind::Ui),
            ("@mesh/example-interface", ModuleKind::Interface),
            ("@mesh/backend", ModuleKind::Backend),
        ],
        &[("mesh.example", "@mesh/backend")],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend, interface, backend]).unwrap();

    assert!(!graph.module("@mesh/frontend").unwrap().enabled);
    assert_eq!(
        graph
            .active_provider("mesh.example")
            .map(|provider| provider.module_id.as_str()),
        Some("@mesh/backend"),
        "once its incompatible consumer is blocked, the selected provider serves the rest"
    );
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/frontend"
            && diagnostic.status == "interface_dependency_blocked"
    }));
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/frontend"
            && diagnostic.status == "required_interface_version_mismatch"
    }));
}

fn interface_blocking_fixture(
    requirement: &str,
) -> (RootModuleGraphManifest, Vec<LoadedModuleManifest>) {
    let requires = |module: &mut LoadedModuleManifest, dependency: &str| {
        std::sync::Arc::make_mut(&mut module.manifest)
            .mesh
            .dependencies
            .modules
            .insert(
                dependency.into(),
                serde_json::from_value(serde_json::json!(">=0.1.0")).unwrap(),
            );
    };
    let module = |name: &str, kind: ModuleKind| {
        loaded_module(
            name,
            kind,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        )
    };
    let mut frontend_dependencies = MeshDependencies::default();
    frontend_dependencies
        .backend
        .insert("mesh.example".into(), requirement.into());
    let mut frontend = loaded_module(
        "@mesh/frontend",
        ModuleKind::Ui,
        frontend_dependencies,
        vec![],
        MeshContributes::default(),
    );
    requires(&mut frontend, "@mesh/shared");
    requires(&mut frontend, "@mesh/frontend-only");
    let mut dependent = module("@mesh/dependent", ModuleKind::Ui);
    requires(&mut dependent, "@mesh/frontend");
    let mut unrelated = module("@mesh/unrelated", ModuleKind::Ui);
    requires(&mut unrelated, "@mesh/shared");
    let interface = interface_module(
        "@mesh/example-interface",
        "mesh.example",
        "example",
        InterfaceRelationship::Base,
        None,
    );
    let backend = loaded_module(
        "@mesh/backend",
        ModuleKind::Backend,
        MeshDependencies::default(),
        vec![MeshProvidesDeclaration {
            interface: "mesh.example".into(),
            version: Some("1.0".into()),
            base_module: Some("@mesh/example-interface".into()),
            provider: Some("example".into()),
            label: None,
            priority: 100,
            features: Vec::new(),
            demand: Default::default(),
        }],
        MeshContributes::default(),
    );
    let mut root = root_with_modules(
        &[
            ("@mesh/frontend", ModuleKind::Ui),
            ("@mesh/dependent", ModuleKind::Ui),
            ("@mesh/unrelated", ModuleKind::Ui),
            ("@mesh/shared", ModuleKind::Library),
            ("@mesh/frontend-only", ModuleKind::Library),
            ("@mesh/example-interface", ModuleKind::Interface),
            ("@mesh/backend", ModuleKind::Backend),
        ],
        &[("mesh.example", "@mesh/backend")],
        None,
    );
    for inferred in ["@mesh/shared", "@mesh/frontend-only"] {
        root.modules.get_mut(inferred).unwrap().enabled = false;
    }

    (
        root,
        vec![
            frontend,
            dependent,
            unrelated,
            module("@mesh/shared", ModuleKind::Library),
            module("@mesh/frontend-only", ModuleKind::Library),
            interface,
            backend,
        ],
    )
}

#[test]
fn profile_inference_retires_dependencies_of_an_interface_blocked_root() {
    let (mut root, modules) = interface_blocking_fixture(">=1.0.0");
    let mut profile = ShellProfile::default();
    for id in ["@mesh/frontend", "@mesh/dependent", "@mesh/unrelated"] {
        profile.roots.insert(
            format!("{id}#default"),
            ProfileRootInstance {
                module: id.into(),
                ..Default::default()
            },
        );
    }
    let manifests = modules.iter().map(|m| &*m.manifest).collect::<Vec<_>>();
    let mut activation = super::super::profile::ProfileActivation::default();
    profile
        .apply_activation(&mut root, &manifests, Some(&mut activation))
        .unwrap();
    assert!(root.modules["@mesh/frontend-only"].enabled);
    assert!(root.modules["@mesh/example-interface"].enabled);
    assert!(root.modules["@mesh/backend"].enabled);

    // Inference sees a compatible sole provider. Its provenance becomes
    // known only after profile activation has constructed that closure.
    let provenance = std::collections::BTreeMap::from([(
        "@mesh/backend".into(),
        TrustAssessment::rejected(TrustTier::Verified, "invalid signature".into()),
    )]);
    let graph = InstalledModuleGraph::from_parts_with_provenance(
        root,
        modules,
        CompositionContext::default(),
        provenance,
        Some(&activation),
    )
    .unwrap();
    assert!(graph.diagnostics().iter().any(|d| {
        d.module_id == "@mesh/frontend" && d.status == "interface_dependency_blocked"
    }));
    for id in [
        "@mesh/frontend",
        "@mesh/dependent",
        "@mesh/frontend-only",
        "@mesh/example-interface",
        "@mesh/backend",
    ] {
        assert!(!graph.module(id).unwrap().enabled, "{id}");
    }
    for id in ["@mesh/shared", "@mesh/unrelated"] {
        assert!(graph.module(id).unwrap().enabled, "{id}");
    }
}

#[test]
fn interface_blocking_propagates_through_the_module_dependency_closure() {
    let (root, modules) = interface_blocking_fixture(">=2.0.0");
    let graph = InstalledModuleGraph::from_parts(root, modules).unwrap();
    let enabled = |id: &str| graph.module(id).unwrap().enabled;
    assert!(!enabled("@mesh/frontend"));
    assert!(
        !enabled("@mesh/dependent"),
        "a module requiring a blocked root is blocked"
    );
    assert!(
        !enabled("@mesh/frontend-only"),
        "a dependency nothing active needs retires"
    );
    assert!(
        enabled("@mesh/shared"),
        "a dependency an active module needs stays"
    );
    assert!(enabled("@mesh/unrelated"));
    let has = |module_id: &str, status: &str| {
        graph
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.module_id == module_id && diagnostic.status == status)
    };
    assert!(has("@mesh/frontend", "interface_dependency_blocked"));
    assert!(!has("@mesh/frontend", "module_dependency_blocked"));
    assert!(has("@mesh/dependent", "module_dependency_blocked"));
}

#[test]
fn installed_module_graph_rejects_provider_versions_that_do_not_match_the_contract() {
    let mut frontend_dependencies = MeshDependencies::default();
    frontend_dependencies
        .backend
        .insert("mesh.example".into(), ">=1.0.0".into());
    let frontend = loaded_module(
        "@mesh/frontend",
        ModuleKind::Ui,
        frontend_dependencies,
        vec![],
        MeshContributes::default(),
    );
    let interface = interface_module(
        "@mesh/example-interface",
        "mesh.example",
        "example",
        InterfaceRelationship::Base,
        None,
    );
    let backend = loaded_module(
        "@mesh/backend",
        ModuleKind::Backend,
        MeshDependencies::default(),
        vec![MeshProvidesDeclaration {
            interface: "mesh.example".into(),
            version: Some("2.0".into()),
            base_module: Some("@mesh/example-interface".into()),
            provider: Some("example".into()),
            label: None,
            priority: 100,
            features: Vec::new(),
            demand: Default::default(),
        }],
        MeshContributes::default(),
    );
    let root = root_with_modules(
        &[
            ("@mesh/frontend", ModuleKind::Ui),
            ("@mesh/example-interface", ModuleKind::Interface),
            ("@mesh/backend", ModuleKind::Backend),
        ],
        &[("mesh.example", "@mesh/backend")],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend, interface, backend]).unwrap();

    assert!(!graph.module("@mesh/frontend").unwrap().enabled);
    assert!(graph.active_provider("mesh.example").is_none());
    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/frontend"
            && diagnostic.status == "required_interface_version_mismatch"
    }));
}

#[test]
fn installed_module_graph_exposes_frontend_backend_requirements() {
    let mut deps = MeshDependencies::default();
    deps.backend.insert("mesh.audio".into(), ">=1.0.0".into());
    deps.backend.insert("mesh.network".into(), ">=1.0.0".into());
    deps.backend.insert("mesh.power".into(), ">=1.0.0".into());
    let mut modules = audio_modules();
    modules.push(loaded_module(
        "@mesh/quick-settings",
        ModuleKind::Ui,
        deps,
        vec![],
        MeshContributes::default(),
    ));
    let root = root_with_modules(
        &[
            ("@mesh/quick-settings", ModuleKind::Ui),
            ("@mesh/pipewire-audio", ModuleKind::Backend),
            ("@mesh/pulseaudio-audio", ModuleKind::Backend),
        ],
        &[("mesh.audio", "@mesh/pipewire-audio")],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, modules).unwrap();
    let requirements = graph
        .requirements_for_frontend("@mesh/quick-settings")
        .unwrap();
    assert!(requirements.backend.contains_key("mesh.audio"));
    assert!(requirements.backend.contains_key("mesh.network"));
    assert!(requirements.backend.contains_key("mesh.power"));
}

#[test]
fn installed_module_graph_keeps_provider_interface_and_frontend_requirements_separate() {
    let mut deps = MeshDependencies::default();
    deps.backend.insert("mesh.example".into(), ">=1.0.0".into());

    let mut interface = interface_module(
        "@mesh/example-interface",
        "mesh.example",
        "example",
        InterfaceRelationship::Base,
        None,
    );
    std::sync::Arc::make_mut(&mut interface.manifest)
        .mesh
        .implements
        .push(MeshProvidesDeclaration {
            interface: "mesh.example".into(),
            version: None,
            base_module: None,
            provider: Some("interface-owned-provider".into()),
            label: None,
            priority: 200,
            features: Vec::new(),
            demand: Default::default(),
        });

    let modules = vec![
        loaded_module(
            "@mesh/example-widget",
            ModuleKind::Ui,
            deps,
            vec![],
            MeshContributes::default(),
        ),
        loaded_module(
            "@mesh/example-backend",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "mesh.example".into(),
                version: None,
                base_module: Some("@mesh/example-interface".into()),
                provider: Some("example".into()),
                label: Some(crate::manifest::LocalizedText::Literal(
                    "Example".to_string(),
                )),
                priority: 100,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        ),
        interface,
    ];
    let root = root_with_modules(
        &[
            ("@mesh/example-widget", ModuleKind::Ui),
            ("@mesh/example-backend", ModuleKind::Backend),
            ("@mesh/example-interface", ModuleKind::Interface),
        ],
        &[("mesh.example", "@mesh/example-backend")],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, modules).unwrap();
    assert!(graph.declared_interface("mesh.example").is_some());

    let providers = graph.backend_providers_for_interface("mesh.example");
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].module_id, "@mesh/example-backend");
    assert_eq!(providers[0].provider.as_deref(), Some("example"));

    let requirements = graph
        .requirements_for_frontend("@mesh/example-widget")
        .unwrap();
    assert_eq!(
        requirements.backend.get("mesh.example").map(String::as_str),
        Some(">=1.0.0")
    );
    assert!(
        graph
            .requirements_for_frontend("@mesh/example-backend")
            .is_none()
    );
}

#[test]
fn provider_capability_metadata_comes_only_from_backend_manifest() {
    let mut deps = MeshDependencies::default();
    deps.backend.insert("mesh.example".into(), ">=1.0.0".into());

    let frontend = loaded_module(
        "@mesh/example-widget",
        ModuleKind::Ui,
        deps,
        vec![],
        MeshContributes::default(),
    );
    let mut backend = loaded_module(
        "@mesh/example-backend",
        ModuleKind::Backend,
        MeshDependencies::default(),
        vec![MeshProvidesDeclaration {
            interface: "mesh.example".into(),
            version: Some("1.2.0".into()),
            base_module: Some("@mesh/example-interface".into()),
            provider: Some("example".into()),
            label: Some(crate::manifest::LocalizedText::Literal(
                "Example".to_string(),
            )),
            priority: 100,
            features: Vec::new(),
            demand: Default::default(),
        }],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut backend.manifest).mesh.capabilities.required = vec!["service.example.read".into()];
    std::sync::Arc::make_mut(&mut backend.manifest).mesh.capabilities.optional = vec!["service.example.control".into()];

    let root = root_with_modules(
        &[
            ("@mesh/example-widget", ModuleKind::Ui),
            ("@mesh/example-backend", ModuleKind::Backend),
        ],
        &[("mesh.example", "@mesh/example-backend")],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, typed(vec![frontend, backend])).unwrap();
    let provider = graph.active_provider("mesh.example").unwrap();
    assert_eq!(provider.version.as_deref(), Some("1.2.0"));
    assert_eq!(
        provider.base_module.as_deref(),
        Some("@mesh/example-interface")
    );
    assert_eq!(provider.provider.as_deref(), Some("example"));
    assert_eq!(
        provider.required_capabilities,
        vec!["service.example.read".to_string()]
    );
    assert_eq!(
        provider.optional_capabilities,
        vec!["service.example.control".to_string()]
    );
}

#[test]
fn installed_module_graph_routes_generic_interface_provider_without_service_branch() {
    let backend = loaded_module(
        "@mesh/example-backend",
        ModuleKind::Backend,
        MeshDependencies::default(),
        vec![MeshProvidesDeclaration {
            interface: "mesh.example.alt".into(),
            version: Some("1.0.0".into()),
            base_module: None,
            provider: Some("example-alt".into()),
            label: Some(crate::manifest::LocalizedText::Literal(
                "Example Alt".to_string(),
            )),
            priority: 25,
            features: Vec::new(),
            demand: Default::default(),
        }],
        MeshContributes::default(),
    );
    let root = root_with_modules(
        &[("@mesh/example-backend", ModuleKind::Backend)],
        &[("mesh.example.alt", "@mesh/example-backend")],
        None,
    );

    let graph = InstalledModuleGraph::from_parts(root, typed(vec![backend])).unwrap();
    let provider = graph.active_provider("mesh.example.alt").unwrap();
    assert_eq!(provider.module_id, "@mesh/example-backend");
    assert_eq!(provider.provider.as_deref(), Some("example-alt"));
    assert_eq!(
        graph
            .backend_providers_for_interface("mesh.example.alt")
            .len(),
        1
    );
    assert!(
        graph
            .backend_providers_for_interface("mesh.audio")
            .is_empty()
    );
}

#[test]
fn installed_module_graph_keeps_multiple_audio_providers() {
    let root = root_with_modules(
        &[
            ("@mesh/pipewire-audio", ModuleKind::Backend),
            ("@mesh/pulseaudio-audio", ModuleKind::Backend),
        ],
        &[],
        None,
    );
    let graph = InstalledModuleGraph::from_parts(root, audio_modules()).unwrap();
    assert_eq!(graph.backend_providers_for_interface("mesh.audio").len(), 2);
}

#[test]
fn installed_module_graph_records_interface_guidance_for_independent_domain_peer() {
    let root = root_with_modules(
        &[
            ("@mesh/audio-interface", ModuleKind::Interface),
            ("@alice/audio-mixer-interface", ModuleKind::Interface),
        ],
        &[],
        None,
    );
    let graph = InstalledModuleGraph::from_parts(
        root,
        vec![
            interface_module(
                "@mesh/audio-interface",
                "mesh.audio",
                "audio",
                InterfaceRelationship::Base,
                None,
            ),
            interface_module(
                "@alice/audio-mixer-interface",
                "alice.audio-mixer",
                "audio",
                InterfaceRelationship::Independent,
                None,
            ),
        ],
    )
    .unwrap();

    let guidance = graph.interface_guidance();
    assert_eq!(guidance.len(), 1);
    assert_eq!(guidance[0].status, "consider_extending_base_interface");
    assert_eq!(guidance[0].interface, "alice.audio-mixer");
    assert_eq!(guidance[0].recommended_base, "mesh.audio");
    assert_eq!(
        graph
            .declared_interface("alice.audio-mixer")
            .unwrap()
            .relationship,
        InterfaceRelationship::Independent
    );
}

#[test]
fn installed_module_graph_interface_guidance_ignores_declared_interface_extension() {
    let root = root_with_modules(
        &[
            ("@mesh/audio-interface", ModuleKind::Interface),
            ("@alice/audio-streams-interface", ModuleKind::Interface),
        ],
        &[],
        None,
    );
    let graph = InstalledModuleGraph::from_parts(
        root,
        vec![
            interface_module(
                "@mesh/audio-interface",
                "mesh.audio",
                "audio",
                InterfaceRelationship::Base,
                None,
            ),
            interface_module(
                "@alice/audio-streams-interface",
                "alice.audio-streams",
                "audio",
                InterfaceRelationship::Extension,
                Some("mesh.audio"),
            ),
        ],
    )
    .unwrap();

    assert!(graph.interface_guidance().is_empty());
    let declared = graph.declared_interface("alice.audio-streams").unwrap();
    assert_eq!(declared.extends.as_deref(), Some("mesh.audio"));
    assert_eq!(declared.relationship, InterfaceRelationship::Extension);
}

#[test]
fn installed_module_graph_returns_explicit_active_provider() {
    let root = root_with_modules(
        &[
            ("@mesh/pipewire-audio", ModuleKind::Backend),
            ("@mesh/pulseaudio-audio", ModuleKind::Backend),
        ],
        &[("mesh.audio", "@mesh/pipewire-audio")],
        None,
    );
    let graph = InstalledModuleGraph::from_parts(root, audio_modules()).unwrap();
    assert_eq!(
        graph.active_provider("mesh.audio").unwrap().module_id,
        "@mesh/pipewire-audio"
    );
}

#[test]
fn installed_module_graph_auto_selects_sole_provider() {
    // No explicit `providers` entry, exactly one enabled implementer.
    let root = root_with_modules(&[("@mesh/pipewire-audio", ModuleKind::Backend)], &[], None);
    let modules = vec![audio_modules().remove(0)];
    let graph = InstalledModuleGraph::from_parts(root, modules).unwrap();
    assert_eq!(
        graph.active_provider("mesh.audio").unwrap().module_id,
        "@mesh/pipewire-audio"
    );
}

#[test]
fn installed_module_graph_does_not_auto_select_among_multiple_providers() {
    // Two implementers and no explicit selection: the choice stays unresolved.
    let root = root_with_modules(
        &[
            ("@mesh/pipewire-audio", ModuleKind::Backend),
            ("@mesh/pulseaudio-audio", ModuleKind::Backend),
        ],
        &[],
        None,
    );
    let graph = InstalledModuleGraph::from_parts(root, audio_modules()).unwrap();
    assert!(graph.active_provider("mesh.audio").is_none());
    assert_eq!(graph.backend_providers_for_interface("mesh.audio").len(), 2);
}

#[test]
fn installed_module_graph_requires_a_typed_contract_for_every_provider() {
    // A standalone backend implementing an interface nothing declares is
    // never activated: every runnable service has an explicit typed contract.
    let cputemp = || {
        loaded_module(
            "@me/cputemp-backend",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "me.cputemp".into(),
                version: Some("1.0".into()),
                base_module: None,
                provider: Some("lmsensors".into()),
                label: None,
                priority: 100,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        )
    };
    let root = || root_with_modules(&[("@me/cputemp-backend", ModuleKind::Backend)], &[], None);

    let untyped = InstalledModuleGraph::from_parts(root(), vec![cputemp()]).unwrap();
    assert!(untyped.active_provider("me.cputemp").is_none());
    assert!(untyped.diagnostics().iter().any(|diagnostic| {
        diagnostic.status == "missing_interface_contract"
            && diagnostic.module_id == "@me/cputemp-backend"
    }));

    // The same backend with an inline declaration needs no interface module.
    let typed =
        InstalledModuleGraph::from_parts(root(), vec![with_inline_contracts(cputemp())]).unwrap();
    assert_eq!(
        typed.active_provider("me.cputemp").unwrap().module_id,
        "@me/cputemp-backend"
    );
    assert!(typed.diagnostics().iter().all(|diagnostic| {
        diagnostic.status != "missing_interface_contract"
            && diagnostic.status != "missing_provider_interface_module_dependency"
    }));
}

#[test]
fn installed_module_graph_rejects_unknown_active_provider() {
    let root = root_with_modules(
        &[("@mesh/pipewire-audio", ModuleKind::Backend)],
        &[("mesh.audio", "@mesh/missing")],
        None,
    );
    let modules = vec![audio_modules().remove(0)];
    assert!(InstalledModuleGraph::from_parts(root, modules).is_err());
}

#[test]
fn installed_module_graph_rejects_active_provider_interface_mismatch() {
    let root = root_with_modules(
        &[("@mesh/network", ModuleKind::Backend)],
        &[("mesh.audio", "@mesh/network")],
        None,
    );
    let network = loaded_module(
        "@mesh/network",
        ModuleKind::Backend,
        MeshDependencies::default(),
        vec![MeshProvidesDeclaration {
            interface: "mesh.network".into(),
            version: None,
            base_module: None,
            provider: Some("networkmanager".into()),
            label: Some(crate::manifest::LocalizedText::Literal(
                "NetworkManager".to_string(),
            )),
            priority: 100,
            features: Vec::new(),
            demand: Default::default(),
        }],
        MeshContributes::default(),
    );
    assert!(InstalledModuleGraph::from_parts(root, vec![network]).is_err());
}

#[test]
fn installed_module_graph_resolves_layout_entrypoint() {
    let contributes = MeshContributes {
        layout: vec![LayoutContribution {
            id: "main".into(),
            entrypoint: "src/main.mesh".into(),
            label: None,
        }],
        ..MeshContributes::default()
    };
    let root = root_with_modules(
        &[("@mesh/panel", ModuleKind::Ui)],
        &[],
        Some("@mesh/panel:main"),
    );
    let graph = InstalledModuleGraph::from_parts(
        root,
        vec![loaded_module(
            "@mesh/panel",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            contributes,
        )],
    )
    .unwrap();
    let entrypoint = graph.layout_entrypoint().unwrap();
    assert_eq!(entrypoint.module_id, "@mesh/panel");
    assert_eq!(entrypoint.entrypoint_id, "main");
    assert_eq!(entrypoint.path, "src/main.mesh");
}

#[test]
fn installed_module_graph_indexes_theme_icon_font_i18n_contributions() {
    let mut modes = HashMap::new();
    modes.insert("dark".into(), "themes/dark/theme.css".into());
    let theme_contributes = MeshContributes {
        themes: vec![ThemeContribution {
            token_contract: Some("1.0".into()),
            id: "mesh-default".into(),
            label: Some(crate::manifest::LocalizedText::Literal(
                "MESH Default".to_string(),
            )),
            modes,
            default_mode: Some("dark".into()),
            mode_metadata: HashMap::new(),
            recommends: Default::default(),
            extends: None,
            context: None,
        }],
        ..MeshContributes::default()
    };
    let icon_contributes = MeshContributes {
        icons: vec![IconContribution::Path(PathContribution {
            id: "material".into(),
            path: "icons".into(),
            label: None,
        })],
        ..MeshContributes::default()
    };
    let font_contributes = MeshContributes {
        fonts: vec![PathContribution {
            id: "inter".into(),
            path: "fonts".into(),
            label: None,
        }],
        ..MeshContributes::default()
    };
    let i18n_contributes = MeshContributes {
        i18n: vec![I18nContribution {
            id: "en".into(),
            locale: "en".into(),
            path: "i18n/en.json".into(),
            module: Some("@mesh/example-widget".into()),
        }],
        ..MeshContributes::default()
    };
    let root = root_with_modules(
        &[
            ("@mesh/theme", ModuleKind::Theme),
            ("@mesh/icons", ModuleKind::IconPack),
            ("@mesh/fonts", ModuleKind::FontPack),
            ("@mesh/lang-en", ModuleKind::LanguagePack),
        ],
        &[],
        None,
    );
    let graph = InstalledModuleGraph::from_parts(
        root,
        vec![
            loaded_module(
                "@mesh/theme",
                ModuleKind::Theme,
                MeshDependencies::default(),
                vec![],
                theme_contributes,
            ),
            loaded_module(
                "@mesh/icons",
                ModuleKind::IconPack,
                MeshDependencies::default(),
                vec![],
                icon_contributes,
            ),
            loaded_module(
                "@mesh/fonts",
                ModuleKind::FontPack,
                MeshDependencies::default(),
                vec![],
                font_contributes,
            ),
            loaded_module(
                "@mesh/lang-en",
                ModuleKind::LanguagePack,
                MeshDependencies::default(),
                vec![],
                i18n_contributes,
            ),
        ],
    )
    .unwrap();
    assert_eq!(graph.contributed_themes().len(), 1);
    assert_eq!(graph.contributed_icons().len(), 1);
    assert_eq!(graph.contributed_fonts().len(), 1);
    assert_eq!(graph.contributed_i18n().len(), 1);
    let theme_catalog = graph.theme_catalog();
    assert_eq!(theme_catalog.len(), 1);
    let theme = theme_catalog
        .get("@mesh/theme:mesh-default")
        .expect("graph-scoped theme descriptor");
    assert_eq!(theme.owner_module, "@mesh/theme");
    assert_eq!(theme.default_mode, "dark");
    assert_eq!(
        theme.default_source().relative_path(),
        std::path::Path::new("themes/dark/theme.css")
    );
}

#[test]
fn installed_module_graph_indexes_library_contributions() {
    let contributes = MeshContributes {
        libraries: vec![LibraryContribution {
            namespace: "@mesh/backend-kit".into(),
            path: "lib".into(),
        }],
        ..MeshContributes::default()
    };
    let root = root_with_modules(&[("@mesh/backend-kit", ModuleKind::Library)], &[], None);
    let graph = InstalledModuleGraph::from_parts(
        root,
        vec![loaded_module(
            "@mesh/backend-kit",
            ModuleKind::Library,
            MeshDependencies::default(),
            vec![],
            contributes,
        )],
    )
    .unwrap();

    assert_eq!(graph.library_modules().len(), 1);
    assert_eq!(graph.contributed_libraries().len(), 1);
    let library = &graph.contributed_libraries()[0];
    assert_eq!(library.module_id, "@mesh/backend-kit");
    assert_eq!(library.namespace, "@mesh/backend-kit");
    assert_eq!(library.path, "lib");
    assert_eq!(
        library.source.scoped_id,
        "@mesh/backend-kit:@mesh/backend-kit"
    );
}

#[test]
fn installed_module_graph_rejects_library_path_escape() {
    let contributes = MeshContributes {
        libraries: vec![LibraryContribution {
            namespace: "@mesh/backend-kit".into(),
            path: "../lib".into(),
        }],
        ..MeshContributes::default()
    };
    let root = root_with_modules(&[("@mesh/backend-kit", ModuleKind::Library)], &[], None);
    let result = InstalledModuleGraph::from_parts(
        root,
        vec![loaded_module(
            "@mesh/backend-kit",
            ModuleKind::Library,
            MeshDependencies::default(),
            vec![],
            contributes,
        )],
    );

    assert!(result.is_err());
}

#[test]
fn installed_module_graph_rejects_contribution_path_escape() {
    let contributes = MeshContributes {
        icons: vec![IconContribution::Path(PathContribution {
            id: "bad".into(),
            path: "../outside.json".into(),
            label: None,
        })],
        ..MeshContributes::default()
    };
    let root = root_with_modules(&[("@mesh/icons", ModuleKind::IconPack)], &[], None);
    assert!(
        InstalledModuleGraph::from_parts(
            root,
            vec![loaded_module(
                "@mesh/icons",
                ModuleKind::IconPack,
                MeshDependencies::default(),
                vec![],
                contributes,
            )]
        )
        .is_err()
    );
}

#[test]
fn a_composition_without_a_profile_switcher_is_diagnosed() {
    let composition = CompositionContext {
        composition_module: Some("@mesh/comp".into()),
        ..CompositionContext::default()
    };
    let bar = |capabilities: &[&str]| {
        let mut bar = loaded_module(
            "@mesh/bar",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        );
        std::sync::Arc::make_mut(&mut bar.manifest).mesh.capabilities.required =
            capabilities.iter().map(|capability| capability.to_string()).collect();
        bar
    };
    let lacks_switcher = |graph: &InstalledModuleGraph| {
        graph.diagnostics().iter().any(|diagnostic| {
            diagnostic.module_id == "@mesh/comp"
                && diagnostic.status == "composition_without_profile_switcher"
        })
    };
    let root = || root_with_modules(&[("@mesh/bar", ModuleKind::Ui)], &[], None);

    let graph = InstalledModuleGraph::from_parts_with_composition(
        root(),
        vec![bar(&["theme.read"])],
        composition.clone(),
    )
    .unwrap();
    assert!(lacks_switcher(&graph));

    let graph = InstalledModuleGraph::from_parts_with_composition(
        root(),
        vec![bar(&["service.packages.control"])],
        composition,
    )
    .unwrap();
    assert!(!lacks_switcher(&graph));

    let graph = InstalledModuleGraph::from_parts(root(), vec![bar(&[])]).unwrap();
    assert!(!lacks_switcher(&graph), "legacy graphs have no composition to check");
}

#[test]
fn approval_only_changes_trigger_reconciliation_for_active_modules() {
    let graph = |enabled, approvals: &[&str]| {
        let mut root = root_with_modules(&[("@me/front", ModuleKind::Ui)], &[], None);
        root.modules.get_mut("@me/front").unwrap().enabled = enabled;
        if !approvals.is_empty() {
            root.capability_approvals.insert(
                "@me/front".to_owned(),
                approvals.iter().map(|value| value.to_string()).collect(),
            );
        }
        let module = loaded_module(
            "@me/front",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        );
        InstalledModuleGraph::from_parts(root, vec![module]).unwrap()
    };
    let allowed = graph(true, &["locale.read", "theme.read"]);
    let denied = graph(true, &[]);
    assert_eq!(allowed.diff(&denied).updated_modules, vec!["@me/front"]);
    assert!(allowed.affects_active_composition(&denied));
    assert!(denied.affects_active_composition(&allowed));
    assert!(!allowed.affects_active_composition(&graph(true, &["theme.read", "locale.read"])));
    assert!(!graph(false, &["locale.read"]).affects_active_composition(&graph(false, &[])));
}

#[test]
fn inactive_module_changes_do_not_affect_the_active_composition() {
    let front = loaded_module(
        "@me/front",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    let idle = loaded_module(
        "@me/idle",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    let mut root = root_with_modules(&[("@me/front", ModuleKind::Ui)], &[], None);
    let before = InstalledModuleGraph::from_parts(root.clone(), vec![front.clone()]).unwrap();

    let mut inactive_root = root_with_modules(
        &[("@me/front", ModuleKind::Ui), ("@me/idle", ModuleKind::Ui)],
        &[],
        None,
    );
    inactive_root.modules.get_mut("@me/idle").unwrap().enabled = false;
    let added = InstalledModuleGraph::from_parts(
        inactive_root.clone(),
        vec![front.clone(), idle.clone()],
    )
    .unwrap();
    assert_eq!(before.diff(&added).added_modules, vec!["@me/idle"]);
    assert!(!before.affects_active_composition(&added));

    let mut edited_idle = idle.clone();
    std::sync::Arc::make_mut(&mut edited_idle.manifest).mesh.entry = Some("src/changed.mesh".into());
    let edited = InstalledModuleGraph::from_parts(inactive_root, vec![front.clone(), edited_idle])
        .unwrap();
    assert_eq!(added.diff(&edited).updated_modules, vec!["@me/idle"]);
    assert!(!added.affects_active_composition(&edited));

    let mut edited_front = front.clone();
    std::sync::Arc::make_mut(&mut edited_front.manifest).mesh.entry = Some("src/changed.mesh".into());
    let active_edit = InstalledModuleGraph::from_parts(root.clone(), vec![edited_front]).unwrap();
    assert!(before.affects_active_composition(&active_edit));

    root.modules.insert(
        "@me/idle".into(),
        InstalledModuleEntry {
            kind: ModuleKind::Ui,
            path: "modules/@me/idle".into(),
            enabled: true,
        },
    );
    let activated = InstalledModuleGraph::from_parts(root, vec![front, idle]).unwrap();
    assert!(before.affects_active_composition(&activated));
}

use super::super::*;
use super::common::*;

#[test]
fn graph_diagnostics_report_surface_accessibility_gaps() {
    let root = root_with_modules(&[("@mesh/surface", ModuleKind::Ui)], &[], None);
    let mut frontend = loaded_module(
        "@mesh/surface",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/surface"
            && diagnostic.status == "missing_frontend_accessibility"
            && diagnostic.message.contains("mesh.accessibility")
    }));
}

#[test]
fn graph_diagnostics_reject_layer_placement_on_a_window_surface() {
    // A window is placed by the compositor, so layer-only fields on one are a
    // contradiction in the manifest, not fields to quietly drop.
    let root = root_with_modules(&[("@mesh/window", ModuleKind::Ui)], &[], None);
    let mut frontend = loaded_module(
        "@mesh/window",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
    declare_frontend_surface_contract(&mut frontend);
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
        role: Some("window".into()),
        anchor: Some("right".into()),
        layer: Some("overlay".into()),
        keyboard_mode: Some("exclusive".into()),
        blur: Some(true),
        ..Default::default()
    });

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/window"
            && diagnostic.status == "surface_role_field_mismatch"
            && diagnostic.message.contains("anchor")
            && diagnostic.message.contains("layer")
            && diagnostic.message.contains("keyboardMode")
            && diagnostic.message.contains("blur")
    }));
}

#[test]
fn graph_diagnostics_reject_window_fields_on_a_layer_surface() {
    let root = root_with_modules(&[("@mesh/panel", ModuleKind::Ui)], &[], None);
    let mut frontend = loaded_module(
        "@mesh/panel",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
    declare_frontend_surface_contract(&mut frontend);
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
        anchor: Some("top".into()),
        title: Some(crate::manifest::LocalizedText::Literal("Panel".into())),
        app_id: Some("mesh.panel".into()),
        resizable: Some(false),
        decorations: Some("server".into()),
        ..Default::default()
    });

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.module_id == "@mesh/panel"
            && diagnostic.status == "surface_role_field_mismatch"
            && diagnostic.message.contains("title")
            && diagnostic.message.contains("appId")
            && diagnostic.message.contains("resizable")
            && diagnostic.message.contains("decorations")
    }));
}

#[test]
fn graph_diagnostics_accept_a_well_formed_window_surface() {
    let root = root_with_modules(&[("@mesh/window", ModuleKind::Ui)], &[], None);
    let mut frontend = loaded_module(
        "@mesh/window",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
    declare_frontend_surface_contract(&mut frontend);
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
        role: Some("window".into()),
        title: Some(crate::manifest::LocalizedText::Literal("Settings".into())),
        resizable: Some(false),
        ..Default::default()
    });

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(
        !graph
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.status == "surface_role_field_mismatch"),
        "window-only fields on a window must not be flagged"
    );
}

#[test]
fn an_auth_prompt_takes_no_placement_and_never_changes_role() {
    for (promotable, anchor, flagged) in [
        (None, None, false),
        (Some(true), None, true),
        (None, Some("top".to_string()), true),
    ] {
        let root = root_with_modules(&[("@mesh/prompt", ModuleKind::Ui)], &[], None);
        let mut frontend = loaded_module(
            "@mesh/prompt",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        );
        std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main =
            Some("src/main.mesh".into());
        declare_frontend_surface_contract(&mut frontend);
        std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout =
            Some(crate::manifest::SurfaceLayoutSection {
                role: Some("auth-prompt".into()),
                promotable,
                anchor,
                ..Default::default()
            });
        let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();
        let found = graph.diagnostics().iter().any(|diagnostic| {
            diagnostic.status == "surface_role_field_mismatch"
                && diagnostic.message.contains("auth-prompt")
        });
        assert_eq!(found, flagged, "{:?}", graph.diagnostics());
    }
}

#[test]
fn center_on_window_is_a_layer_field_unless_promotable() {
    for promotable in [false, true] {
        let root = root_with_modules(&[("@mesh/window", ModuleKind::Ui)], &[], None);
        let mut frontend = loaded_module(
            "@mesh/window",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        );
        std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
        declare_frontend_surface_contract(&mut frontend);
        std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
            role: Some("window".into()),
            center: Some(false),
            promotable: Some(promotable),
            ..Default::default()
        });
        let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();
        assert_eq!(
            graph.diagnostics().iter().any(|diagnostic| {
                diagnostic.status == "surface_role_field_mismatch"
                    && diagnostic.message.contains("center")
            }),
            !promotable
        );
    }
}

#[test]
fn graph_diagnostics_accept_both_roles_fields_on_a_promotable_surface() {
    // A promotable surface is realized as chrome *and* as a window at different
    // points in its life, so declaring both sets is the only way to describe it.
    // This is the one exemption from the role-mismatch rule, and it is explicit:
    // without `promotable`, the same manifest is still a contradiction.
    let root = root_with_modules(&[("@mesh/settings", ModuleKind::Ui)], &[], None);
    let mut frontend = loaded_module(
        "@mesh/settings",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
    declare_frontend_surface_contract(&mut frontend);
    let both_roles = crate::manifest::SurfaceLayoutSection {
        role: Some("layer".into()),
        promotable: Some(true),
        anchor: Some("right".into()),
        layer: Some("overlay".into()),
        keyboard_mode: Some("on_demand".into()),
        title: Some(crate::manifest::LocalizedText::Literal("Settings".into())),
        app_id: Some("mesh.settings".into()),
        ..Default::default()
    };
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(both_roles.clone());

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend.clone()]).unwrap();

    assert!(
        !graph
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.status == "surface_role_field_mismatch"),
        "a promotable surface may describe both of the roles it holds"
    );

    // The exemption is the flag, not the field combination.
    let root = root_with_modules(&[("@mesh/settings", ModuleKind::Ui)], &[], None);
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
        promotable: None,
        ..both_roles
    });
    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(
        graph
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.status == "surface_role_field_mismatch"),
        "the same manifest without `promotable` is still a contradiction"
    );
}

#[test]
fn graph_diagnostics_validate_each_surface_enum_with_canonical_values() {
    let cases = [
        (
            "role",
            crate::manifest::SurfaceLayoutSection {
                role: Some("windwo".into()),
                ..Default::default()
            },
        ),
        (
            "decorations",
            crate::manifest::SurfaceLayoutSection {
                decorations: Some("native".into()),
                ..Default::default()
            },
        ),
        (
            "anchor",
            crate::manifest::SurfaceLayoutSection {
                anchor: Some("centre".into()),
                ..Default::default()
            },
        ),
        (
            "layer",
            crate::manifest::SurfaceLayoutSection {
                layer: Some("front".into()),
                ..Default::default()
            },
        ),
        (
            "keyboard_mode",
            crate::manifest::SurfaceLayoutSection {
                keyboard_mode: Some("when_needed".into()),
                ..Default::default()
            },
        ),
    ];

    for (field, layout) in cases {
        let root = root_with_modules(&[("@mesh/surface", ModuleKind::Ui)], &[], None);
        let mut frontend = loaded_module(
            "@mesh/surface",
            ModuleKind::Ui,
            MeshDependencies::default(),
            vec![],
            MeshContributes::default(),
        );
        std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
        declare_frontend_surface_contract(&mut frontend);
        std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(layout);

        let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();
        let diagnostic = graph
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.status == "invalid_surface_enum")
            .unwrap_or_else(|| panic!("missing invalid enum diagnostic for {field}"));
        assert!(
            diagnostic
                .message
                .contains(&format!("mesh.surface.{field}"))
        );
        assert!(diagnostic.message.contains("expected one of"));
    }
}

#[test]
fn graph_diagnostics_use_the_canonical_role_parser_for_aliases() {
    let root = root_with_modules(&[("@mesh/window", ModuleKind::Ui)], &[], None);
    let mut frontend = loaded_module(
        "@mesh/window",
        ModuleKind::Ui,
        MeshDependencies::default(),
        vec![],
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.entrypoints.main = Some("src/main.mesh".into());
    declare_frontend_surface_contract(&mut frontend);
    std::sync::Arc::make_mut(&mut frontend.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
        role: Some(" TOPLEVEL ".into()),
        anchor: Some("right".into()),
        ..Default::default()
    });

    let graph = InstalledModuleGraph::from_parts(root, vec![frontend]).unwrap();

    assert!(graph.diagnostics().iter().any(|diagnostic| {
        diagnostic.status == "surface_role_field_mismatch"
            && diagnostic.message.contains("role \"window\"")
    }));
    assert!(
        !graph
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.status == "invalid_surface_enum")
    );
}

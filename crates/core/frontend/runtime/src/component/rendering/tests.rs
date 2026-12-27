use super::layer_surface_request_size;
use mesh_core_wayland::Edge;

#[test]
fn css_prop_coverage_keeps_inline_dynamic_and_projected_reads() {
    let reads = |body: &str| {
        let source =
            format!(r#"<props>{{ size = {{ type = "size", default = "12px" }} }}</props>{body}"#,);
        super::uses_instance_css_props(&mesh_core_component::parse_component(&source).unwrap())
    };
    assert!(!reads(r#"<template><text>{props.size}</text></template>"#));
    assert!(reads(
        r#"<template><box style="width: prop(size)" /></template>"#
    ));
    assert!(reads(
        r#"<template><box style:width={props.size} /></template>"#
    ));
    assert!(reads(r#"<template><box><slot /></box></template>"#));
    assert!(reads(
        r#"<template><box /></template><style>box { width: calc(2 * prop(size)); }</style>"#
    ));
}

#[test]
fn floating_side_surface_keeps_its_measured_height() {
    assert_eq!(
        layer_surface_request_size(Edge::Right, 0, false, true, false, (380, 220)),
        (380, 220)
    );
}

#[test]
fn docked_side_rail_spans_only_when_its_root_does() {
    assert_eq!(
        layer_surface_request_size(Edge::Left, 128, false, false, true, (128, 234)),
        (128, 0)
    );
    assert_eq!(
        layer_surface_request_size(Edge::Left, 128, false, false, false, (128, 234)),
        (128, 234)
    );
}

#[test]
fn top_surface_spans_only_when_its_root_does() {
    assert_eq!(
        layer_surface_request_size(Edge::Top, 48, false, true, false, (1920, 48)),
        (0, 48)
    );
    assert_eq!(
        layer_surface_request_size(Edge::Top, 0, false, false, false, (1336, 400)),
        (1336, 400)
    );
    assert_eq!(
        layer_surface_request_size(Edge::Bottom, 0, true, false, false, (1336, 400)),
        (0, 0)
    );
}

// The navigation bar embeds theme-selector and language-popover through its
// slot contributions, and those import bubble-options. Restyle (hover,
// animation frames) must keep that second-level module's rules, or its nodes
// fall back to theme defaults: grey padded buttons with the hidden icon shown.
#[test]
fn restyle_rules_follow_component_imports_transitively() {
    use super::super::FrontendSurfaceComponent;
    use super::super::catalog::FrontendCatalog;
    use mesh_core_module::lifecycle::ModuleInstance;
    use std::collections::HashMap;
    use std::path::PathBuf;

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let graph = mesh_core_module::package::load_authoring_snapshot(
        crate::component::testing::test_module_graph_path(),
    )
    .expect("shipped graph loads");
    let modules: HashMap<String, ModuleInstance> = std::fs::read_dir(root.join("modules/frontend"))
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let loaded = mesh_core_module::manifest::load_canonical_manifest(&entry.path()).ok()?;
            Some((
                loaded.manifest.package.id.clone(),
                ModuleInstance::new(loaded.manifest, entry.path(), loaded.path, loaded.source),
            ))
        })
        .collect();
    let catalog = FrontendCatalog::from_modules(&modules, Some(&graph)).unwrap();
    let navigation = catalog
        .module("@mesh/navigation-bar")
        .expect("navigation bar compiles")
        .clone();
    let mut component = FrontendSurfaceComponent::new_for_test(
        navigation.compiled,
        navigation.module_dir,
        catalog,
        mesh_core_service::ResolvedServiceCatalog::default(),
        std::sync::Arc::new(mesh_core_config::SettingsStore::default()),
    );

    let has_rule = |component: &mut FrontendSurfaceComponent, class: &str| {
        component
            .module_restyle_rules()
            .iter()
            .any(|rule| format!("{:?}", rule.selector).contains(class))
    };
    assert!(
        has_rule(&mut component, "language-popover-shell"),
        "direct contribution imports are restyled"
    );
    assert!(
        has_rule(&mut component, "bubble-option-hidden"),
        "bubble-options, imported by the popovers, must be restyled too"
    );
}

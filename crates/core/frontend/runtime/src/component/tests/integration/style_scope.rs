use super::*;
use crate::component::catalog::{
    FrontendCatalog, ResolvedExtensionPointContribution, contribution_entry_key,
    extension_point_key,
};
use mesh_core_diagnostics::Diagnostics;
use mesh_core_frontend::CompiledFrontendModule;
use mesh_core_frontend_shell_adapter::{ComponentContext, ComponentInput};
use mesh_core_render::PixelBuffer;
use mesh_core_theme::default_theme;

const HOST_ID: &str = "@test/scope-bar";
const POINT: &str = "test.scope.item";
const WIDTH: u32 = 240;
const HEIGHT: u32 = 40;

/// Declares an `ink` prop and colors its `.nav-button` with it.
const VOLUME: &str = r##"
<props>
{
    ink = { type = "color", default = "#ff0000" },
}
</props>
<template><button class="nav-button" aria-label="Volume" /></template>
<style>
    .nav-button { width: 40px; height: 30px; color: prop(ink); }
</style>
"##;

/// Uses the same class name with its own literal color and no props.
const SETTINGS: &str = r##"
<template><button class="nav-button" aria-label="Settings" /></template>
<style>
    .nav-button { width: 40px; height: 30px; color: #00ff00; }
    .nav-button:hover { width: 44px; }
</style>
"##;

fn compiled(module_id: &str, source: &str) -> CompiledFrontendModule {
    let mut manifest = minimal_test_manifest(module_id);
    manifest.package.module_type = mesh_core_module::ModuleType::Widget;
    CompiledFrontendModule {
        manifest,
        source_path: PathBuf::from(format!("{module_id}/src/main.mesh")),
        component: parse_component(source).unwrap().into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    }
}

/// A bar whose slot holds contributions from `(module id, source)` pairs, in
/// order, beside a host button that also uses `.nav-button`.
fn bar(contributions: &[(&str, &str)]) -> FrontendSurfaceComponent {
    let mut host_manifest = minimal_test_manifest(HOST_ID);
    host_manifest.hosted_extension_points.insert(
        POINT.into(),
        mesh_core_module::HostedExtensionPoint::default(),
    );
    let host = CompiledFrontendModule {
        manifest: host_manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(&format!(
            r##"<template><row class="bar"><button class="nav-button" aria-label="Host" /><slot extension-point="{POINT}"/></row></template>
<style>
    .bar {{ width: {WIDTH}px; height: {HEIGHT}px; }}
    .nav-button {{ width: 50px; height: 30px; color: #0000ff; }}
</style>"##
        ))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::from([(
            HOST_ID.into(),
            FrontendCatalogEntry {
                module_dir: PathBuf::from("."),
                compiled: host.clone().into(),
            },
        )]),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::from([(
            extension_point_key(HOST_ID, POINT),
            contributions
                .iter()
                .enumerate()
                .map(|(index, (module_id, _))| ResolvedExtensionPointContribution {
                    source_module_id: (*module_id).into(),
                    contribution_id: "item".into(),
                    order: index as i64,
                    props_fingerprint: crate::component::memo::slot_props_fingerprint(
                        &serde_json::Map::new(),
                    ),
                    props: serde_json::Map::new(),
                })
                .collect(),
        )]),
        extension_point_entries: contributions
            .iter()
            .map(|(module_id, source)| {
                (
                    contribution_entry_key(module_id, "item"),
                    compiled(module_id, source).into(),
                )
            })
            .collect(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        host,
        PathBuf::from("."),
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: HOST_ID.into(),
            surface_id: HOST_ID.into(),
            diagnostics: Diagnostics::new(HOST_ID),
        })
        .unwrap();
    component.visible = true;
    component
}

fn paint(component: &mut FrontendSurfaceComponent) {
    let mut buffer = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(WIDTH, HEIGHT),
            &mut buffer,
            1.0,
        )
        .unwrap();
}

fn button<'a>(node: &'a WidgetNode, label: &str) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::AriaLabel)
        .is_some_and(|value| value == label)
    {
        return Some(node);
    }
    node.children.iter().find_map(|child| button(child, label))
}

fn color(component: &FrontendSurfaceComponent, label: &str) -> (u8, u8, u8, u8) {
    let tree = component.last_tree.as_ref().unwrap();
    let node = button(tree, label).unwrap_or_else(|| panic!("no {label} button"));
    let color = node.computed_style.color;
    (color.r, color.g, color.b, color.a)
}

fn width(component: &FrontendSurfaceComponent, label: &str) -> f32 {
    let tree = component.last_tree.as_ref().unwrap();
    button(tree, label).unwrap().layout.width
}

/// Desk's invisible gear: two modules on one bar both style `.nav-button`.
/// Each module's rules, and the `prop()` values in them, stay on the nodes
/// that module authored, whichever order the rules are collected in, on the
/// first frame and after an interaction restyle.
#[test]
fn modules_sharing_a_class_keep_their_own_rules_and_props() {
    for order in [
        [("@test/volume", VOLUME), ("@test/settings", SETTINGS)],
        [("@test/settings", SETTINGS), ("@test/volume", VOLUME)],
    ] {
        let mut component = bar(&order);
        paint(&mut component);
        paint(&mut component);
        let check = |component: &FrontendSurfaceComponent, when: &str| {
            assert_eq!(color(component, "Volume"), (255, 0, 0, 255), "{when}: volume");
            assert_eq!(color(component, "Settings"), (0, 255, 0, 255), "{when}: settings");
            assert_eq!(color(component, "Host"), (0, 0, 255, 255), "{when}: host");
            assert_eq!(width(component, "Host"), 50.0, "{when}: host width");
            assert_eq!(width(component, "Volume"), 40.0, "{when}: volume width");
        };
        check(&component, "first frame");

        let tree = component.last_tree.as_ref().unwrap();
        let settings = button(tree, "Settings").unwrap().layout.clone();
        component
            .handle_input(
                &default_theme(),
                WIDTH,
                HEIGHT,
                ComponentInput::PointerMove {
                    x: settings.x + 4.0,
                    y: settings.y + 4.0,
                },
            )
            .unwrap();
        paint(&mut component);
        check(&component, "hovered");
        assert_eq!(width(&component, "Settings"), 44.0, "settings hover rule applies");
        assert_eq!(width(&component, "Volume"), 40.0, "settings hover stays on settings");
    }
}

#[test]
fn text_without_a_colour_follows_the_theme_text_colour() {
    let mut component = test_frontend_component(
        r#"
<template><box><text class="plain" content="a" /><text class="own" content="b" /></box></template>
<style>.own { color: #010203; }</style>
"#,
    );
    let mut buffer = PixelBuffer::new(120, 40);
    let mut colour_under = |component: &mut FrontendSurfaceComponent, on_surface: &str| {
        let mut theme = default_theme();
        theme.tokens_mut().insert(
            "color.on-surface".into(),
            mesh_core_theme::TokenValue::String(on_surface.into()),
        );
        component
            .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
            .unwrap();
        let tree = component.last_tree.as_ref().unwrap();
        ["plain", "own"].map(|class| first_node_by_class(tree, class).unwrap().computed_style.color)
    };
    let colour = |r, g, b| mesh_core_elements::style::Color { r, g, b, a: 255 };
    assert_eq!(colour_under(&mut component, "#102030"), [colour(16, 32, 48), colour(1, 2, 3)]);
    component.theme_changed().unwrap();
    assert_eq!(colour_under(&mut component, "#405060"), [colour(64, 80, 96), colour(1, 2, 3)]);
}

/// Themes whose `node` rule turns off the transition Material gives every
/// element keep it off once composed as the shell composes them.
#[test]
fn a_theme_node_rule_removes_the_inherited_default_transition() {
    use mesh_core_elements::{NodeState, StyleContext, StyleResolver};
    let animates = |local_id: &str, file: &str| {
        let pack = crate::component::testing::shipped_theme_file(local_id, file);
        let theme = mesh_core_theme::Theme::compose_layers(
            &default_theme(),
            &pack,
            local_id,
            "dark",
            Vec::new(),
            &Default::default(),
        )
        .unwrap();
        StyleResolver::new(&theme)
            .resolve_node_style(&[], "text", &[], None, StyleContext::default(), NodeState::default())
            .transitions
            .iter()
            .any(|transition| transition.duration_ms > 0)
    };
    assert!(animates("material", "dark.css"));
    for (local_id, file) in [
        ("prompt", "dark.css"),
        ("prompt", "light.css"),
        ("amber-crt", "theme.css"),
        ("graphite", "theme.css"),
    ] {
        assert!(!animates(local_id, file), "{local_id} {file}");
    }
}

use super::*;
use mesh_core_frontend_shell_adapter::ComponentContext;
use crate::component::catalog::FrontendCatalog;
use mesh_core_diagnostics::Diagnostics;
use mesh_core_frontend::compile_frontend_module;
use mesh_core_interaction::{find_node_bounds_by_key, pointer_hit_test};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap()
}

fn mount_launcher() -> FrontendSurfaceComponent {
    let root = repo_root();
    let dir = root.join("modules/frontend/radial-launcher");
    let manifest = mesh_core_module::manifest::load_canonical_manifest(&dir)
        .unwrap()
        .manifest;
    let compiled = compile_frontend_module(&manifest, &dir).unwrap();
    let mut entries = HashMap::new();
    entries.insert(
        "@mesh/radial-launcher".to_string(),
        FrontendCatalogEntry {
            module_dir: dir.clone(),
            compiled: compiled.clone().into(),
        },
    );
    let canvas_dir = root.join("modules/frontend/drawing-canvas");
    let canvas_manifest = mesh_core_module::manifest::load_canonical_manifest(&canvas_dir)
        .unwrap()
        .manifest;
    entries.insert(
        "@mesh/drawing-canvas".into(),
        FrontendCatalogEntry {
            compiled: compile_frontend_module(&canvas_manifest, &canvas_dir)
                .unwrap()
                .into(),
            module_dir: canvas_dir,
        },
    );
    let mut interfaces = InterfaceCatalog::default();
    for interface in ["apps", "media"] {
        let path = root
            .join("modules/interfaces")
            .join(interface)
            .join("module.json");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let contract = &json["mesh"]["interface"];
        interfaces.register_contract(
            mesh_core_service::contract::parse_interface_contract(
                contract["name"].as_str().unwrap(),
                contract["version"].as_str().unwrap(),
                &contract["contract"],
            )
            .unwrap(),
        );
        interfaces.register_provider(mesh_core_service::InterfaceProvider {
            interface: contract["name"].as_str().unwrap().into(),
            version: Some(contract["version"].as_str().unwrap().into()),
            base_module: None,
            provider_module: "@test/launcher-services".into(),
            backend_name: interface.into(),
            priority: 1,
        });
    }
    let mut locale = mesh_core_locale::LocaleEngine::new("en");
    let catalog: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("config/i18n/en.json")).unwrap(),
    )
    .unwrap();
    locale.load_module_catalog(
        "@mesh/radial-launcher",
        mesh_core_locale::compile_catalog("en", &catalog),
    );
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        dir,
        FrontendCatalog {
            modules: entries,
            ..Default::default()
        },
        interfaces,
        test_settings_store(),
    )
    .with_instance_id("@mesh/radial-launcher");
    component.locale = locale.snapshot();
    component
        .mount(ComponentContext {
            component_id: "@mesh/radial-launcher".into(),
            surface_id: "@mesh/radial-launcher".into(),
            diagnostics: Diagnostics::new("@mesh/radial-launcher".to_string()),
        })
        .unwrap();
    component.visible = true;
    component
}

#[test]
fn media_wedges_hit_only_their_painted_sector() {
    let (width, height) = (900, 700);
    let theme = default_theme();
    let mut component = mount_launcher();
    // Without a player the wedges are disabled and take no pointer.
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.media".into(),
            source_module: "@test/launcher-services".into(),
            payload: serde_json::json!({
                "available": true, "state": "paused", "title": "Track"
            }),
        })
        .unwrap();
    let mut pixels = PixelBuffer::new(width, height);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(width, height), &mut pixels, 1.0)
        .unwrap();
    let tree = component.last_tree.as_ref().unwrap();

    let mut wedges = Vec::new();
    collect_class_token_nodes(tree, "media-wedge", &mut wedges);
    assert_eq!(wedges.len(), 3, "previous, play and next wedges");
    let play = wedges
        .iter()
        .find(|wedge| {
            wedge.attributes.get(Prop::Start).map(String::as_str) == Some("163")
        })
        .expect("play wedge");
    let key = play.mesh_key().unwrap();
    let (left, top, right, bottom) = find_node_bounds_by_key(tree, key, 0.0, 0.0).unwrap();
    let (cx, cy) = ((left + right) / 2.0, (top + bottom) / 2.0);

    let inside = pointer_hit_test(tree, cx, cy + 167.0).expect("hit between the radii");
    assert!(inside.path.iter().any(|hit| hit == key), "{:?}", inside.path);

    let corner = pointer_hit_test(tree, cx + 200.0, cy + 200.0);
    assert!(
        corner.is_none_or(|hit| !hit.path.iter().any(|hit| hit == key)),
        "the box corner is outside the sector"
    );
    let side = pointer_hit_test(tree, cx + 167.0, cy);
    assert!(
        side.is_none_or(|hit| !hit.path.iter().any(|hit| hit == key)),
        "the side of the ring belongs to no media wedge"
    );

    let painted = pixels.get_pixel(cx.round() as u32, (cy + 167.0).round() as u32);
    let hole = pixels.get_pixel((cx + 200.0).round() as u32, (cy + 200.0).round() as u32);
    assert_ne!(painted, hole, "the wedge fills where the corner stays clear");
}

fn app(id: &str, name: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "name": name, "icon": "", "running": false, "focused": false,
        "pinned": true, "windows": [], "window_count": 0, "exec": "", "comment": ""
    })
}

fn set_apps(component: &mut FrontendSurfaceComponent, apps: &[(&str, &str)], installed: &[(&str, &str)]) {
    let list = |items: &[(&str, &str)]| -> Vec<_> { items.iter().map(|(id, name)| app(id, name)).collect() };
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.apps".into(),
            source_module: "@test/launcher-services".into(),
            payload: serde_json::json!({
                "available": true, "apps": list(apps), "installed": list(installed)
            }),
        })
        .unwrap();
}

fn paint_launcher(component: &mut FrontendSurfaceComponent, width: u32, height: u32) {
    let mut pixels = PixelBuffer::new(width, height);
    component
        .paint_raster(&default_theme(), SurfaceExtent::unpadded(width, height), &mut pixels, 1.0)
        .unwrap();
}

fn app_wedges(component: &FrontendSurfaceComponent) -> Vec<&WidgetNode> {
    let mut wedges = Vec::new();
    collect_class_token_nodes(component.last_tree.as_ref().unwrap(), "wedge", &mut wedges);
    wedges
        .into_iter()
        .filter(|wedge| {
            wedge.attributes.get(Prop::Class).is_some_and(|class| !class.contains("media-wedge"))
        })
        .collect()
}

#[test]
fn app_wedges_highlight_under_the_pointer() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let (width, height) = (900, 700);
    let theme = default_theme();
    let mut component = mount_launcher();
    set_apps(&mut component, &[("a", "Alpha"), ("b", "Beta"), ("c", "Gamma")], &[]);
    let mut pixels = PixelBuffer::new(width, height);
    let extent = SurfaceExtent::unpadded(width, height);
    component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
    let wedges = app_wedges(&component);
    assert_eq!(wedges.len(), 3);
    let key = wedges[0].mesh_key().unwrap().to_owned();
    let tree = component.last_tree.as_ref().unwrap();
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree, &key, 0.0, 0.0).expect("app wedge target bounds");
    let (cx, cy) = ((left + right) / 2.0, (top + bottom) / 2.0);
    // Off the icon, inside the first wedge: 237 + 246/8/2 degrees clockwise from the top.
    let radians = (237.0f32 + 15.375).to_radians();
    let (x, y) = (cx + 140.0 * radians.sin(), cy - 140.0 * radians.cos());
    let rest = pixels.get_pixel(x as u32, y as u32);
    let mut settled_fill = |input, expected_hover| {
        component.handle_input(&theme, width, height, input).unwrap();
        let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(2);
        // A transition's first paint still displays the previous fill.
        while component.wants_render() {
            assert!(mesh_core_scripting::clock::now() < deadline, "wedge never settled");
            component.paint_raster(&theme, extent, &mut pixels, 1.0).unwrap();
            mesh_core_scripting::clock::sleep(Duration::from_millis(8));
        }
        let tree = component.last_tree.as_ref().unwrap();
        let wedge = find_node_by_key(tree, &key).unwrap();
        assert_eq!(wedge.state.contains(mesh_core_elements::NodeState::HOVERED), expected_hover);
        let mut hint = Vec::new();
        collect_text_content(first_node_by_class(tree, "hub-hint").unwrap(), &mut hint);
        assert_eq!(
            hint.concat(),
            if expected_hover { "Alpha" } else { "" }
        );
        pixels.get_pixel(x as u32, y as u32)
    };
    let highlight = settled_fill(ComponentInput::PointerMove { x, y }, true);
    let variant = theme.resolve_token_references("var(--color-surface-variant)").unwrap();
    assert_eq!(highlight, mesh_core_elements::style::Color::from_css(&variant).unwrap());
    assert_ne!(highlight, rest, "the hovered wedge changes fill");
    assert_eq!(settled_fill(ComponentInput::PointerLeave, false), rest);
}

fn ring_names(component: &FrontendSurfaceComponent) -> Vec<String> {
    app_wedges(component)
        .iter()
        .filter_map(|wedge| wedge.attributes.get(Prop::AriaLabel).cloned())
        .collect()
}

fn type_key(component: &mut FrontendSurfaceComponent, (width, height): (u32, u32), key: char) {
    for input in [
        ComponentInput::KeyPressed { key: key.to_string(), modifiers: Default::default() },
        ComponentInput::TextInput { text: key.to_string() },
        ComponentInput::KeyReleased { key: key.to_string(), modifiers: Default::default() },
    ] {
        component.handle_input(&default_theme(), width, height, input).unwrap();
    }
}

/// The search field takes focus when the ring opens, so the first letter
/// typed filters the ring rather than being consumed as a command.
#[test]
fn typing_searches_from_the_first_letter() {
    let size = (900, 700);
    let mut component = mount_launcher();
    set_apps(
        &mut component,
        &[("a", "Alpha")],
        &[("a", "Alpha"), ("f", "Firefox"), ("fm", "Files"), ("t", "Terminal")],
    );
    // As when the shell shows the surface.
    component.pending_auto_focus = true;
    paint_launcher(&mut component, size.0, size.1);
    assert_eq!(app_wedges(&component).len(), 1, "the ring starts with pinned and running apps");

    for key in ['f', 'i', 'r'] {
        type_key(&mut component, size, key);
    }
    paint_launcher(&mut component, size.0, size.1);
    assert_eq!(component.input_values.values().collect::<Vec<_>>(), ["fir"]);
    assert_eq!(ring_names(&component), ["Firefox"]);
}

#[test]
fn draw_region_keeps_its_identity_and_keyboard_action_when_apps_reorder() {
    let (width, height) = (900, 700);
    let mut component = mount_launcher();
    set_apps(&mut component, &[("a", "Alpha"), ("b", "Beta")], &[]);
    paint_launcher(&mut component, width, height);
    let alpha = app_wedges(&component)[0];
    let key = alpha.mesh_key().unwrap().to_owned();
    assert_eq!(alpha.accessibility.label.as_deref(), Some("Alpha"));
    assert_eq!(
        alpha.accessibility.role,
        mesh_core_elements::AccessibilityRole::Button
    );
    assert!(alpha.accessibility.focusable);

    set_apps(&mut component, &[("b", "Beta"), ("a", "Alpha")], &[]);
    paint_launcher(&mut component, width, height);
    let alpha = app_wedges(&component)[1];
    assert_eq!(alpha.mesh_key(), Some(key.as_str()));
    component.focused_key = Some(key);
    let requests = component
        .handle_input(
            &default_theme(),
            width,
            height,
            ComponentInput::KeyPressed {
                key: "Enter".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            CoreRequest::ServiceCall { interface, command, payload, .. }
                if interface == "mesh.apps" && command == "activate" && payload["id"] == "a"
        )),
        "keyboard activation should reach the caller's callback: {requests:?}"
    );
}

#[test]
fn compiled_material_uses_a_named_source_from_its_own_component() {
    let mut component = test_frontend_component(
        r##"
<template>
    <box class="stage">
        <box class="consumer" material="return source.eval(p);" material-source="preview" />
        <box class="producer" render-source="preview" style:background-color={fill} />
    </box>
</template>
<script lang="luau">
fill = "#ff0000"
function change()
    fill = "#0000ff"
end
</script>
<style>
    .stage { width: 64px; height: 28px; }
    .consumer { position: absolute; left: 30px; top: 4px; width: 20px; height: 12px; }
    .producer { position: absolute; left: 2px; top: 4px; width: 10px; height: 8px; }
</style>
"##,
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(64, 28);
    let mut pixels = PixelBuffer::new(64, 28);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert_eq!(pixels.get_pixel(45, 10).r, 255);

    component.call_namespaced_handler("change", &[]).unwrap();
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert_eq!(pixels.get_pixel(45, 10).b, 255);
}

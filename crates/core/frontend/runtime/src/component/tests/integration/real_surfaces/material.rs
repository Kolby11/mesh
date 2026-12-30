use super::*;
use crate::component::testing::glass::GlassCatalog;
use serde_json::json;

const WORKSPACE: &str = "@mesh/material-workspace";
/// Pixels one grid column adds to a widget: the cell plus the gap.
const PITCH: f32 = 156.0;

fn material_theme(name: &str, stylesheet: &str) -> mesh_core_theme::Theme {
    shipped_theme_file(name, stylesheet)
}

/// Paints until the layout has settled, then checks that every widget lies
/// inside the grid and that none covers another.
fn paint_desktop(
    component: &mut FrontendSurfaceComponent,
    theme: &mesh_core_theme::Theme,
    width: u32,
    height: u32,
) {
    let mut buffer = PixelBuffer::new(width, height);
    component.surface_size_changed(width, height);
    component.set_surface_safe_area(Default::default(), Some((width, height)));
    let deadline = mesh_core_scripting::clock::now() + std::time::Duration::from_secs(5);
    loop {
        component
            .paint_raster(
                theme,
                SurfaceExtent::unpadded(width, height),
                &mut buffer,
                1.0,
            )
            .unwrap();
        if !component.wants_render() {
            break;
        }
        assert!(
            mesh_core_scripting::clock::now() < deadline,
            "{width}x{height}: the desktop never settled"
        );
        mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(8));
    }
    assert_no_error_placeholder(component);
    let tree = component.last_tree.as_ref().unwrap();
    let grid = first_node_by_class(tree, "widget-grid").unwrap().layout;
    assert!(
        grid.width > 0.0 && grid.height > 0.0,
        "{width}x{height}: {grid:?}"
    );
    let drawn = drawn_widgets(component);
    for (index, (id, x, y, w, h)) in drawn.iter().enumerate() {
        assert!(
            *x >= 0.0 && *y >= 0.0 && x + w <= grid.width + 0.5 && y + h <= grid.height + 0.5,
            "{width}x{height}: {id} leaves the grid {grid:?}: {drawn:?}"
        );
        for (other, ox, oy, ow, oh) in &drawn[index + 1..] {
            assert!(
                x + w <= *ox || ox + ow <= *x || y + h <= *oy || oy + oh <= *y,
                "{width}x{height}: {id} covers {other}: {drawn:?}"
            );
        }
    }
}

/// Each drawn widget's id and box, relative to the grid.
fn drawn_widgets(component: &FrontendSurfaceComponent) -> Vec<(String, f32, f32, f32, f32)> {
    let grid = first_node_by_class(component.last_tree.as_ref().unwrap(), "widget-grid").unwrap();
    grid.children
        .iter()
        .filter(|node| {
            node.attributes
                .get(Prop::Class)
                .is_some_and(|class| class.split_whitespace().any(|class| class == "widget"))
        })
        .map(|node| {
            (
                node.attributes.get(Prop::Ref).unwrap().clone(),
                node.layout.x - grid.layout.x,
                node.layout.y - grid.layout.y,
                node.layout.width,
                node.layout.height,
            )
        })
        .collect()
}

fn drawn_widget(component: &FrontendSurfaceComponent, id: &str) -> (f32, f32, f32, f32) {
    drawn_widgets(component)
        .into_iter()
        .find(|(widget, ..)| widget == id)
        .map(|(_, x, y, w, h)| (x, y, w, h))
        .unwrap_or_else(|| panic!("{id} is not drawn"))
}

fn widget_ids(component: &FrontendSurfaceComponent) -> Vec<String> {
    drawn_widgets(component)
        .into_iter()
        .map(|(id, ..)| id)
        .collect()
}

fn call(component: &mut FrontendSurfaceComponent, handler: &str, args: &[serde_json::Value]) {
    component.call_namespaced_handler(handler, args).unwrap();
}

fn mount_workspace(component: &mut FrontendSurfaceComponent, instance: &str) {
    component
        .mount(ComponentContext {
            component_id: instance.into(),
            surface_id: instance.into(),
            diagnostics: Diagnostics::new(WORKSPACE),
        })
        .unwrap();
}

#[test]
fn material_desktop_edits_grid_and_paints_across_sizes_and_themes() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    const DEFAULTS: [&str; 4] = ["clock-1", "system-1", "weather-1", "media-1"];
    let catalog = GlassCatalog::new();
    let mut component = catalog.mount("material-workspace");
    for (name, stylesheet) in [
        ("catppuccin-mocha", "theme.css"),
        ("liquid-glass", "theme.css"),
        ("material", "dark.css"),
    ] {
        let theme = material_theme(name, stylesheet);
        for (width, height) in [(1920, 1080), (640, 800), (1366, 768)] {
            paint_desktop(&mut component, &theme, width, height);
            assert_eq!(widget_ids(&component), DEFAULTS, "{name} {width}x{height}");
        }
    }
    let theme = material_theme("material", "dark.css");
    let mut edit = |handler: &str, args: &[serde_json::Value]| {
        call(&mut component, handler, args);
        paint_desktop(&mut component, &theme, 1366, 768);
        drawn_widgets(&component)
    };
    let find = |drawn: &[(String, f32, f32, f32, f32)], id: &str| {
        let (_, x, y, w, h) = drawn.iter().find(|(widget, ..)| widget == id).unwrap();
        (*x, *y, *w, *h)
    };
    let before = edit("onEdit", &[]);
    let added = edit("onAdd", &[json!("clock")]);
    assert_eq!(added.len(), 5);
    assert_eq!(added[4].0, "clock-2");
    let wider = edit("onResize", &[json!("clock-1"), json!(1)]);
    assert_eq!(
        find(&wider, "clock-1").2,
        find(&before, "clock-1").2 + PITCH
    );
    let moved = edit(
        "onWidgetKey",
        &[json!("clock-1"), json!({"key": "ArrowRight"})],
    );
    assert_eq!(
        find(&moved, "clock-1").0,
        find(&wider, "clock-1").0 + PITCH
    );
    let removed = edit("onRemove", &[json!("clock-1")]);
    let ids: Vec<_> = removed.iter().map(|widget| widget.0.as_str()).collect();
    assert_eq!(ids, ["system-1", "weather-1", "media-1", "clock-2"]);
    assert_eq!(edit("onAdd", &[json!("unknown")]), removed);
}

/// The saved layout belongs to one instance and is read back from component
/// storage: the second instance shares the first one's storage directory, so
/// only the instance scope keeps their layouts apart.
#[test]
fn material_desktop_remount_restores_edits_and_other_instances_stay_independent() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    const OTHER: &str = "@mesh/material-workspace#other";
    let catalog = GlassCatalog::new();
    let theme = material_theme("material", "dark.css");
    let mut component = catalog.mount("material-workspace");
    paint_desktop(&mut component, &theme, 1366, 768);
    let defaults = drawn_widgets(&component);
    call(&mut component, "onEdit", &[]);
    call(&mut component, "onResize", &[json!("clock-1"), json!(1)]);
    call(
        &mut component,
        "onWidgetKey",
        &[json!("system-1"), json!({"key": "ArrowDown"})],
    );
    call(&mut component, "onRemove", &[json!("media-1")]);
    call(&mut component, "onAdd", &[json!("weather")]);
    call(&mut component, "onDone", &[]);
    paint_desktop(&mut component, &theme, 1366, 768);
    let saved = runtime_value(&component, "widgets").unwrap();
    let edited = drawn_widgets(&component);
    assert_eq!(
        widget_ids(&component),
        ["clock-1", "system-1", "weather-1", "weather-2"]
    );
    assert_ne!(
        drawn_widget(&component, "clock-1").2,
        defaults[0].3,
        "the resize is drawn"
    );

    component.unmount().unwrap();
    mount_workspace(&mut component, WORKSPACE);
    paint_desktop(&mut component, &theme, 1366, 768);
    assert_eq!(runtime_value(&component, "widgets").unwrap(), saved);
    assert_eq!(drawn_widgets(&component), edited);
    component.unmount().unwrap();

    let mut other = catalog.mount_instance("material-workspace", OTHER);
    other.unmount().unwrap();
    other.test_storage_root = component.test_storage_root.take();
    mount_workspace(&mut other, OTHER);
    paint_desktop(&mut other, &theme, 1366, 768);
    assert_eq!(drawn_widgets(&other), defaults);
    call(&mut other, "onRemove", &[json!("clock-1")]);
    other.unmount().unwrap();

    component.test_storage_root = other.test_storage_root.take();
    mount_workspace(&mut component, WORKSPACE);
    paint_desktop(&mut component, &theme, 1366, 768);
    assert_eq!(drawn_widgets(&component), edited);
}

/// Focuses the control labelled `label`, which Tab must be able to reach, and
/// sends it `input`.
fn send_to(
    component: &mut FrontendSurfaceComponent,
    theme: &mesh_core_theme::Theme,
    label: &str,
    inputs: Vec<ComponentInput>,
) {
    let tree = component.last_tree.as_ref().unwrap();
    let key = first_node_with_attr(tree, "aria-label", label)
        .unwrap_or_else(|| panic!("no {label}"))
        .mesh_key()
        .unwrap()
        .to_owned();
    assert!(
        collect_focus_traversal(tree).contains(&key),
        "{label} is not reachable"
    );
    component.focused_key = Some(key);
    for input in inputs {
        component.handle_input(theme, 1366, 768, input).unwrap();
    }
    paint_desktop(component, theme, 1366, 768);
}

fn key_press(key: &str) -> Vec<ComponentInput> {
    vec![
        ComponentInput::KeyPressed {
            key: key.into(),
            modifiers: Default::default(),
        },
        ComponentInput::KeyReleased {
            key: key.into(),
            modifiers: Default::default(),
        },
    ]
}

#[test]
fn material_desktop_keyboard_can_open_picker_and_move_widgets() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = GlassCatalog::new().mount("material-workspace");
    let theme = material_theme("material", "dark.css");
    paint_desktop(&mut component, &theme, 1366, 768);
    send_to(&mut component, &theme, "Edit desktop", key_press("Enter"));
    assert_eq!(runtime_value(&component, "editing"), Some(json!(true)));

    let start = drawn_widget(&component, "clock-1");
    send_to(&mut component, &theme, "Move Clock", key_press("ArrowRight"));
    let (x, y, ..) = drawn_widget(&component, "clock-1");
    assert_eq!((x, y), (start.0 + PITCH, start.1));

    send_to(&mut component, &theme, "Add widget", key_press("Enter"));
    let text = ComponentInput::TextInput {
        text: "weather".into(),
    };
    send_to(&mut component, &theme, "Search widgets", vec![text]);
    assert_eq!(runtime_value(&component, "query"), Some(json!("weather")));
    let tree = component.last_tree.as_ref().unwrap();
    let mut choices = Vec::new();
    collect_class_token_nodes(tree, "picker-choice", &mut choices);
    let mut shown = Vec::new();
    for choice in choices {
        collect_text_content(choice, &mut shown);
    }
    assert!(shown.contains(&"Weather".to_owned()), "{shown:?}");
    assert!(!shown.contains(&"Clock".to_owned()), "{shown:?}");
    send_to(&mut component, &theme, "Add Weather", key_press("Enter"));
    assert!(widget_ids(&component).contains(&"weather-2".to_owned()));
}

#[test]
fn shell_size_change_reflows_controls_and_preserves_hit_testing() {
    let mut component = test_frontend_component(
        r#"
<template><column><button class="scale-proof" onclick={activate}>Accessible</button></column></template>
<script lang="luau">activated = false function activate() activated = true end</script>
<style>.scale-proof { width: 100px; height: 40px; font-size: 14px; padding: 4px; }</style>
"#,
    );
    let mut theme = default_theme();
    let mut buffer = PixelBuffer::new(600, 300);
    let extent = SurfaceExtent::unpadded(300, 150);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let before = first_node_by_class(component.last_tree.as_ref().unwrap(), "scale-proof").unwrap();
    assert_eq!(
        (before.layout.width, before.computed_style.font_size),
        (100.0, 14.0)
    );
    theme.set_ui_scale(1.5);
    component.theme_changed().unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let after = first_node_by_class(component.last_tree.as_ref().unwrap(), "scale-proof").unwrap();
    assert_eq!(
        (after.layout.width, after.computed_style.font_size),
        (150.0, 21.0)
    );
    let (x, y) = (
        after.layout.x + after.layout.width - 10.0,
        after.layout.y + after.layout.height / 2.0,
    );
    for pressed in [true, false] {
        component
            .handle_input(
                &theme,
                300,
                150,
                ComponentInput::PointerButton {
                    x,
                    y,
                    button: 0x110,
                    pressed,
                },
            )
            .unwrap();
    }
    assert_eq!(
        runtime_value(&component, "activated"),
        Some(serde_json::json!(true))
    );
    theme.set_ui_scale(1.0);
    component.theme_changed().unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 2.0)
        .unwrap();
    let restored =
        first_node_by_class(component.last_tree.as_ref().unwrap(), "scale-proof").unwrap();
    assert_eq!(
        (restored.layout.width, restored.computed_style.font_size),
        (100.0, 14.0)
    );
}

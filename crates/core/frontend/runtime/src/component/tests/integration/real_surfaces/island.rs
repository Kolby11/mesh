use super::*;
use crate::component::testing::glass::{GlassCatalog, root, update};
use mesh_core_elements::LayoutRect;
use mesh_core_theme::{ThemeModule, ThemeModuleLayer};
use std::collections::HashMap;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 872;

/// The Onyx pack with the island's own token layer, as the island profile
/// composes it.
fn onyx() -> Theme {
    static THEME: std::sync::OnceLock<Theme> = std::sync::OnceLock::new();
    THEME
        .get_or_init(|| {
            let json: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(root().join("modules/frontend/dynamic-island/module.json"))
                    .unwrap(),
            )
            .unwrap();
            let module: ThemeModule = serde_json::from_value(json["mesh"]["theme"].clone()).unwrap();
            Theme::compose_layers(
                &default_theme(),
                &shipped_theme_file("onyx", "dark.css"),
                "@mesh/onyx",
                "dark",
                vec![ThemeModuleLayer {
                    module_id: "@mesh/dynamic-island".into(),
                    module,
                    families: Vec::new(),
                }],
                &HashMap::new(),
            )
            .unwrap()
        })
        .clone()
}

fn paint(component: &mut FrontendSurfaceComponent) {
    component
        .paint_raster(
            &onyx(),
            SurfaceExtent::unpadded(WIDTH, HEIGHT),
            &mut PixelBuffer::new(WIDTH, HEIGHT),
            1.0,
        )
        .unwrap();
}

fn with_class<'a>(node: &'a WidgetNode, class: &str) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::Class)
        .is_some_and(|value| value.split_whitespace().any(|token| token == class))
    {
        return Some(node);
    }
    node.children.iter().find_map(|child| with_class(child, class))
}

fn island(component: &FrontendSurfaceComponent) -> (String, f32, f32) {
    let node = with_class(component.last_tree.as_ref().unwrap(), "island").unwrap();
    (
        node.attributes.get(Prop::Class).unwrap().to_string(),
        node.layout.width,
        node.layout.height,
    )
}

/// Every node of the compact faces stays within the island. An overflowing
/// face would make the clipping island a scroll container that eats the wheel.
fn assert_island_contains_its_content(component: &FrontendSurfaceComponent) {
    let tree = component.last_tree.as_ref().unwrap();
    let bounds = with_class(tree, "island").unwrap().layout;
    let faces = with_class(tree, "face-layer").unwrap();
    fn walk(node: &WidgetNode, bounds: LayoutRect, path: &str) {
        for child in &node.children {
            let rect = child.layout;
            let class = child.attributes.get(Prop::Class).map(|class| class.to_string()).unwrap_or_default();
            let path = format!("{path} > {}.{class}", child.tag);
            assert!(
                rect.width <= 0.0
                    || (rect.x >= bounds.x - 0.5
                        && rect.y >= bounds.y - 0.5
                        && rect.x + rect.width <= bounds.x + bounds.width + 0.5
                        && rect.y + rect.height <= bounds.y + bounds.height + 0.5),
                "{path} {rect:?} leaves the island {bounds:?}"
            );
            walk(child, bounds, &path);
        }
    }
    walk(faces, bounds, "face-layer");
}

fn send(component: &mut FrontendSurfaceComponent, input: ComponentInput) {
    component
        .handle_input(&onyx(), WIDTH, HEIGHT, input)
        .unwrap();
    paint(component);
}

fn click(component: &mut FrontendSurfaceComponent, (x, y): (f32, f32)) {
    send(component, ComponentInput::PointerMove { x, y });
    for pressed in [true, false] {
        send(
            component,
            ComponentInput::PointerButton {
                x,
                y,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        );
    }
}

fn center(component: &FrontendSurfaceComponent, class: &str) -> (f32, f32) {
    let node = with_class(component.last_tree.as_ref().unwrap(), class).unwrap();
    (
        node.layout.x + node.layout.width / 2.0,
        node.layout.y + node.layout.height / 2.0,
    )
}

/// The island is a fixed, pointer-transparent stage around a box that morphs
/// between the compact pill and each panel; live activities replace the
/// compact face for a moment.
#[test]
fn dynamic_island_morphs_between_compact_face_panels_and_live_activities() {
    let catalog = GlassCatalog::with_extra_modules(&["dynamic-island"]);
    let mut component = catalog.mount("dynamic-island");
    paint(&mut component);

    let (class, width, height) = island(&component);
    assert_eq!(class, "island");
    assert_eq!((width, height), (610.0, 48.0));
    let input = component
        .pointer_input_rect()
        .expect("a pointer-transparent stage narrows the input region");
    assert_eq!(input.width, 610, "{input:?}");
    assert!(input.height <= 56, "only the pill and its edge strip: {input:?}");
    assert_eq!(input.x, (WIDTH - 610) / 2);

    let pill = center(&component, "island");
    send(&mut component, ComponentInput::PointerMove { x: pill.0, y: pill.1 });
    send(
        &mut component,
        ComponentInput::Scroll {
            x: pill.0,
            y: pill.1,
            dx: 0.0,
            dy: 15.0,
        },
    );
    assert!(
        with_class(component.last_tree.as_ref().unwrap(), "mf-media-face").is_some(),
        "the wheel moves the compact island to its next face"
    );
    assert!(with_class(component.last_tree.as_ref().unwrap(), "face-out").is_some());
    for face in ["mf-media-face", "nf-notice-face", "cf-tool-face"] {
        assert!(with_class(component.last_tree.as_ref().unwrap(), face).is_some(), "{face}");
        if face == "cf-tool-face" {
            let text = rendered_text(&component);
            assert!(text.contains(&"5:00".to_string()), "the timer face shows its preset: {text:?}");
        }
        assert_island_contains_its_content(&component);
        // Faces change at most once per wheel gap.
        std::thread::sleep(std::time::Duration::from_millis(300));
        send(
            &mut component,
            ComponentInput::Scroll {
                x: pill.0,
                y: pill.1,
                dx: 0.0,
                dy: 15.0,
            },
        );
    }
    assert_island_contains_its_content(&component);

    let clock = center(&component, "st-clock");
    click(&mut component, clock);
    let (class, width, height) = island(&component);
    assert!(class.contains("island-open"), "{class}");
    assert_eq!((width, height), (680.0, 558.0), "the clock panel's size");
    assert!(with_class(component.last_tree.as_ref().unwrap(), "ck-clock").is_some());
    assert!(
        with_class(component.last_tree.as_ref().unwrap(), "face-away").is_some(),
        "the compact face fades out while the panel reveals"
    );
    let input = component.pointer_input_rect().unwrap();
    assert_eq!((input.width, input.height > 500), (680, true), "{input:?}");

    send(
        &mut component,
        ComponentInput::KeyPressed {
            key: "PageDown".into(),
            modifiers: KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
        },
    );
    assert_eq!(island(&component).1, 1000.0, "the next panel in tab order is Weather");
    assert!(with_class(component.last_tree.as_ref().unwrap(), "panel-swap-right").is_some());

    for expected in [680.0, 632.0, 610.0] {
        send(
            &mut component,
            ComponentInput::KeyPressed {
                key: "Escape".into(),
                modifiers: KeyModifiers::default(),
            },
        );
        assert_eq!(island(&component).1, expected, "Back through Clock and Home");
    }
    let (class, width, height) = island(&component);
    assert_eq!(class, "island");
    assert_eq!((width, height), (610.0, 48.0));
    assert!(with_class(component.last_tree.as_ref().unwrap(), "panel-out").is_some());
    assert!(with_class(component.last_tree.as_ref().unwrap(), "face-return").is_some());

    for percent in [40.0, 55.0] {
        update(
            &mut component,
            "mesh.audio",
            serde_json::json!({"available": true, "percent": percent, "muted": false}),
        );
        paint(&mut component);
    }
    let text = rendered_text(&component);
    assert!(text.contains(&"Volume".to_string()), "{text:?}");
    assert!(with_class(component.last_tree.as_ref().unwrap(), "ev-event").is_some());
    assert_island_contains_its_content(&component);
}

#[test]
fn dynamic_island_aliases_target_panels_without_hiding_the_host() {
    let catalog = GlassCatalog::with_extra_modules(&["dynamic-island"]);
    let mut component = catalog.mount("dynamic-island");
    paint(&mut component);
    let mut command = |alias: &str, action: &str, panel: Option<&str>| {
        let effects = component.handle_surface_alias(alias, action).unwrap().unwrap();
        assert!(effects.is_empty(), "{action} {alias} should stay inline");
        paint(&mut component);
        let (class, _, _) = island(&component);
        assert_eq!(class.contains("island-open"), panel.is_some(), "{action} {alias}");
        if let Some(panel) = panel {
            let tree = component.last_tree.as_ref().unwrap();
            assert!(with_class(tree, panel).is_some(), "{action} {alias} should show {panel}");
        }
    };
    command("launcher", "toggle", Some("ln-launcher"));
    command("launcher", "show", Some("ln-launcher"));
    command("notifications", "hide", Some("ln-launcher"));
    command("notifications", "toggle", Some("nt-center"));
    command("notifications", "toggle", None);
    command("settings", "show", Some("settings-shell"));
    command("settings", "hide", None);
}

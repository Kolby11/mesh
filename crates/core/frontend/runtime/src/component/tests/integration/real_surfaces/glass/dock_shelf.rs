use super::*;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 180;

fn nodes_with_class<'a>(node: &'a WidgetNode, class: &str, out: &mut Vec<&'a WidgetNode>) {
    if node
        .attributes
        .get(Prop::Class)
        .is_some_and(|value| value.split_whitespace().any(|token| token == class))
    {
        out.push(node);
    }
    for child in &node.children {
        nodes_with_class(child, class, out);
    }
}

fn shelf_with_apps() -> (FrontendSurfaceComponent, PixelBuffer) {
    let mut component = host("glass-dock");
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    component.motion_policy.reduced_motion = true;
    update(
        &mut component,
        "mesh.apps",
        serde_json::json!({"available":true,"apps":[
            {"id":"browser","name":"Browser","icon":"","pinned":true,"running":true,"focused":true,"windows":1},
            {"id":"terminal","name":"Terminal","icon":"","pinned":true,"running":false,"focused":false,"windows":0},
            {"id":"editor","name":"Editor","icon":"","pinned":true,"running":true,"focused":false,"windows":2}
        ]}),
    );
    paint(&mut component, WIDTH, HEIGHT);
    let pixels = paint(&mut component, WIDTH, HEIGHT);
    (component, pixels)
}

/// The default shelf is one rounded glass slab, centred above the screen edge,
/// with the apps first, then Settings and the preset switcher, and both
/// launchers after a divider at its right end.
#[test]
fn glass_dock_shelf_is_one_slab_with_launchers_at_the_right_end() {
    let (component, _) = shelf_with_apps();
    let tree = component.last_tree.as_ref().unwrap();
    let mut flares = Vec::new();
    nodes_with_class(tree, "flare", &mut flares);
    assert!(flares.is_empty(), "the shelf has no side flares");

    let dock = first_node_by_class(tree, "dock").unwrap();
    let radius = dock.computed_style.border_radius;
    assert_eq!(
        [
            radius.top_left,
            radius.top_right,
            radius.bottom_right,
            radius.bottom_left
        ],
        [30.0; 4]
    );
    let border = dock.computed_style.border_width;
    assert!(border.top > 0.0 && border.right > 0.0 && border.bottom > 0.0 && border.left > 0.0);
    let shelf = dock.layout;
    assert!(
        (shelf.x + shelf.width / 2.0 - WIDTH as f32 / 2.0).abs() <= 1.0,
        "{shelf:?}"
    );
    let surface = first_node_by_class(tree, "dock-shell").unwrap().layout;
    assert_eq!(
        surface.y + surface.height - (shelf.y + shelf.height),
        10.0,
        "{shelf:?} sits a small gap above the screen edge of {surface:?}"
    );

    let mut tiles = Vec::new();
    nodes_with_class(tree, "tile", &mut tiles);
    let bounds = |node: &WidgetNode| {
        find_node_bounds_by_key(tree, node.mesh_key().unwrap(), 0.0, 0.0).unwrap()
    };
    let names: Vec<_> = tiles
        .iter()
        .map(|tile| tile.attributes.get_by_name("aria-label").unwrap().as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Browser",
            "Terminal",
            "Editor",
            "Settings",
            "Switch preset",
            "Applications",
            "App grid"
        ]
    );
    for tile in &tiles[..3] {
        let (left, top, right, bottom) = bounds(tile);
        assert_eq!((right - left, bottom - top), (64.0, 64.0));
        assert!(
            (14.0..=16.0).contains(&(top - shelf.y)),
            "{top} in {shelf:?}"
        );
    }
    let lefts: Vec<_> = tiles.iter().map(|tile| bounds(tile).0).collect();
    assert!(lefts.windows(2).all(|pair| pair[0] < pair[1]), "{lefts:?}");
    assert_eq!(lefts[1] - lefts[0], 84.0, "64px icons 20px apart");

    let divider = first_node_by_class(tree, "dock-divider").unwrap();
    let (divider_left, _, divider_right, _) = bounds(divider);
    assert!(bounds(tiles[4]).2 < divider_left && divider_right < lefts[5]);
}

/// Only running apps carry the white indicator dot under their icon; the
/// others show the shelf's smoky tint.
#[test]
fn glass_dock_shelf_marks_running_apps_with_a_dot() {
    let (component, pixels) = shelf_with_apps();
    let tree = component.last_tree.as_ref().unwrap();
    let mut dots = Vec::new();
    nodes_with_class(tree, "dot", &mut dots);
    let centre = |node: &WidgetNode| {
        let (left, top, right, bottom) =
            find_node_bounds_by_key(tree, node.mesh_key().unwrap(), 0.0, 0.0).unwrap();
        pixels.get_pixel(((left + right) / 2.0) as u32, ((top + bottom) / 2.0) as u32)
    };
    for (dot, running) in dots.iter().zip([true, false, true, false, false, false, false]) {
        let pixel = centre(dot);
        if running {
            assert!(pixel.a > 200 && pixel.r > 200, "{pixel:?}");
        } else {
            assert!(pixel.r < 100 || pixel.a < 100, "{pixel:?}");
        }
    }
    assert_eq!(dots.len(), 7);
}

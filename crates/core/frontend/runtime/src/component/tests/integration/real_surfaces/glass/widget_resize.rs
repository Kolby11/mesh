use super::*;

fn media_payload() -> serde_json::Value {
    serde_json::json!({
        "available": true, "playback_state": "playing", "player": "test", "title": "Cherry Blossom",
        "artist": "Empire Of The Sun", "position": 93, "length": 208, "updated_at": 0
    })
}

fn bounds(component: &FrontendSurfaceComponent, reference: &str) -> (f32, f32, f32, f32) {
    let tree = component.last_tree.as_ref().unwrap();
    let node = first_node_with_ref(tree, reference).unwrap_or_else(|| panic!("missing {reference}"));
    find_node_bounds_by_key(tree, node.mesh_key().unwrap(), 0.0, 0.0).unwrap()
}

fn card(component: &FrontendSurfaceComponent, class: &str) -> mesh_core_elements::LayoutRect {
    first_node_by_class(component.last_tree.as_ref().unwrap(), class)
        .unwrap()
        .layout
}

fn root_height(component: &FrontendSurfaceComponent) -> f32 {
    first_node_with_ref(component.last_tree.as_ref().unwrap(), "widgetDesktop")
        .unwrap()
        .layout
        .height
}

// cargo test -p mesh-core-frontend-runtime --release --lib widget_resize_drag_profile -- --ignored --nocapture
#[test]
#[ignore = "release desktop widget drag profile"]
fn widget_resize_drag_profile() {
    let (width, height) = (2880u32, 1200u32);
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#drag-{}", std::process::id()),
    );
    update(&mut component, "mesh.media", media_payload());
    for _ in 0..40 {
        paint(&mut component, width, height);
        std::thread::sleep(Duration::from_millis(16));
    }
    press(&mut component, "editToggle", width, height);
    for _ in 0..10 {
        paint(&mut component, width, height);
        std::thread::sleep(Duration::from_millis(16));
    }
    let (left, top, right, bottom) = bounds(&component, "resizeHandle");
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    component
        .handle_input(&theme(), width, height, ComponentInput::PointerButton { x, y, button: 0x110, pressed: true })
        .unwrap();
    let start = card(&component, "media-card");
    let mut frames = Vec::new();
    let mut lag = Vec::new();
    let mut surface_heights = std::collections::BTreeSet::new();
    for step in 1..=60 {
        std::thread::sleep(Duration::from_millis(16));
        let (px, py) = (x + step as f32 * 2.0, y + step as f32 * 2.0);
        let started = std::time::Instant::now();
        component
            .handle_input(&theme(), width, height, ComponentInput::PointerMove { x: px, y: py })
            .unwrap();
        paint(&mut component, width, height);
        frames.push(started.elapsed());
        let (hl, ht, hr, hb) = bounds(&component, "resizeHandle");
        lag.push((((hl + hr) / 2.0 - px).abs()).max(((ht + hb) / 2.0 - py).abs()));
        surface_heights.insert(root_height(&component) as i32);
    }
    let end = card(&component, "media-card");
    frames.sort();
    lag.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = frames.iter().sum::<Duration>().as_secs_f64() * 1000.0 / frames.len() as f64;
    eprintln!(
        "drag 60 frames: mean {mean:.2} ms p50 {:.2} ms p90 {:.2} ms; handle lag p50 {:.1} px p90 {:.1} px max {:.1} px; desk heights seen {}; card {:?} -> {:?}",
        frames[30].as_secs_f64() * 1000.0,
        frames[54].as_secs_f64() * 1000.0,
        lag[30], lag[54], lag[59],
        surface_heights.len(),
        (start.width, start.height),
        (end.width, end.height),
    );
}

fn weather_payload() -> serde_json::Value {
    let hourly: Vec<_> = (0..8)
        .map(|hour| serde_json::json!({"time": 1_796_000_000 + hour * 3600, "temperature": 3 + hour, "condition": "cloudy"}))
        .collect();
    serde_json::json!({
        "available": true, "temperature": 4.2, "feels_like": 1.0, "condition": "rain",
        "location": "Bratislava", "unit": "C", "hourly": hourly
    })
}

fn widgets(label: &str) -> FrontendSurfaceComponent {
    let mut component = GlassCatalog::new().mount_instance(
        "glass-widgets",
        &format!("@mesh/glass-widgets#{label}-{}", std::process::id()),
    );
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    component.motion_policy.reduced_motion = true;
    update(&mut component, "mesh.media", media_payload());
    update(&mut component, "mesh.weather", weather_payload());
    component
}

/// Resizes a widget on the default board (`media-1`, `weather-1`) as a
/// finished drag would.
fn resize_widget(component: &mut FrontendSurfaceComponent, id: &str, width: u32, height: u32) {
    let key = component.root_instance_key().to_owned();
    component
        .call_namespaced_handler(
            &format!("__mesh_embed__::{key}::onResize"),
            &[serde_json::json!(id), serde_json::json!(width), serde_json::json!(height), serde_json::json!(true)],
        )
        .unwrap();
}

fn resize_to(component: &mut FrontendSurfaceComponent, id: &str, width: u32, height: u32) {
    resize_widget(component, id, width, height);
    paint(component, 1920, 1000);
    paint(component, 1920, 1000);
}

fn descendants_inside(node: &WidgetNode, card: (f32, f32, f32, f32), out: &mut Vec<String>) {
    for child in &node.children {
        let layout = child.layout;
        if layout.width > 0.0 && layout.height > 0.0 && child.computed_style.display != mesh_core_elements::style::Display::None {
            let (x, y, r, b) = (layout.x, layout.y, layout.x + layout.width, layout.y + layout.height);
            if x < card.0 - 0.5 || y < card.1 - 0.5 || r > card.2 + 0.5 || b > card.3 + 0.5 {
                out.push(format!("{} {:?} at {:?} outside {:?}", child.tag, child.attributes.get_by_name("class"), (x, y, r, b), card));
            }
        }
        descendants_inside(child, card, out);
    }
}

fn assert_contained(component: &FrontendSurfaceComponent, class: &str, label: &str) {
    let tree = component.last_tree.as_ref().unwrap();
    let card = first_node_by_class(tree, class).unwrap();
    let rect = (card.layout.x, card.layout.y, card.layout.x + card.layout.width, card.layout.y + card.layout.height);
    let mut outside = Vec::new();
    descendants_inside(card, rect, &mut outside);
    assert!(outside.is_empty(), "{label}: {outside:#?}");
}

#[test]
fn desktop_cards_lay_their_content_out_for_their_own_size() {
    let mut component = widgets("layout");
    paint(&mut component, 1920, 1000);
    for (width, height, stacked) in [(360, 168, false), (480, 186, false), (640, 320, false), (720, 480, false), (360, 420, true), (420, 480, true)] {
        resize_to(&mut component, "media-1", width, height);
        let label = format!("media {width}x{height}");
        let tree = component.last_tree.as_ref().unwrap();
        let card = first_node_by_class(tree, "media-card").unwrap().layout;
        assert_eq!((card.width, card.height), (width as f32, height as f32), "{label}");
        assert_eq!(first_node_by_class(tree, "media-stacked").is_some(), stacked, "{label}");
        let art = first_node_by_class(tree, "media-art-frame").unwrap().layout;
        assert!(art.width >= 64.0 && art.width == art.height, "{label}: square artwork {art:?}");
        assert_contained(&component, "media-card", &label);
    }
    let art_at = |component: &mut FrontendSurfaceComponent, width, height| {
        resize_to(component, "media-1", width, height);
        first_node_by_class(component.last_tree.as_ref().unwrap(), "media-art-frame").unwrap().layout.width
    };
    assert!(art_at(&mut component, 720, 480) > art_at(&mut component, 480, 186) * 1.8, "artwork grows with the card");

    let mut points = Vec::new();
    for (width, height) in [(320, 248), (384, 268), (520, 360), (720, 480), (720, 248)] {
        resize_to(&mut component, "weather-1", width, height);
        let label = format!("weather {width}x{height}");
        let tree = component.last_tree.as_ref().unwrap();
        let card = first_node_by_class(tree, "weather-card").unwrap().layout;
        assert_eq!((card.width, card.height), (width as f32, height as f32), "{label}");
        assert_contained(&component, "weather-card", &label);
        let mut count = 0;
        fn count_points(node: &WidgetNode, count: &mut usize) {
            if node.attributes.get_by_name("class").is_some_and(|c| c.split_whitespace().any(|c| c == "weather-point"))
                && node.computed_style.display != mesh_core_elements::style::Display::None
                && node.layout.width > 0.0
            {
                *count += 1;
            }
            node.children.iter().for_each(|child| count_points(child, count));
        }
        count_points(tree, &mut count);
        points.push((width, height, count));
    }
    assert!(points[0].2 < points[3].2, "a larger card shows more of the forecast: {points:?}");
}

// MESH_WIDGET_PREVIEW_DIR=<dir> cargo test -p mesh-core-frontend-runtime --lib desktop_cards_preview -- --ignored
#[test]
#[ignore = "writes widget previews for inspection"]
fn desktop_cards_preview() {
    let Some(dir) = std::env::var_os("MESH_WIDGET_PREVIEW_DIR").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    for (label, media, weather, editing) in [
        ("default", (0, 0), (0, 0), false),
        ("small", (360, 168), (320, 248), false),
        ("large", (640, 320), (520, 360), false),
        ("tall", (360, 420), (384, 480), false),
        ("editing", (480, 186), (384, 268), true),
    ] {
        let mut component = widgets(&format!("preview-{label}"));
        let mut pixels = PixelBuffer::new(1920, 1000);
        let mut frame = |component: &mut FrontendSurfaceComponent, pixels: &mut PixelBuffer| {
            for _ in 0..3 {
                component
                    .paint_raster(&theme(), SurfaceExtent::unpadded(1920, 1000), pixels, 1.0)
                    .unwrap();
            }
        };
        frame(&mut component, &mut pixels);
        for (id, (width, height)) in [("media-1", media), ("weather-1", weather)] {
            if width == 0 { continue; }
            resize_widget(&mut component, id, width, height);
            frame(&mut component, &mut pixels);
        }
        if editing {
            component.focused_key = Some(reference(&component, "editToggle"));
            component
                .handle_input(&theme(), 1920, 1000, ComponentInput::KeyPressed { key: "Enter".into(), modifiers: Default::default() })
                .unwrap();
            frame(&mut component, &mut pixels);
        }
        std::fs::write(dir.join(format!("widgets-{label}-1920x1000.bgra")), pixels.data()).unwrap();
    }
}

#[test]
fn editing_a_card_offers_presets_and_keeps_the_surface_height_while_dragging() {
    let mut component = widgets("presets");
    paint(&mut component, 1920, 1000);
    let resting = root_height(&component);
    press(&mut component, "editToggle", 1920, 1000);
    paint(&mut component, 1920, 1000);
    paint(&mut component, 1920, 1000);
    let editing = root_height(&component);
    assert_eq!(editing, 1000.0, "editing fills the output so a drag reaches its bottom");

    let chip = |component: &FrontendSurfaceComponent, index: usize| {
        let tree = component.last_tree.as_ref().unwrap();
        let mut chips = Vec::new();
        fn walk(node: &WidgetNode, out: &mut Vec<String>) {
            if node.attributes.get_by_name("class").is_some_and(|c| c.split_whitespace().any(|c| c == "size-chip")) {
                out.push(node.mesh_key().unwrap().to_owned());
            }
            node.children.iter().for_each(|child| walk(child, out));
        }
        walk(tree, &mut chips);
        chips[index].clone()
    };
    let click = |component: &mut FrontendSurfaceComponent, key: String| {
        let tree = component.last_tree.take().unwrap();
        component.call_node_handler(&tree, &key, "click", &[]).unwrap();
        component.last_tree = Some(tree);
        paint(component, 1920, 1000);
        paint(component, 1920, 1000);
    };
    for (index, size) in [(0, (360.0, 168.0)), (2, (640.0, 320.0)), (1, (480.0, 186.0))] {
        let key = chip(&component, index);
        click(&mut component, key);
        let media = card(&component, "media-card");
        assert_eq!((media.width, media.height), size, "preset {index}");
        assert_eq!(root_height(&component), editing, "presets do not resize the surface");
    }
    let tree = component.last_tree.as_ref().unwrap();
    assert!(
        first_node_by_class(tree, "size-chip-on").is_some(),
        "the current preset is marked"
    );

    let (left, top, right, bottom) = bounds(&component, "resizeHandle");
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    component
        .handle_input(&theme(), 1920, 1000, ComponentInput::PointerButton { x, y, button: 0x110, pressed: true })
        .unwrap();
    for step in 1..=10 {
        let (px, py) = (x + step as f32 * 6.0, y + step as f32 * 6.0);
        component
            .handle_input(&theme(), 1920, 1000, ComponentInput::PointerMove { x: px, y: py })
            .unwrap();
        paint(&mut component, 1920, 1000);
        let (hl, ht, hr, hb) = bounds(&component, "resizeHandle");
        assert!(((hl + hr) / 2.0 - px).abs() <= 2.0 && ((ht + hb) / 2.0 - py).abs() <= 2.0, "the corner follows the pointer at step {step}: handle ({}, {}) pointer ({px}, {py}) card {:?}", (hl + hr) / 2.0, (ht + hb) / 2.0, card(&component, "media-card"));
        assert_eq!(root_height(&component), editing, "dragging does not resize the surface");
    }
    component
        .handle_input(&theme(), 1920, 1000, ComponentInput::PointerButton { x: x + 60.0, y: y + 60.0, button: 0x110, pressed: false })
        .unwrap();
    press(&mut component, "libraryDone", 1920, 1000);
    paint(&mut component, 1920, 1000);
    assert!(first_node_with_ref(component.last_tree.as_ref().unwrap(), "resizeHandle").is_none());
    assert!(root_height(&component) < editing && root_height(&component) >= resting);
}

#[test]
fn desktop_spectrum_remeasures_shadow_when_playback_changes() {
    let mut component = widgets("spectrum-shadow");
    let theme = themed("bubblegum", "Bubblegum");
    let frame = |component: &mut FrontendSurfaceComponent| {
        let size = component.measured_size.unwrap_or((1920, 1000));
        let padded = (size.0, size.1 + component.paint_overflow.bottom);
        let mut pixels = PixelBuffer::new(padded.0, padded.1);
        component.request_paint();
        component
            .paint_raster(&theme, SurfaceExtent::padded(size, padded), &mut pixels, 1.0)
            .unwrap();
        pixels
    };
    frame(&mut component);
    resize_widget(&mut component, "media-1", 640, 360);
    frame(&mut component);
    frame(&mut component);
    let size = component.measured_size.unwrap();
    for active in [false, true, false] {
        update(
            &mut component,
            "mesh.visualizer",
            serde_json::json!({"available":true,"active":active,"bars":vec![0.5;24]}),
        );
        frame(&mut component);
        assert_eq!(component.measured_size, Some(size));
        assert_eq!(component.paint_overflow.bottom, if active { 6 } else { 0 });
        let pixels = frame(&mut component);
        if active {
            let strip = card(&component, "spectrum-strip");
            assert_eq!(strip.width, 640.0);
            let x = (strip.x + strip.width / 2.0) as usize;
            let y = size.1 as usize + 5;
            assert_eq!(pixels.data()[4 * (y * size.0 as usize + x) + 3], 255);
        }
    }
}

/// Reported live: moving one widget shifted every other one. Widgets at their
/// default place are drawn by the stylesheet; the first move used to pin all
/// of them from script-side measurements that disagreed with that layout.
#[test]
fn moving_a_widget_leaves_the_others_in_place() {
    // Each widget's slot including its spectrum, in board order (media, then weather).
    let painted = |component: &FrontendSurfaceComponent, index: usize| {
        fn cards<'a>(node: &'a WidgetNode, out: &mut Vec<&'a WidgetNode>) {
            if node.attributes.get_by_name("class").is_some_and(|c| c.split_whitespace().any(|c| c == "widget-slot")) {
                out.push(node);
            }
            node.children.iter().for_each(|child| cards(child, out));
        }
        let mut found = Vec::new();
        cards(component.last_tree.as_ref().unwrap(), &mut found);
        let bounds = mesh_core_render::display_list::widget_subtree_visual_bounds(found[index]).unwrap();
        (bounds.x.round(), bounds.y.round())
    };
    let mut component = widgets("move");
    paint(&mut component, 1920, 1000);
    paint(&mut component, 1920, 1000);
    let media = painted(&component, 0);
    let weather = painted(&component, 1);
    let key = component.root_instance_key().to_owned();
    component
        .call_namespaced_handler(
            &format!("__mesh_embed__::{key}::onMove"),
            &[serde_json::json!("media-1"), serde_json::json!(40), serde_json::json!(120), serde_json::json!(true)],
        )
        .unwrap();
    paint(&mut component, 1920, 1000);
    paint(&mut component, 1920, 1000);
    assert_eq!(painted(&component, 0), (media.0 + 40.0, media.1 + 120.0), "the moved card follows the drag exactly");
    assert_eq!(painted(&component, 1), weather, "the other card does not move");
}

/// Reported in a headless drag: in edit mode a default-placed card moved
/// about 9% further than the pointer (−110 px for a −100 px drag).
#[test]
fn an_editing_drag_moves_a_default_placed_card_exactly() {
    let painted = |component: &FrontendSurfaceComponent, index: usize| {
        fn cards<'a>(node: &'a WidgetNode, out: &mut Vec<&'a WidgetNode>) {
            if node.attributes.get_by_name("class").is_some_and(|c| c.split_whitespace().any(|c| c == "widget-slot")) {
                out.push(node);
            }
            node.children.iter().for_each(|child| cards(child, out));
        }
        let mut found = Vec::new();
        cards(component.last_tree.as_ref().unwrap(), &mut found);
        let bounds = mesh_core_render::display_list::widget_subtree_visual_bounds(found[index]).unwrap();
        (bounds.x.round(), bounds.y.round())
    };
    for (width, height) in [(1920, 879), (1920, 1006), (1887, 1006), (1760, 990)] {
    let mut component = widgets("edit-move");
    paint(&mut component, width, height);
    paint(&mut component, width, height);
    press(&mut component, "editToggle", width, height);
    paint(&mut component, width, height);
    paint(&mut component, width, height);
    let media = painted(&component, 0);
    let (left, top, right, bottom) = bounds(&component, "moveHandle");
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    component
        .handle_input(&theme(), width, height, ComponentInput::PointerButton { x, y, button: 0x110, pressed: true })
        .unwrap();
    for step in 1..=10 {
        let (px, py) = (x + step as f32 * 10.0, y + step as f32 * 5.0);
        component
            .handle_input(&theme(), width, height, ComponentInput::PointerMove { x: px, y: py })
            .unwrap();
        paint(&mut component, width, height);
    }
    component
        .handle_input(&theme(), width, height, ComponentInput::PointerButton { x: x + 100.0, y: y + 50.0, button: 0x110, pressed: false })
        .unwrap();
    paint(&mut component, width, height);
    paint(&mut component, width, height);
    assert_eq!(painted(&component, 0), (media.0 + 100.0, media.1 + 50.0), "the card follows the drag exactly at {width}x{height}");
    }
}

/// Reported live: in edit mode a widget dragged toward the bottom-right corner
/// left the board. The board spans the output between the bar and the dock,
/// so the card was cut off at the dock and the parts that escaped the surface
/// were drawn a second time as overflow popups.
#[test]
fn a_widget_dragged_past_the_corner_stays_on_the_board_while_editing() {
    let (width, height) = (1920, 879);
    let mut component = widgets("corner");
    paint(&mut component, width, height);
    paint(&mut component, width, height);
    press(&mut component, "editToggle", width, height);
    paint(&mut component, width, height);
    paint(&mut component, width, height);
    let key = component.root_instance_key().to_owned();
    let steps: [(&str, Vec<serde_json::Value>); 3] = [
        ("onMove", vec![serde_json::json!("media-1"), serde_json::json!(900), serde_json::json!(500), serde_json::json!(true)]),
        ("onMove", vec![serde_json::json!("media-1"), serde_json::json!(2400), serde_json::json!(1400), serde_json::json!(true)]),
        // The large size grows the card past the bottom-right corner.
        ("onPreset", vec![serde_json::json!("media-1"), serde_json::json!("large")]),
    ];
    for (handler, args) in steps {
        component
            .call_namespaced_handler(&format!("__mesh_embed__::{key}::{handler}"), &args)
            .unwrap();
        paint(&mut component, width, height);
        paint(&mut component, width, height);
        let tree = component.last_tree.as_ref().unwrap();
        let board = first_node_with_ref(tree, "widgetDesktop").unwrap().layout;
        assert_eq!(board.height, height as f32, "the editing board fills the surface");
        let card = first_node_by_class(tree, "widget-card").unwrap();
        // Layout bounds under the slot's `translate`.
        let placed = find_node_bounds_by_key(tree, card.mesh_key().unwrap(), 0.0, 0.0).unwrap();
        assert!(
            placed.2 <= board.x + board.width + 0.5 && placed.3 <= board.y + board.height + 0.5,
            "{handler}{args:?}: card at {placed:?} leaves the board {board:?}"
        );
    }
}

#[test]
fn moving_a_large_player_up_keeps_it_on_the_desktop_after_editing() {
    let mut component = widgets("player-layer");
    let (width, height) = (1920, 900);
    paint(&mut component, width, height);
    paint(&mut component, width, height);
    press(&mut component, "editToggle", width, height);
    let key = component.root_instance_key().to_owned();
    for (handler, args) in [
        ("onPreset", serde_json::json!(["media-1", "large"])),
        ("onMove", serde_json::json!(["media-1", 0, -160, true])),
        ("onDone", serde_json::json!([])),
    ] {
        component
            .call_namespaced_handler(
                &format!("__mesh_embed__::{key}::{handler}"),
                args.as_array().unwrap(),
            )
            .unwrap();
        paint(&mut component, width, height);
    }
    // A fitted desktop can be shorter than the unshifted large player.
    for h in [500, 500, height] {
        paint(&mut component, width, h);
        assert!(component.child_surface_requests().is_empty(), "desktop widget escaped at {h}px");
    }
}

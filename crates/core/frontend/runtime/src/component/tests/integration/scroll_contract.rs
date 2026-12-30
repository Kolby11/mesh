use super::*;
use mesh_core_interaction::find_scrollable_at_with_limits;
use mesh_core_render::{FractionalScale, PixelBuffer};
use mesh_core_theme::Theme;

#[test]
fn retained_scroll_repaints_displaced_overlay_pixels() {
    let source = r#"
<template><box class="host"><scroll class="viewport"><box class="content" /></scroll><box class="overlay" /></box></template>
<style>
.host { width: 200px; height: 140px; background-color: #222222; }
.viewport { width: 160px; height: 120px; overflow-x: auto; }
.content { width: 400px; height: 400px; flex-shrink: 0; background-color: #334455; }
.overlay { position: absolute; left: 44px; top: 50px; width: 34px; height: 12px; background-color: #cc0000; }
</style>"#;
    let glass = source.replace("width: 200px; height: 140px; background-color: #222222;", "width: 160px; height: 120px; backdrop-filter: refract(5px 80px); background-color: #22222222;")
        .replace("background-color: #334455;", "background-color: #33445533;");
    for (source, scale) in [
        (source, 1.0),
        (source, 1.25),
        (glass.as_str(), 0.5),
        (glass.as_str(), 1.25),
    ] {
        let theme = Theme::new("empty", "Empty");
        let mut component = test_frontend_component(source);
        Arc::make_mut(&mut component.settings)
            .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
        let extent = SurfaceExtent::unpadded(200, 140);
        let scaling = FractionalScale::new(scale);
        let mut pixels =
            PixelBuffer::new(scaling.physical_extent(200), scaling.physical_extent(140));
        component
            .paint_raster(&theme, extent, &mut pixels, scale)
            .unwrap();
        if source == glass {
            assert!(component.retained_display_list.paint_commands().iter().any(|c| c.kind == mesh_core_render::display_list::DisplayPaintCommandKind::ApplyBackdropRim));
        }
        for (dx, dy) in [(0.0, -8.0), (-8.0, -16.0), (4.0, 12.0)] {
            component
                .handle_input(
                    &theme,
                    200,
                    140,
                    ComponentInput::TwoFingerScroll {
                        x: 25.0,
                        y: 30.0,
                        dx,
                        dy,
                    },
                )
                .unwrap();
            component
                .paint_raster(&theme, extent, &mut pixels, scale)
                .unwrap();
            let selected = component.retained_display_list.select_paint_commands(
                Some(DamageRect {
                    x: 0,
                    y: 0,
                    width: 200,
                    height: 140,
                }),
                mesh_core_render::DisplayListRepaintPolicy::FullSurface,
            );
            let mut reference = PixelBuffer::new(pixels.width(), pixels.height());
            mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics(
                &selected,
                &mut reference,
                scale,
                None,
                None,
                None,
                None,
            );
            let bad = reference
                .data()
                .chunks_exact(4)
                .zip(pixels.data().chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(bad, 0, "scale {scale}, dy {dy}");
        }
        assert!(component.scroll_shifted_frames > 0);
    }
}

#[test]
fn scroll_contract_handles_repeated_input_without_script_or_theme_rules() {
    let theme = Theme::new("empty", "Empty");
    for tag in ["scroll-area", "scroll", "scroll-view"] {
        for horizontal in [false, true] {
            for scale in [1.0, 1.25, 2.0] {
                let axis_style = if horizontal {
                    "overflow-x: auto; overflow-y: hidden; flex-direction: row;"
                } else {
                    ""
                };
                let source = format!(
                    r#"
<template><box class="host"><{tag} class="viewport"><box class="content" /></{tag}></box></template>
<style>
.host {{ width: 200px; height: 140px; }}
.viewport {{ width: 120px; height: 80px; {axis_style} }}
.content {{ width: 600px; height: 480px; flex-shrink: 0; }}
</style>
"#
                );
                let mut component = test_frontend_component(&source);
                Arc::make_mut(&mut component.settings)
                    .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
                let scaling = FractionalScale::new(scale);
                let mut pixels =
                    PixelBuffer::new(scaling.physical_extent(200), scaling.physical_extent(140));
                let extent = SurfaceExtent::unpadded(200, 140);
                component
                    .paint_raster(&theme, extent, &mut pixels, scale)
                    .unwrap();
                let tree = component.last_tree.as_ref().unwrap();
                let viewport = first_node_by_tag(tree, "scroll").unwrap();
                let id = viewport.id;
                let layout = viewport.layout;
                let content_layout = viewport.children[0].layout;
                let metrics = viewport.resolved_scroll_metrics();
                let max = if horizontal {
                    metrics.max_x
                } else {
                    metrics.max_y
                };
                assert!(max > 0.0, "<{tag}> must scroll with an empty theme");
                let (x, y) = (layout.x + 10.0, layout.y + 10.0);
                let mut expected = 0.0_f32;
                for step in 0..160 {
                    let delta = if step < 80 { 9.25 } else { -9.25 };
                    let hit =
                        find_scrollable_at_with_limits(component.last_tree.as_ref().unwrap(), x, y)
                            .expect("scroll ownership survives boundary reversal");
                    assert_eq!(hit.node_id, id);
                    let wheel = step % 3 == 0;
                    let distance = if wheel { delta * 15.0 / 28.0 } else { delta };
                    let (dx, dy) = if horizontal {
                        (-distance, 0.0)
                    } else {
                        (0.0, -distance)
                    };
                    let input = if wheel {
                        ComponentInput::Scroll { x, y, dx, dy }
                    } else {
                        ComponentInput::TwoFingerScroll { x, y, dx, dy }
                    };
                    component.handle_input(&theme, 200, 140, input).unwrap();
                    component
                        .paint_raster(&theme, extent, &mut pixels, scale)
                        .unwrap();
                    expected = (expected + delta).clamp(0.0, max);
                    let viewport =
                        first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll").unwrap();
                    let metrics = viewport.resolved_scroll_metrics();
                    let actual = if horizontal { metrics.x } else { metrics.y };
                    assert!(
                        (actual - expected).abs() < 0.001,
                        "<{tag}>, horizontal={horizontal}, scale={scale}, step={step}: {actual} != {expected}"
                    );
                    assert_eq!(viewport.layout, layout);
                    assert_eq!(viewport.children[0].layout, content_layout);
                    assert_eq!(
                        if horizontal {
                            metrics.max_x
                        } else {
                            metrics.max_y
                        },
                        max
                    );
                }
                assert!(expected.abs() < 0.001, "reverse input reaches the start");
            }
        }
    }
}

#[test]
fn windowed_list_rebuilds_its_window_around_the_scroll_position() {
    let theme = Theme::new("empty", "Empty");
    let source = r#"
<template><box class="host"><scroll class="viewport"><box class="list">{#for item in items window=20 overscan=2}<box class="row"><text>{item}</text></box>{/for}</box></scroll></box></template>
<script lang="luau">
items = {}
for i = 1, 200 do
  items[i] = i
end
</script>
<style>
.host { width: 200px; height: 140px; }
.viewport { width: 120px; height: 100px; }
.list { flex-direction: column; }
.row { height: 20px; flex-shrink: 0; }
</style>
"#;
    let mut component = test_frontend_component(source);
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    let extent = SurfaceExtent::unpadded(200, 140);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();

    let list_children = |component: &FrontendSurfaceComponent| {
        let tree = component.last_tree.as_ref().unwrap();
        first_node_by_tag(tree, "scroll").unwrap().children[0]
            .children
            .len()
    };
    let content_max = |component: &FrontendSurfaceComponent| {
        let tree = component.last_tree.as_ref().unwrap();
        first_node_by_tag(tree, "scroll")
            .unwrap()
            .resolved_scroll_metrics()
            .max_y
    };
    // The first paint measures the row pitch and shrinks the window to the
    // five visible rows plus two overscan (027303fc), then one trailing spacer.
    assert_eq!(list_children(&component), 7 + 1);
    let max = content_max(&component);
    assert!(max > 3_000.0, "spacers keep the full scroll extent: {max}");
    assert!(!rendered_text(&component).contains(&"100".to_string()));

    let scroll_tree = component.last_tree.as_ref().unwrap();
    let viewport = first_node_by_tag(scroll_tree, "scroll").unwrap();
    let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
    component
        .handle_input(
            &theme,
            200,
            140,
            ComponentInput::TwoFingerScroll {
                x,
                y,
                dx: 0.0,
                dy: -2_000.0,
            },
        )
        .unwrap();
    for _ in 0..4 {
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
    }

    let text = rendered_text(&component);
    assert!(text.contains(&"100".to_string()), "{text:?}");
    assert!(!text.contains(&"1".to_string()), "{text:?}");
    assert!(
        list_children(&component) < 40,
        "only the window plus spacers is built"
    );
    let tree = component.last_tree.as_ref().unwrap();
    let viewport = first_node_by_tag(tree, "scroll").unwrap();
    let metrics = viewport.resolved_scroll_metrics();
    assert!(
        (metrics.y - 2_000.0).abs() < 1.0,
        "scroll offset survives the rebuild: {}",
        metrics.y
    );
    assert!((metrics.max_y - max).abs() < 1.0, "extent is unchanged");
}

/// A scroller holding `rows` items; `row_style` varies the height of row 5.
fn list_source(rows: usize, header: &str, row_class: &str, extra_style: &str) -> String {
    format!(
        r#"
<template><box class="host"><scroll class="viewport"><box class="list">{{#for item in items {header}}}<box class="{row_class}"><text>{{item}}</text></box>{{/for}}</box></scroll></box></template>
<script lang="luau">
items = {{}}
for i = 1, {rows} do
  items[i] = i
end
</script>
<style>
.host {{ width: 200px; height: 140px; }}
.viewport {{ width: 120px; height: 100px; }}
.list {{ flex-direction: column; }}
.row {{ height: 20px; flex-shrink: 0; }}
{extra_style}
</style>
"#
    )
}

fn paint_frames(
    component: &mut FrontendSurfaceComponent,
    theme: &Theme,
    pixels: &mut PixelBuffer,
    frames: usize,
) {
    let extent = SurfaceExtent::unpadded(200, 140);
    for _ in 0..frames {
        component.paint_raster(theme, extent, pixels, 1.0).unwrap();
    }
}

fn scroll_list_children(component: &FrontendSurfaceComponent) -> usize {
    first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll")
        .unwrap()
        .children[0]
        .children
        .len()
}

#[test]
fn large_plain_list_is_windowed_automatically_and_scrolls_like_a_full_one() {
    let theme = Theme::new("empty", "Empty");
    let mut component = test_frontend_component(&list_source(2_000, "", "row", ""));
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 4);

    let tree = component.last_tree.as_ref().unwrap();
    let viewport = first_node_by_tag(tree, "scroll").unwrap();
    let max = viewport.resolved_scroll_metrics().max_y;
    assert!(
        scroll_list_children(&component) < 40,
        "only a window of the 2,000 rows is built"
    );
    assert!(
        (max - (2_000.0 * 20.0 - 100.0)).abs() < 1.0,
        "scroll extent equals the full list's: {max}"
    );

    let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
    component
        .handle_input(
            &theme,
            200,
            140,
            ComponentInput::TwoFingerScroll {
                x,
                y,
                dx: 0.0,
                dy: -50_000.0,
            },
        )
        .unwrap();
    paint_frames(&mut component, &theme, &mut pixels, 4);
    let text = rendered_text(&component);
    assert!(text.contains(&"2000".to_string()), "{text:?}");
    assert!(!text.contains(&"1".to_string()), "{text:?}");
    assert!(scroll_list_children(&component) < 40);
    let viewport = first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll").unwrap();
    assert!((viewport.resolved_scroll_metrics().y - max).abs() < 1.0);
}

#[test]
fn large_plain_list_with_uneven_rows_windows_through_scroll_jumps() {
    let theme = Theme::new("empty", "Empty");
    let source = list_source(2_000, "", "row", "").replace(
        r#"<box class="row">"#,
        r#"<box class="row" style:height={item % 7 == 0 and "55px" or "20px"}>"#,
    );
    let mut component = test_frontend_component(&source);
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 6);
    assert!(
        scroll_list_children(&component) < 100,
        "uneven rows are windowed, {} built",
        scroll_list_children(&component)
    );

    let viewport = first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll").unwrap();
    let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
    for _ in 0..4 {
        component
            .handle_input(
                &theme,
                200,
                140,
                ComponentInput::TwoFingerScroll {
                    x,
                    y,
                    dx: 0.0,
                    dy: -100_000.0,
                },
            )
            .unwrap();
        paint_frames(&mut component, &theme, &mut pixels, 6);
    }
    let text = rendered_text(&component);
    assert!(text.contains(&"2000".to_string()), "{text:?}");
    assert!(!text.contains(&"1".to_string()), "{text:?}");
    assert!(scroll_list_children(&component) < 100);

    component
        .handle_input(
            &theme,
            200,
            140,
            ComponentInput::TwoFingerScroll {
                x,
                y,
                dx: 0.0,
                dy: 100_000.0,
            },
        )
        .unwrap();
    paint_frames(&mut component, &theme, &mut pixels, 6);
    let text = rendered_text(&component);
    assert!(text.contains(&"1".to_string()), "{text:?}");
    assert!(!text.contains(&"2000".to_string()), "{text:?}");
    assert!(scroll_list_children(&component) < 100);
}

#[test]
fn a_windowed_list_is_settled_by_its_first_paint() {
    let theme = Theme::new("empty", "Empty");
    let mut component = test_frontend_component(&list_source(2_000, "", "row", ""));
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 1);
    let viewport = first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll").unwrap();
    let max = viewport.resolved_scroll_metrics().max_y;
    assert!(
        (max - (2_000.0 * 20.0 - 100.0)).abs() < 1.0,
        "the first presented frame already has the full scroll extent: {max}"
    );
    assert!(scroll_list_children(&component) < 40);
    assert!(
        !component.wants_render(),
        "nothing is left to settle after the first paint"
    );
}

/// Counts the nodes a pruned traversal descends into.
struct CountingExtents<'a> {
    inner: &'a dyn mesh_core_interaction::PaintedExtents,
    visited: std::cell::Cell<usize>,
}

impl mesh_core_interaction::PaintedExtents for CountingExtents<'_> {
    fn subtree_bounds(
        &self,
        id: mesh_core_elements::NodeId,
    ) -> Option<mesh_core_interaction::ContentBounds> {
        self.inner.subtree_bounds(id)
    }

    fn is_retained_scroll_owner(&self, id: mesh_core_elements::NodeId) -> bool {
        self.visited.set(self.visited.get() + 1);
        self.inner.is_retained_scroll_owner(id)
    }
}

/// Pruned hit tests must agree with the full traversal at every point, at the
/// top, in the middle and at the end of a fully built uneven list.
#[test]
fn painted_extent_pruning_matches_the_full_hit_test_on_a_scrolled_uneven_list() {
    use mesh_core_interaction::{
        PaintedExtents, pointer_event_handler_hit, pointer_event_handler_hit_pruned,
        pointer_hit_test, pointer_hit_test_pruned, pointer_press_hit, pointer_press_hit_pruned,
    };
    let theme = Theme::new("empty", "Empty");
    let source = list_source(90, "", "row", "")
        .replace(
            r#"<box class="row">"#,
            r#"<button class="row" onclick={function() end} style:height={item == 5 and "55px" or "20px"}>"#,
        )
        .replace("</text></box>{/for}", "</text></button>{/for}");
    let mut component = test_frontend_component(&source);
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 4);
    assert_eq!(scroll_list_children(&component), 90);

    let viewport = first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll").unwrap();
    let (vx, vy) = (viewport.layout.x, viewport.layout.y);
    for scroll in [0.0_f32, -1_234.0, -50_000.0] {
        if scroll != 0.0 {
            component
                .handle_input(
                    &theme,
                    200,
                    140,
                    ComponentInput::TwoFingerScroll {
                        x: vx + 10.0,
                        y: vy + 10.0,
                        dx: 0.0,
                        dy: scroll,
                    },
                )
                .unwrap();
        }
        paint_frames(&mut component, &theme, &mut pixels, 4);
        let extents = component
            .painted_extents()
            .expect("a settled component exposes its painted extents");
        let tree = component.last_tree.as_ref().unwrap();
        for yi in -2..150 {
            for xi in (-2..210).step_by(7) {
                let (x, y) = (xi as f32 + 0.5, yi as f32 + 0.5);
                let dyn_extents = Some(&extents as &dyn PaintedExtents);
                assert_eq!(
                    pointer_hit_test(tree, x, y),
                    pointer_hit_test_pruned(tree, x, y, dyn_extents),
                    "hit at ({x}, {y}) scrolled {scroll}"
                );
                let full = pointer_press_hit(tree, x, y);
                let pruned = pointer_press_hit_pruned(tree, x, y, dyn_extents);
                assert_eq!(
                    full.target.map(|hit| (hit.key, hit.bounds)),
                    pruned.target.map(|hit| (hit.key, hit.bounds)),
                    "press at ({x}, {y}) scrolled {scroll}"
                );
                assert_eq!(
                    pointer_event_handler_hit(tree, x, y, "click").map(|hit| (hit.key, hit.bounds)),
                    pointer_event_handler_hit_pruned(tree, x, y, "click", dyn_extents)
                        .map(|hit| (hit.key, hit.bounds)),
                    "click handler at ({x}, {y}) scrolled {scroll}"
                );
            }
        }
        let counting = CountingExtents {
            inner: &extents,
            visited: std::cell::Cell::new(0),
        };
        let (x, y) = (vx + 10.0, vy + 10.0);
        pointer_hit_test_pruned(tree, x, y, Some(&counting as &dyn PaintedExtents));
        eprintln!("scroll {scroll}: visited {}", counting.visited.get());
        assert!(
            counting.visited.get() < 40,
            "a hit visits {} of 90 rows' nodes",
            counting.visited.get()
        );
    }
}

#[test]
fn short_plain_list_is_untouched() {
    let theme = Theme::new("empty", "Empty");
    let mut component = test_frontend_component(&list_source(60, "", "row", ""));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 3);
    assert_eq!(scroll_list_children(&component), 60);
}

#[test]
fn focused_row_stays_built_when_a_windowed_list_scrolls_away() {
    let theme = Theme::new("empty", "Empty");
    let source = list_source(2_000, "", "row", "").replace(
        r#"<box class="row"><text>{item}</text></box>"#,
        r#"<button class="row"><text>{item}</text></button>"#,
    );
    let mut component = test_frontend_component(&source);
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 4);

    let tree = component.last_tree.as_ref().unwrap();
    let list = &first_node_by_tag(tree, "scroll").unwrap().children[0];
    let focused = list.children[3]
        .mesh_key()
        .expect("row has a key")
        .to_owned();
    component.focused_key = Some(focused.clone());
    let viewport = first_node_by_tag(tree, "scroll").unwrap();
    let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
    component
        .handle_input(
            &theme,
            200,
            140,
            ComponentInput::TwoFingerScroll {
                x,
                y,
                dx: 0.0,
                dy: -1_000.0,
            },
        )
        .unwrap();
    paint_frames(&mut component, &theme, &mut pixels, 4);

    let text = rendered_text(&component);
    assert!(
        text.contains(&"51".to_string()),
        "window followed the scroll: {text:?}"
    );
    let list = &first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll")
        .unwrap()
        .children[0];
    assert!(
        list.children
            .iter()
            .any(|child| child.mesh_key() == Some(focused.as_str())),
        "the focused row is still built"
    );
    assert!(
        list.children.len() < 120,
        "only the window and the focused span is built"
    );
}

#[test]
fn first_build_of_a_long_list_covers_a_tall_surface() {
    let theme = Theme::new("empty", "Empty");
    let mut component = test_frontend_component(&list_source(2_000, "", "row", ""));
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 1_600);
    let extent = SurfaceExtent::unpadded(200, 1_600);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    // Before measuring, the build covers the surface (1,600 px at the smallest
    // assumed 16 px item is 100 items, plus overscan); the first paint then
    // measures the rows and settles on the 100 px viewport's five rows plus
    // overscan and the spacers.
    let first_frame = scroll_list_children(&component);
    assert!(
        (5..=12).contains(&first_frame),
        "the first frame settles on the viewport's rows: {first_frame}"
    );
    paint_frames(&mut component, &theme, &mut pixels, 3);
    assert_eq!(scroll_list_children(&component), first_frame);
}

#[test]
fn a_row_keeps_its_node_identity_after_leaving_and_re_entering_the_window() {
    let theme = Theme::new("empty", "Empty");
    let mut component = test_frontend_component(&list_source(2_000, "", "row", ""));
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 4);

    let identity = |component: &FrontendSurfaceComponent| {
        let list = &first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll")
            .unwrap()
            .children[0];
        let row = &list.children[3];
        (row.id, row.mesh_key().map(str::to_owned))
    };
    let before = identity(&component);
    assert!(before.1.is_some());

    let tree = component.last_tree.as_ref().unwrap();
    let viewport = first_node_by_tag(tree, "scroll").unwrap();
    let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
    for dy in [-50_000.0, 50_000.0] {
        component
            .handle_input(
                &theme,
                200,
                140,
                ComponentInput::TwoFingerScroll { x, y, dx: 0.0, dy },
            )
            .unwrap();
        paint_frames(&mut component, &theme, &mut pixels, 4);
        if dy < 0.0 {
            assert!(
                !rendered_text(&component).contains(&"4".to_string()),
                "row 4 was unbuilt while the end of the list was shown"
            );
        }
    }
    assert!(rendered_text(&component).contains(&"4".to_string()));
    assert_eq!(identity(&component), before);
}

/// A `wl_pointer` wheel detent is 15 axis units; touchpad motion is already in
/// logical pixels.
#[test]
fn a_wheel_notch_moves_28_px_and_touchpad_motion_maps_one_to_one() {
    let theme = Theme::new("empty", "Empty");
    let source = list_source(90, "", "row", "");
    let notch = mesh_core_wayland::WHEEL_AXIS_UNITS_PER_DETENT;
    let wheel = |dy| move |x, y| ComponentInput::Scroll { x, y, dx: 0.0, dy };
    let finger = |dy| move |x, y| ComponentInput::TwoFingerScroll { x, y, dx: 0.0, dy };
    let scrolled = |inputs: &[&dyn Fn(f32, f32) -> ComponentInput]| {
        let mut component = test_frontend_component(&source);
        Arc::make_mut(&mut component.settings)
            .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
        let mut pixels = PixelBuffer::new(200, 140);
        paint_frames(&mut component, &theme, &mut pixels, 4);
        let viewport = first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll").unwrap();
        let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
        for input in inputs {
            component
                .handle_input(&theme, 200, 140, input(x, y))
                .unwrap();
        }
        paint_frames(&mut component, &theme, &mut pixels, 1);
        first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll")
            .unwrap()
            .resolved_scroll_metrics()
            .y
    };
    assert_eq!(scrolled(&[&wheel(-notch)]), 28.0);
    assert_eq!(scrolled(&[&wheel(-3.0 * notch)]), 84.0);
    let quarter = wheel(-notch / 4.0);
    assert_eq!(scrolled(&[&quarter]), 7.0);
    assert_eq!(scrolled(&[&quarter, &quarter, &quarter, &quarter]), 28.0);
    assert_eq!(scrolled(&[&wheel(-3.0 * notch), &wheel(notch)]), 56.0);
    assert_eq!(scrolled(&[&finger(-15.0)]), 15.0);
}

/// Debug-profile comparison; run with
/// `cargo test -p mesh-core-frontend-runtime --lib windowed_list_profile -- --ignored --nocapture`.
#[test]
#[ignore = "measurement, not a gate"]
fn windowed_list_profile() {
    let theme = Theme::new("empty", "Empty");
    let rows: usize = std::env::var("MESH_PROFILE_ROWS")
        .ok()
        .and_then(|rows| rows.parse().ok())
        .unwrap_or(2_000);
    let uneven = std::env::var_os("MESH_PROFILE_UNEVEN").is_some();
    let source = |header: &str| {
        let markup = format!(
            r#"
<template><box class="host"><scroll class="viewport"><box class="list">{{#for item in items {header}}}<box class="row"><text>{{item}}</text></box>{{/for}}</box></scroll></box></template>
<script lang="luau">
items = {{}}
for i = 1, {rows} do
  items[i] = i
end
</script>
<style>
.host {{ width: 200px; height: 140px; }}
.viewport {{ width: 120px; height: 100px; }}
.list {{ flex-direction: column; }}
.row {{ height: 20px; flex-shrink: 0; }}
</style>
"#
        );
        if uneven {
            markup.replace(
                r#"<box class="row">"#,
                r#"<box class="row" style:height={item == 5 and "55px" or "20px"}>"#,
            )
        } else {
            markup
        }
    };
    let extent = SurfaceExtent::unpadded(200, 140);
    let variants: &[(&str, &str)] = if std::env::var_os("MESH_PROFILE_UNWINDOWED_ONLY").is_some() {
        &[("plain", "")]
    } else {
        &[("plain", ""), ("window=20", "window=20 overscan=2")]
    };
    for &(label, header) in variants {
        let mut first_paint = Vec::new();
        let mut settle = Vec::new();
        let mut scroll_frame = Vec::new();
        let iterations: usize = std::env::var("MESH_PROFILE_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3);
        let frames: usize = std::env::var("MESH_PROFILE_FRAMES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(20);
        for _ in 0..iterations {
            let mut component = test_frontend_component(&source(header));
            Arc::make_mut(&mut component.settings)
                .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
            let mut pixels = PixelBuffer::new(200, 140);
            let started = std::time::Instant::now();
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            first_paint.push(started.elapsed().as_secs_f64() * 1e3);
            // Let a list that is rebuilt after measurement (windowed or full)
            // settle, timing that frame separately from steady scrolling.
            let started = std::time::Instant::now();
            for _ in 0..3 {
                component
                    .paint_raster(&theme, extent, &mut pixels, 1.0)
                    .unwrap();
            }
            settle.push(started.elapsed().as_secs_f64() * 1e3);
            let viewport = first_node_by_tag(component.last_tree.as_ref().unwrap(), "scroll")
                .unwrap()
                .layout;
            let (x, y) = (viewport.x + 10.0, viewport.y + 10.0);
            let started = std::time::Instant::now();
            for _ in 0..frames {
                component
                    .handle_input(
                        &theme,
                        200,
                        140,
                        ComponentInput::TwoFingerScroll {
                            x,
                            y,
                            dx: 0.0,
                            dy: -30.0,
                        },
                    )
                    .unwrap();
                component
                    .paint_raster(&theme, extent, &mut pixels, 1.0)
                    .unwrap();
            }
            scroll_frame.push(started.elapsed().as_secs_f64() * 1e3 / frames as f64);
            if std::env::var_os("MESH_PROFILE_COUNTS").is_some() {
                let scope = mesh_core_elements::frame_work::Scope::new(true);
                component
                    .handle_input(
                        &theme,
                        200,
                        140,
                        ComponentInput::TwoFingerScroll {
                            x,
                            y,
                            dx: 0.0,
                            dy: -30.0,
                        },
                    )
                    .unwrap();
                component
                    .paint_raster(&theme, extent, &mut pixels, 1.0)
                    .unwrap();
                let counts: Vec<_> = scope
                    .snapshot()
                    .into_iter()
                    .filter(|(_, count)| *count > 0)
                    .collect();
                println!("{label} rows={rows} scroll-frame visits: {counts:?}");
            }
        }
        println!(
            "{label} rows={rows}: first paint ms {first_paint:.1?}; settle (3 frames) ms {settle:.1?}; scroll frame ms {scroll_frame:.2?}"
        );
    }
}

#[test]
fn large_wrapping_grid_is_windowed_by_whole_lines() {
    let theme = Theme::new("empty", "Empty");
    // 120 px wide grid, 20 px cells and 4 px gaps: five cells per line, a
    // 24 px line pitch and 400 lines.
    let source = list_source(
        2_000,
        "",
        "row",
        ".list { flex-direction: row; flex-wrap: wrap; width: 120px; gap: 4px; }\n.row { width: 20px; }",
    );
    let mut component = test_frontend_component(&source);
    Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    let mut pixels = PixelBuffer::new(200, 140);
    paint_frames(&mut component, &theme, &mut pixels, 4);

    let built = scroll_list_children(&component);
    assert!(built < 80, "only a window of the grid is built: {built}");
    let tree = component.last_tree.as_ref().unwrap();
    let viewport = first_node_by_tag(tree, "scroll").unwrap();
    let max = viewport.resolved_scroll_metrics().max_y;
    assert!(
        (max - (400.0 * 24.0 - 4.0 - 100.0)).abs() < 1.0,
        "scroll extent equals the full grid's: {max}"
    );

    let (x, y) = (viewport.layout.x + 10.0, viewport.layout.y + 10.0);
    component
        .handle_input(
            &theme,
            200,
            140,
            ComponentInput::TwoFingerScroll { x, y, dx: 0.0, dy: -4_800.0 },
        )
        .unwrap();
    paint_frames(&mut component, &theme, &mut pixels, 4);
    let tree = component.last_tree.as_ref().unwrap();
    let viewport = first_node_by_tag(tree, "scroll").unwrap();
    let offset = viewport.resolved_scroll_metrics().y;
    assert!((offset - 4_800.0).abs() < 1.0, "{offset}");
    let list = &viewport.children[0];
    let cells: Vec<_> = list
        .children
        .iter()
        .filter(|child| child.attributes.get(Prop::DataMeshVirtualList).is_none())
        .collect();
    assert!(cells.len() < 80, "{}", cells.len());
    // Line 200 (items 1001..=1005) starts at the scroll offset, in column
    // order; layout positions are in unscrolled content coordinates.
    let line: Vec<_> = cells
        .iter()
        .filter(|cell| (cell.layout.y - (viewport.layout.y + 4_800.0)).abs() < 1.0)
        .collect();
    assert_eq!(line.len(), 5, "a full line at the top of the viewport");
    let mut texts = Vec::new();
    for cell in &line {
        collect_text_content(cell, &mut texts);
    }
    assert_eq!(texts, ["1001", "1002", "1003", "1004", "1005"]);
    for (column, cell) in line.iter().enumerate() {
        assert!((cell.layout.x - line[0].layout.x - column as f32 * 24.0).abs() < 1.0);
    }
}

/// Scrolling by wheel, thumb drag and over a hovered scrollbar repaints every
/// frame exactly as a full repaint of the same display list would: the thumb's
/// old position never survives a partial repaint, an in-place scroll shift
/// (CPU) or a retained scene recording redrawn inside the plan's damage (GPU).
#[test]
fn scrollbar_thumb_leaves_no_ghost_while_scrolling() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    use mesh_core_render::prepared_scene::SceneCanvas;
    use mesh_core_render::{PixelCanvasSession, SurfaceCanvas};
    let base_theme = default_theme();
    let mut large_theme = default_theme();
    large_theme.set_ui_scale(1.5);
    let filter = std::env::var("MESH_SCROLLBAR_GHOST_CASE").ok();
    let variants = [
        ("plain", ""),
        ("shadow", "box-shadow: 0 4px 16px #00000080;"),
        ("outline", "outline: 3px solid #ff8800; outline-offset: 2px;"),
        ("border", "border: 3px solid #88aaff; padding: 5px; border-radius: 12px;"),
        ("fade", "scroll-fade: 16px;"),
        ("scaled", "transform: scale(0.9);"),
        // `shell_scale` above 120%, applied as the theme's UI scale, which
        // also scales these lengths by 1.5.
        ("ui", "width: 100px; height: 90px; overflow-x: hidden;"),
        ("nested", ""),
        // A themed bar wider than the built-in strip, with a narrower thumb.
        ("thick", ""),
        // Transformed rows keep the owner from retaining its content as a
        // scroll scope, so scrolling damages only the rows that moved.
        ("unretained", ""),
    ];
    for scene in [false, true] {
    for (name, extra) in variants {
        for scale in [1.0f32, 1.5] {
            let case = format!("{}/{name}/{scale}", if scene { "scene" } else { "raster" });
            if filter.as_deref().is_some_and(|filter| filter != case) {
                continue;
            }
            let source = format!(
                r##"
<template><box class="host">{open}<scroll class="viewport"><column class="content">{rows}</column></scroll>{close}</box></template>
<style>
.host {{ width: 240px; height: 200px; padding: 20px; background-color: #182028; }}
.outer {{ width: 200px; height: 160px; overflow-y: auto; flex-shrink: 0; }}
.tail {{ width: 160px; height: 80px; flex-shrink: 0; background-color: #604050; }}
.viewport {{ width: 160px; height: 140px; overflow-y: auto; background-color: #203040; color: #ffffff; {extra} }}
.content {{ width: 160px; flex-shrink: 0; }}
.row {{ width: 160px; height: 24px; flex-shrink: 0; }}
.odd {{ background-color: #405060; {odd} }}
{parts}
</style>"##,
                parts = if name == "thick" {
                    ".viewport::track { width: 16px; } .viewport::thumb { width: 10px; }"
                } else {
                    ""
                },
                odd = if name == "unretained" { "transform: scale(0.98);" } else { "" },
                open = if name == "nested" { r#"<scroll class="outer">"# } else { "" },
                close = if name == "nested" { r#"<box class="tail" /></scroll>"# } else { "" },
                rows = (0..30)
                    .map(|i| {
                        if i % 2 == 0 {
                            r#"<box class="row" />"#
                        } else {
                            r#"<box class="row odd" />"#
                        }
                    })
                    .collect::<String>()
            );
            let theme = if name == "ui" { &large_theme } else { &base_theme };
            let mut component = test_frontend_component(&source);
            let extent = SurfaceExtent::unpadded(240, 200);
            let scaling = FractionalScale::new(scale);
            let (width, height) = (scaling.physical_extent(240), scaling.physical_extent(200));
            let mut canvas = SurfaceCanvas::Scene(SceneCanvas::new(width, height).unwrap());
            // The CPU buffer, or the GPU worker's retained target, which each
            // frame redraws only inside the plan's damage.
            let mut retained = PixelBuffer::new(width, height);
            let mut target = vec![0u8; width as usize * height as usize * 4];
            let frame = |component: &mut FrontendSurfaceComponent,
                         canvas: &mut SurfaceCanvas,
                         retained: &mut PixelBuffer,
                         target: &mut Vec<u8>,
                         label: &str| {
                if !scene {
                    component
                        .paint_raster(&theme, extent, retained, scale)
                        .unwrap();
                } else {
                    component.paint(&theme, extent, canvas, scale).unwrap();
                }
                let selected = component.retained_display_list.select_paint_commands(
                    Some(DamageRect {
                        x: 0,
                        y: 0,
                        width: 240,
                        height: 200,
                    }),
                    mesh_core_render::DisplayListRepaintPolicy::FullSurface,
                );
                let mut fresh = PixelBuffer::new(width, height);
                if let SurfaceCanvas::Scene(canvas) = canvas
                    && scene
                {
                    if let Some(snapshot) = canvas.snapshot(scaling) {
                        let mut full = PixelBuffer::new(width, height);
                        PixelCanvasSession::new(&mut full)
                            .with_canvas(|canvas| snapshot.resources().draw(canvas));
                        let damage = mesh_core_render::DeviceDamage::from_logical(
                            &snapshot.plan().damage.logical,
                            scale,
                            width,
                            height,
                        );
                        let stride = width as usize * 4;
                        for rect in damage.rects() {
                            for row in rect.y..rect.y + rect.height {
                                let start = row as usize * stride + rect.x as usize * 4;
                                let end = start + rect.width as usize * 4;
                                target[start..end]
                                    .copy_from_slice(&full.data()[start..end]);
                            }
                        }
                    }
                    let mut reference = SceneCanvas::new(width, height).unwrap();
                    reference.begin(component.retained_display_list.frame_paint_plan());
                    mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session(
                        &selected,
                        &mut reference.session(),
                        scale,
                        None,
                        None,
                        None,
                        Some(component.id()),
                        false,
                    );
                    let reference = reference.snapshot(scaling).unwrap();
                    PixelCanvasSession::new(&mut fresh)
                        .with_canvas(|canvas| reference.resources().draw(canvas));
                } else {
                    mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics(
                        &selected,
                        &mut fresh,
                        scale,
                        None,
                        None,
                        None,
                        Some(component.id()),
                    );
                }
                let painted = if scene { &target[..] } else { retained.data() };
                let differing: Vec<usize> = painted
                    .chunks(4)
                    .zip(fresh.data().chunks(4))
                    .enumerate()
                    .filter(|(_, (painted, full))| painted != full)
                    .map(|(index, _)| index)
                    .collect();
                if let (Some(first), Some(last)) = (differing.first(), differing.last()) {
                    let w = width as usize;
                    panic!(
                        "{case}, {label}: {} stale pixels from ({}, {}) to ({}, {})",
                        differing.len(),
                        first % w,
                        first / w,
                        last % w,
                        last / w
                    );
                }
                mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(16));
            };
            for _ in 0..3 {
                component.request_paint();
                frame(&mut component, &mut canvas, &mut retained, &mut target, "settle");
            }
            let viewport = {
                let tree = component.last_tree.as_ref().unwrap();
                first_node_with_class_token(tree, "viewport").unwrap().layout
            };
            let inside = (viewport.x + 30.0, viewport.y + 30.0);
            for step in 0..6 {
                let dy = if step < 4 { -15.0 } else { 15.0 };
                component
                    .handle_input(
                        &theme,
                        240,
                        200,
                        ComponentInput::Scroll {
                            x: inside.0,
                            y: inside.1,
                            dx: 0.0,
                            dy,
                        },
                    )
                    .unwrap();
                for tick in 0..8 {
                    let label = format!("wheel {step}/{tick}");
                    frame(&mut component, &mut canvas, &mut retained, &mut target, &label);
                }
            }
            let hit = {
                let tree = component.last_tree.as_ref().unwrap();
                (0..viewport.height as i32)
                    .flat_map(|dy| (1..30).map(move |dx| (dx, dy)))
                    .find_map(|(dx, dy)| {
                        let (x, y) = (viewport.x + viewport.width - dx as f32, viewport.y + dy as f32);
                        mesh_core_interaction::find_scrollbar_at(tree, x, y)
                            .filter(|hit| hit.on_thumb)
                            .map(|hit| (x, hit))
                    })
                    .expect("a painted vertical thumb")
            };
            let (x, hit) = hit;
            let mut y = hit.thumb_start + hit.thumb_extent / 2.0;
            component
                .handle_input(&theme, 240, 200, ComponentInput::PointerMove { x, y })
                .unwrap();
            frame(&mut component, &mut canvas, &mut retained, &mut target, "hover");
            component
                .handle_input(
                    &theme,
                    240,
                    200,
                    ComponentInput::PointerButton {
                        button: 0x110,
                        x,
                        y,
                        pressed: true,
                    },
                )
                .unwrap();
            frame(&mut component, &mut canvas, &mut retained, &mut target, "press");
            for (index, delta) in [7.0, 5.5, 13.0, -9.0, 3.25, 20.0, -40.0, 11.0]
                .into_iter()
                .enumerate()
            {
                y += delta;
                component
                    .handle_input(&theme, 240, 200, ComponentInput::PointerMove { x, y })
                    .unwrap();
                let label = format!("drag {index}");
                frame(&mut component, &mut canvas, &mut retained, &mut target, &label);
            }
            component
                .handle_input(
                    &theme,
                    240,
                    200,
                    ComponentInput::PointerButton {
                        button: 0x110,
                        x,
                        y,
                        pressed: false,
                    },
                )
                .unwrap();
            frame(&mut component, &mut canvas, &mut retained, &mut target, "release");
            component
                .handle_input(&theme, 240, 200, ComponentInput::PointerLeave)
                .unwrap();
            for tick in 0..4 {
                let label = format!("leave {tick}");
                frame(&mut component, &mut canvas, &mut retained, &mut target, &label);
            }
            eprintln!("{case}: {} shifted frames", component.scroll_shifted_frames);
            // Complete scenes never move retained pixels in place.
            if scene {
                assert_eq!(component.scroll_shifted_frames, 0, "{case}");
            } else if matches!(name, "plain" | "shadow" | "border" | "ui" | "thick") {
                assert!(component.scroll_shifted_frames > 0, "{case}: no scroll shift");
            }
        }
    }
    }
}

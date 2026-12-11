//! Layout changes animate the painted box while layout, hit testing and
//! semantics move to the final state at once.

use super::*;

const SOURCE: &str = r#"
<template>
  <column class="stage">
    <box class="card" class:wide={wide} onclick={toggle}>
      <text class="label">Label</text>
    </box>
    <box class="shown" hidden={not shown} />
    <box class="adder" onclick={add} />
    {#if extra}
    <box class="extra" />
    {/if}
  </column>
</template>
<script lang="luau">
wide = false
extra = false
shown = false
function toggle() wide = not wide end
function add() extra = true; shown = true end
</script>
<style>
.stage { width: 400px; height: 200px; }
.card { width: 100px; height: 40px; padding: 0; transition: width 200ms linear, background-color 200ms linear; }
.wide { width: 300px; }
.label { width: 60px; height: 20px; }
.extra { width: 50px; height: 10px; }
.shown { width: 50px; height: 10px; }
.adder { width: 10px; height: 10px; }
</style>
"#;

const WIDTH: u32 = 400;
const HEIGHT: u32 = 200;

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

fn settled() -> FrontendSurfaceComponent {
    let mut component = test_frontend_component(SOURCE);
    paint(&mut component);
    paint(&mut component);
    component
}

fn node<'a>(component: &'a FrontendSurfaceComponent, class: &str) -> &'a WidgetNode {
    first_node_by_class(component.last_tree.as_ref().unwrap(), class).unwrap()
}

fn call(component: &mut FrontendSurfaceComponent, class: &str, handler: &str) {
    let key = node(component, class).mesh_key().unwrap().to_owned();
    let tree = component.last_tree.take().unwrap();
    component.call_node_handler(&tree, &key, handler, &[]).unwrap();
    component.last_tree = Some(tree);
}

fn toggle(component: &mut FrontendSurfaceComponent) {
    call(component, "card", "click");
}

/// Paint until the animation settles, recording the card's painted width.
fn painted_widths(component: &mut FrontendSurfaceComponent) -> Vec<f32> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut widths = Vec::new();
    loop {
        paint(component);
        let card = node(component, "card");
        assert_eq!(card.layout.width, 300.0, "layout lands on the final state");
        widths.push(card.paint_layout().width);
        if card.paint_geometry.is_none() || Instant::now() > deadline {
            return widths;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[test]
fn layout_change_paints_from_the_previous_rect_toward_the_final_layout() {
    let mut component = settled();
    toggle(&mut component);
    let widths = painted_widths(&mut component);
    assert!(widths.len() > 2, "{widths:?}");
    assert!(widths[0] < 200.0, "the first frame starts near the old box: {widths:?}");
    assert!(
        widths.windows(2).all(|pair| pair[1] >= pair[0]),
        "the painted width grows monotonically: {widths:?}"
    );
    assert_eq!(*widths.last().unwrap(), 300.0);
    assert!(component.layout_animator.is_idle());
    // The label keeps its own final rect: content never re-wraps.
    assert_eq!(node(&component, "label").paint_geometry, None);
}

#[test]
fn hit_testing_uses_the_final_layout_while_painting_animates() {
    let mut component = settled();
    toggle(&mut component);
    paint(&mut component);
    let card = node(&component, "card");
    let painted = card.paint_layout();
    assert!(painted.width < 300.0, "{painted:?}");
    let (x, y) = (card.layout.x + 290.0, card.layout.y + 10.0);
    assert!(x > painted.x + painted.width, "probe lies outside the painted box");
    let path = mesh_core_interaction::find_node_path_at(component.last_tree.as_ref().unwrap(), x, y)
        .unwrap_or_default();
    assert!(
        path.iter().any(|key| Some(key.as_str()) == card.mesh_key()),
        "{path:?}"
    );
    assert!(
        component.painted_extents().is_none(),
        "painted extents cannot prune hit tests mid-animation"
    );
}

#[test]
fn css_geometry_transition_supplies_timing_but_never_interpolates_layout() {
    let mut component = settled();
    toggle(&mut component);
    paint(&mut component);
    assert_eq!(node(&component, "card").layout.width, 300.0);
    assert!(component.layout_animator.is_animating());
    let card_id = node(&component, "card").id;
    assert!(
        !component.transitions.contains_key(card_id),
        "no style transition interpolates the width"
    );
    let painted = painted_widths(&mut component);
    assert_eq!(*painted.last().unwrap(), 300.0);
}

#[test]
fn reduced_motion_snaps_layout_changes() {
    let mut component = settled();
    component.motion_policy.reduced_motion = true;
    std::sync::Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    toggle(&mut component);
    paint(&mut component);
    let card = node(&component, "card");
    assert_eq!(card.layout.width, 300.0);
    assert_eq!(card.paint_geometry, None);
    assert!(component.layout_animator.is_idle());
}

#[test]
fn direct_manipulation_snaps_layout_changes() {
    let mut component = settled();
    component.active_slider_id = Some(node(&component, "card").id);
    toggle(&mut component);
    paint(&mut component);
    assert_eq!(node(&component, "card").paint_geometry, None);
    assert!(component.layout_animator.is_idle());
}

#[test]
fn appearing_and_shown_nodes_do_not_animate() {
    let mut component = settled();
    call(&mut component, "adder", "click");
    paint(&mut component);
    assert_eq!(node(&component, "extra").paint_geometry, None);
    assert_eq!(node(&component, "shown").paint_geometry, None);
}

#[test]
fn retargeting_mid_flight_starts_from_the_painted_rect() {
    let mut component = settled();
    toggle(&mut component);
    paint(&mut component);
    std::thread::sleep(Duration::from_millis(60));
    paint(&mut component);
    let before = node(&component, "card").paint_layout().width;
    assert!(before > 100.0 && before < 300.0, "{before}");
    toggle(&mut component);
    paint(&mut component);
    let card = node(&component, "card");
    assert_eq!(card.layout.width, 100.0);
    let after = card.paint_layout().width;
    assert!(
        (after - before).abs() < 40.0,
        "the reversed animation continues from {before}, not the old target: {after}"
    );
}

#[test]
fn style_animation_that_moves_layout_is_not_interpolated_twice() {
    let mut component = test_frontend_component(
        r#"
<template>
  <column class="stage"><text class="label" class:big={big} onclick={grow}>Text</text></column>
</template>
<script lang="luau">
big = false
function grow() big = true end
</script>
<style>
.stage { width: 400px; height: 200px; }
.label { font-size: 12px; transition: font-size 200ms linear; }
.big { font-size: 24px; }
</style>
"#,
    );
    paint(&mut component);
    paint(&mut component);
    call(&mut component, "label", "click");
    for _ in 0..4 {
        paint(&mut component);
        assert_eq!(node(&component, "label").paint_geometry, None);
        std::thread::sleep(Duration::from_millis(16));
    }
}

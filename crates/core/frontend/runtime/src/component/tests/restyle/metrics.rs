use super::*;

// ---- 09-03: post-restyle synchronization tests ----

/// D-04: Hit testing uses final post-restyle bounds.
///
/// When a hover restyle changes an element's size (e.g., from 40px to 80px),
/// the next pointer event must resolve against the updated layout, not the
/// pre-restyle bounds. This proves that `build_tree` recomputes layout after
/// `restyle_subtree_cached`.
#[test]
fn restyle_hit_test_uses_post_restyle_bounds() {
    // The button starts at width: 40px.  On hover the style rule widens it to 80px.
    // We set the hovered path so the restyle fires immediately on the first paint.
    // After paint, a pointer click at x=60 (inside 80px, outside 40px) must find
    // a click handler on the button, proving the post-restyle bounds were used.
    let mut component = test_frontend_component(
        r#"
<style>
button {
  width: 40px;
  height: 20px;
  background-color: #111111;
}
button:hover {
  width: 80px;
}
</style>
<template>
  <button onclick={onClick} />
</template>
<script lang="luau">
clicked = false
function onClick()
    clicked = true
end
</script>
"#,
    );
    // Pre-hover paint: button is 40px wide, no hover state yet.
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(200, 60);
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(200, 60).bound_by_compositor(true),
            &mut buffer,
            1.0,
        )
        .unwrap();

    component.hovered_path = ["root", "root/0"].map(runtime_node_id_for_key).to_vec();
    component.hovered_key = Some("root/0".into());
    component.invalidate_interaction_restyle();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(200, 60).bound_by_compositor(true),
            &mut buffer,
            1.0,
        )
        .unwrap();

    // After the hover restyle the button should be 80px wide.
    let tree = component.last_tree.as_ref().unwrap();
    let button = node_by_mesh_key(tree, "root/0");
    assert!(
        button.state.contains(NodeState::HOVERED),
        "button should be annotated as hovered"
    );
    assert!(
        button.layout.width >= 79.0,
        "post-restyle layout width should be ~80px, got {}",
        button.layout.width
    );

    let click_x = button.layout.x + 60.0;
    let click_y = button.layout.y + button.layout.height / 2.0;
    component
        .handle_input(
            &theme,
            200,
            60,
            ComponentInput::PointerButton {
                button: 0x110,
                x: click_x,
                y: click_y,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            200,
            60,
            ComponentInput::PointerButton {
                button: 0x110,
                x: click_x,
                y: click_y,
                pressed: false,
            },
        )
        .unwrap();
    assert!(
        runtime_bool(&component, "clicked"),
        "click at x=60 should land inside the post-restyle 80px button"
    );
}

/// D-11: Ref and element metrics reflect final post-restyle bounds.
///
/// When a pseudo-state restyle changes an element's computed width, the
/// `refs` / `elements` host values published to the Lua context must report
/// the new width, not the pre-restyle one.
#[test]
fn restyle_metrics_reflect_post_restyle_bounds() {
    let mut component = test_frontend_component(
        r#"
<style>
button {
  width: 40px;
  height: 20px;
}
button:focus {
  width: 80px;
}
</style>
<template>
  <button ref="btn" />
</template>
<script lang="luau">
</script>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(200, 60);

    // First paint: no focus — button width should be 40px in metrics.
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(200, 60).bound_by_compositor(true),
            &mut buffer,
            1.0,
        )
        .unwrap();
    let width_before = {
        let runtimes = component.runtimes.lock().unwrap();
        let state = runtimes.get(component.id()).unwrap().script_ctx.state();
        state
            .get("refs")
            .and_then(|v| v.get("btn").and_then(|b| b.get("width")).cloned())
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32
    };

    // Focus the button and repaint.
    component.focused_key = Some("root/0".into());
    component.invalidate_interaction_restyle();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(200, 60).bound_by_compositor(true),
            &mut buffer,
            1.0,
        )
        .unwrap();
    let width_after = {
        let runtimes = component.runtimes.lock().unwrap();
        let state = runtimes.get(component.id()).unwrap().script_ctx.state();
        state
            .get("refs")
            .and_then(|v| v.get("btn").and_then(|b| b.get("width")).cloned())
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32
    };

    assert!(
        (width_before - 40.0).abs() < 2.0,
        "unfocused metrics width should be ~40px, got {width_before}"
    );
    assert!(
        (width_after - 80.0).abs() < 2.0,
        "focused metrics width should be ~80px after restyle, got {width_after}"
    );
}

/// D-13: Accessibility data stays synchronized with focused/checked state
/// and final layout bounds after a restyle.
///
/// When a `:focus` style rule widens a button, the `AccessibilityTree`
/// built from the post-restyle widget tree must report the wider bounds.
#[test]
fn accessibility_data_synchronized_after_restyle() {
    use mesh_core_elements::accessibility::AccessibilityTree;

    let mut component = test_frontend_component(
        r#"
<style>
button {
  width: 60px;
  height: 24px;
}
button:focus {
  width: 120px;
}
</style>
<template>
  <button aria-label="Save" />
</template>
<script lang="luau">
</script>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(300, 80);

    // Paint without focus.
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(300, 80).bound_by_compositor(true),
            &mut buffer,
            1.0,
        )
        .unwrap();
    let tree_unfocused = component.last_tree.as_ref().unwrap().clone();
    let a11y_unfocused = AccessibilityTree::from_widget_tree(&tree_unfocused);

    // Find the button by its role (Button) in the a11y tree.
    let btn_unfocused_width = a11y_unfocused
        .nodes
        .iter()
        .find(|n| {
            matches!(
                n.info.role,
                mesh_core_elements::accessibility::AccessibilityRole::Button
            )
        })
        .map(|n| n.bounds.width)
        .unwrap_or(0.0);

    // Focus the button and repaint.
    component.focused_key = Some("root/0".into());
    component.invalidate_interaction_restyle();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(300, 80).bound_by_compositor(true),
            &mut buffer,
            1.0,
        )
        .unwrap();
    let tree_focused = component.last_tree.as_ref().unwrap().clone();
    let a11y_focused = AccessibilityTree::from_widget_tree(&tree_focused);

    // After `:focus` restyle the button bounds must be wider (120px).
    let btn_focused_width = a11y_focused
        .nodes
        .iter()
        .find(|n| {
            matches!(
                n.info.role,
                mesh_core_elements::accessibility::AccessibilityRole::Button
            )
        })
        .map(|n| n.bounds.width)
        .unwrap_or(0.0);

    assert!(
        (btn_unfocused_width - 60.0).abs() < 2.0,
        "unfocused a11y bounds width should be ~60px, got {btn_unfocused_width}"
    );
    assert!(
        btn_focused_width >= 119.0,
        "focused a11y bounds width should be ~120px after restyle, got {btn_focused_width}"
    );
    assert!(
        btn_focused_width > btn_unfocused_width,
        "focused a11y bounds ({btn_focused_width}) must exceed unfocused ({btn_unfocused_width})"
    );

    // Confirm the focused node state flag is set in the widget tree itself
    // (separate from AccessibilityInfo which is populated statically from tag).
    let focused_button = node_by_mesh_key(&tree_focused, "root/0");
    assert!(
        focused_button.state.contains(NodeState::FOCUSED),
        "WidgetNode.state.contains(NodeState::FOCUSED) must be true for the focused button"
    );
}

/// An unmeasured surface must lay out — and record — its *content* extent, not
/// the padded buffer it happens to be painting into.
///
/// A parent layer surface is deliberately configured larger than its content so
/// tooltips have pixels outside the content box (200 logical px below a bar).
/// `paint` used to receive one extent for both, and fell back to it whenever
/// `requested_layout_size()` was still `(0, 0)` — which is exactly the first
/// frame of every surface. A 1920x56 bar therefore laid its first frame out at
/// 1920x256 and recorded that as its content size.
#[test]
fn first_paint_lays_out_against_content_extent_not_the_tooltip_reserve() {
    const CONTENT: (u32, u32) = (1920, 56);
    const RESERVE: u32 = 200;

    let mut component = test_frontend_component(
        r#"
<style>
box {
  width: 100%;
  height: 100%;
  background-color: #101010;
}
</style>
<template><box /></template>
"#,
    );
    assert_eq!(
        component.requested_layout_size(),
        (0, 0),
        "the fallback this test exercises only runs while nothing is measured yet"
    );

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(CONTENT.0, CONTENT.1 + RESERVE);
    component
        .paint_raster(
            &theme,
            SurfaceExtent::padded(CONTENT, (CONTENT.0, CONTENT.1 + RESERVE)),
            &mut buffer,
            1.0,
        )
        .unwrap();

    assert_eq!(
        component.last_surface_size,
        Some(CONTENT),
        "the reserve is buffer space, never content: recording it here is what \
         fed an inflated height into layout and the shell's own size cache"
    );

    let root = component
        .last_tree
        .as_ref()
        .expect("first paint builds a tree");
    assert!(
        (root.layout.height - CONTENT.1 as f32).abs() < 1.0,
        "a `height: 100%` root resolves against the content extent; got {} for \
         {CONTENT:?} of content plus {RESERVE}px of reserve",
        root.layout.height
    );
}

#[test]
fn desktop_reserve_follows_the_furthest_painted_widget() {
    let mut component = test_frontend_component(
        r#"
<style>
row { width: 300px; height: 100px; align-items: flex-start; overflow: visible; }
box { width: 80px; height: 100px; box-shadow: 0 4px 0 #111111; }
.short { height: 90px; box-shadow: 0 2px 0 #222222, 0 23px 0 #333333; }
.clipped { overflow: hidden; box-shadow: none; }
.big { box-shadow: 0 50px 0 #444444; }
</style>
<template>
  <row>
    <box />
    <box class="short" />
    <box class="clipped"><box class="big" /></box>
  </row>
</template>
"#,
    );
    component.surface_layout.layer = mesh_core_wayland::Layer::Bottom;
    component.surface_layout.edge = mesh_core_wayland::Edge::Top;
    let mut pixels = PixelBuffer::new(300, 180);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(300, 180),
            &mut pixels,
            1.0,
        )
        .unwrap();
    assert_eq!(component.measured_size, Some((300, 100)));
    assert_eq!(component.paint_overflow.bottom, 13);
    component.request_paint();
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(300, 100),
            &mut PixelBuffer::new(300, 100),
            1.0,
        )
        .unwrap();
    assert_eq!(component.paint_overflow.bottom, 13);
}

#[test]
fn root_shadow_is_reported_on_every_side_and_painted_at_the_content_origin() {
    let mut component = test_frontend_component(
        r#"
<style>
column { width: 200px; height: 100px; background: #ffffff; box-shadow: 0 10px 20px #000000; }
</style>
<template>
  <column />
</template>
"#,
    );
    component.surface_layout.edge = mesh_core_wayland::Edge::Right;
    let mut pixels = PixelBuffer::new(200, 100);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(200, 100),
            &mut pixels,
            1.0,
        )
        .unwrap();
    assert_eq!(
        component.paint_overflow,
        mesh_core_frontend_shell_adapter::PaintOverflow {
            left: 60,
            top: 50,
            right: 60,
            bottom: 70,
        },
        "blur reaches three radii past the offset box"
    );

    component.request_paint();
    let mut padded = PixelBuffer::new(320, 220);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::padded((200, 100), (320, 220)).with_content_origin((60, 50)),
            &mut padded,
            1.0,
        )
        .unwrap();
    let root = &component.last_tree.as_ref().unwrap().children[0];
    assert_eq!((root.layout.x, root.layout.y), (60.0, 50.0));
    assert_eq!((root.layout.width, root.layout.height), (200.0, 100.0));
    assert_eq!(component.measured_size, Some((200, 100)));
    let alpha = |x: u32, y: u32| padded.get_pixel(x, y).a;
    let inside = padded.get_pixel(160, 100);
    assert!(
        inside.r > 200 && inside.a > 150,
        "the root paints inside the content box: {inside:?}"
    );
    let outside = padded.get_pixel(30, 30);
    assert!(
        outside.r < 100 || outside.a < 100,
        "the content no longer starts at the buffer origin: {outside:?}"
    );
    assert!(alpha(160, 165) > 0, "the shadow paints into the bottom reserve");
    assert!(alpha(52, 110) > 0, "the shadow paints into the left reserve");
}

/// A docked side rail of `height: 100%` measured its content before the
/// compositor answered, then kept laying out at that height: the compositor
/// spanned the surface to the output and stretched the short buffer over it.
#[test]
fn spanning_side_rail_lays_out_into_the_configured_height() {
    let mut component = test_frontend_component(
        r#"
<style>
.rail { width: 128px; height: 100%; }
.pad { height: 40px; }
</style>
<template><column class="rail"><box class="pad" /><box class="pad" /></column></template>
"#,
    );
    component.surface_layout.edge = mesh_core_wayland::Edge::Left;
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::intrinsic((128, 1)),
            &mut PixelBuffer::new(128, 1),
            1.0,
        )
        .unwrap();
    assert!(component.surface_spans_height, "a docked 100% rail spans");
    assert_eq!(component.requested_layout_size().1, 0);

    component.request_paint();
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(128, 1080),
            &mut PixelBuffer::new(128, 1080),
            1.0,
        )
        .unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    let rail = first_node_by_tag(tree, "column").unwrap();
    assert_eq!(rail.layout.height, 1080.0);
    assert_eq!(
        mesh_core_frontend_shell_adapter::ShellComponent::declared_or_measured_size(&component),
        (128, 1080),
        "while the configure is unknown the shell falls back to the last height, not a 1px stand-in"
    );
}

/// The Glass dock measured its fit width while its width was still unknown,
/// then kept laying out at that width inside the full-width buffer the
/// compositor configured: the centred shelf sat at the bottom-left corner
/// until an input event forced a remeasure.
#[test]
fn spanning_bottom_bar_lays_out_into_the_configured_width() {
    let mut component = test_frontend_component(
        r#"
<style>
.dock { width: 100%; justify-content: center; }
.shelf { width: 150px; height: 40px; }
</style>
<template><row class="dock"><box class="shelf" /></row></template>
"#,
    );
    component.surface_layout.edge = mesh_core_wayland::Edge::Bottom;
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::intrinsic((1, 40)),
            &mut PixelBuffer::new(1, 40),
            1.0,
        )
        .unwrap();
    assert!(component.surface_spans_width, "a 100% bottom bar spans");
    assert_eq!(component.requested_layout_size().0, 0);

    component.request_paint();
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(1920, 40),
            &mut PixelBuffer::new(1920, 40),
            1.0,
        )
        .unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    let dock = first_node_by_tag(tree, "row").unwrap();
    assert_eq!(dock.layout.width, 1920.0);
    let shelf = first_node_by_tag(dock, "box").unwrap();
    assert_eq!(shelf.layout.x, 885.0, "the shelf centres in the configured width");
}

#[derive(Default)]
struct RequestedSize(Option<(u32, u32)>);

impl mesh_core_wayland::ShellSurface for RequestedSize {
    fn anchor(&mut self, _edge: mesh_core_wayland::Edge) {}
    fn set_size(&mut self, width: u32, height: u32) {
        self.0 = Some((width, height));
    }
    fn set_exclusive_zone(&mut self, _zone: i32) {}
    fn set_layer(&mut self, _layer: mesh_core_wayland::Layer) {}
    fn set_keyboard_interactivity(&mut self, _mode: mesh_core_wayland::KeyboardMode) {}
    fn set_margin(&mut self, _top: i32, _right: i32, _bottom: i32, _left: i32) {}
    fn set_blur(&mut self, _blur: bool) {}
    fn set_center(&mut self, _center: bool) {}
    fn set_role(&mut self, _role: mesh_core_wayland::SurfaceRole) {}
    fn set_window_options(&mut self, _options: mesh_core_wayland::WindowOptions) {}
    fn show(&mut self) {}
    fn hide(&mut self) {}
}

/// A resize clears the measurement until the next paint. Requesting width 0
/// meanwhile turned the rail's fixed width into "span" in the shell's policy
/// while the wire bytes stayed 52: Hyprland sent no configure for that, and
/// the rail never presented again.
#[test]
fn rail_keeps_requesting_its_width_while_it_remeasures() {
    let mut component = test_frontend_component(
        r#"
<style>
.rail { width: 52px; height: 100%; }
</style>
<template><column class="rail"><box /></column></template>
"#,
    );
    component.surface_layout.edge = mesh_core_wayland::Edge::Left;
    for extent in [SurfaceExtent::intrinsic((52, 1)), SurfaceExtent::unpadded(52, 1800)] {
        component.request_paint();
        component
            .paint_raster(&default_theme(), extent, &mut PixelBuffer::new(52, 1), 1.0)
            .unwrap();
    }
    mesh_core_frontend_shell_adapter::ShellComponent::surface_size_changed(&mut component, 52, 1700);
    assert!(component.measured_size.is_none(), "the resize forces a re-measure");

    let mut surface = RequestedSize::default();
    component.render_layout(&mut surface);
    assert_eq!(surface.0, Some((52, 0)));
}

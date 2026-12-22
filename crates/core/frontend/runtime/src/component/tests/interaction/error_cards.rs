use super::reflow::component_with_embedded_popover;
use super::*;
use crate::component::error_placeholder::{CLASS_CAUSE, CLASS_HINT, CLASS_ROOT, CLASS_TITLE};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 132;

/// A surface whose embedded component fails, with `host` around it.
fn failing_component(host: &str, style: &str) -> FrontendSurfaceComponent {
    let mut component = component_with_embedded_popover(
        &format!(
            r#"
<template><column class="root">{host}</column></template>
<script lang="luau">
local EdgePopover = require("@mesh/test-popover")
slot_height = "30px"
sibling_width = "20px"
function grow() slot_height = "120px" end
function shrink() slot_height = "30px" end
function widen() sibling_width = "40px" end
</script>
<style>
.root {{ width: 400px; height: 132px; }}
.grow, .shrink, .widen {{ position: absolute; right: 0; width: 28px; height: 28px; }}
.grow {{ top: 0; }} .shrink {{ top: 40px; }} .widen {{ top: 80px; }}
{style}
</style>
"#
        ),
        r#"
<template><text>unavailable</text></template>
<script lang="luau">error("the service is missing")</script>
"#,
    );
    paint(&mut component, HEIGHT);
    component
}

fn paint(component: &mut FrontendSurfaceComponent, height: u32) {
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(WIDTH, height),
            &mut PixelBuffer::new(WIDTH, height),
            1.0,
        )
        .unwrap();
}

fn node<'a>(component: &'a FrontendSurfaceComponent, class: &str) -> &'a WidgetNode {
    first_node_by_class(component.last_tree.as_ref().unwrap(), class)
        .unwrap_or_else(|| panic!("{class}"))
}

fn is_one_line(component: &FrontendSurfaceComponent) -> bool {
    let shown = |class| node(component, class).layout.height > 0.0;
    assert!(shown(CLASS_TITLE), "the title always shows");
    assert_eq!(shown(CLASS_CAUSE), shown(CLASS_HINT));
    !shown(CLASS_CAUSE)
}

fn press(component: &mut FrontendSurfaceComponent, class: &str) {
    let layout = node(component, class).layout;
    for pressed in [true, false] {
        component
            .handle_input(
                &default_theme(),
                WIDTH,
                HEIGHT,
                ComponentInput::PointerButton {
                    x: layout.x + 1.0,
                    y: layout.y + 1.0,
                    button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                    pressed,
                },
            )
            .unwrap();
    }
    paint(component, HEIGHT);
}

const SLOT: &str = r#"
<button class="grow" onclick={grow} /><button class="shrink" onclick={shrink} />
<button class="widen" onclick={widen} />
<row class="slot" style:height={slot_height}>
  <box class="sibling" style:width={sibling_width} /><EdgePopover />
</row>"#;

/// A 132 px surface holding a 30 px slot: only the slot's height matters.
#[test]
fn a_card_in_a_short_slot_shows_one_line_inside_the_slot() {
    for align in ["center", "flex-start", "stretch"] {
        let component = failing_component(
            SLOT,
            &format!(".slot {{ width: 300px; flex-shrink: 0; align-items: {align}; }}"),
        );
        assert!(is_one_line(&component), "{align}");
        let slot = node(&component, "slot").layout;
        for class in [CLASS_ROOT, CLASS_TITLE] {
            let part = node(&component, class).layout;
            assert!(
                part.y >= slot.y - 0.5
                    && part.y + part.height <= slot.y + slot.height + 0.5,
                "{align} {class}: {part:?} leaves {slot:?}"
            );
        }
        assert_eq!(slot.height, 30.0);
    }
}

#[test]
fn a_card_keeps_its_details_where_the_host_grows_scrolls_or_has_room() {
    for (host, style) in [
        ("<EdgePopover />", ""),
        (SLOT, ".slot { min-height: 124px; flex-shrink: 0; align-items: center; }"),
        (
            r#"<scroll class="slot"><column class="list"><EdgePopover /></column></scroll>"#,
            ".slot { height: 30px; overflow-y: auto; } .list { flex-shrink: 0; }",
        ),
    ] {
        let component = failing_component(host, style);
        assert!(!is_one_line(&component), "{host} {style}");
    }
}

#[test]
fn a_card_follows_its_slot_as_it_resizes() {
    let mut component = failing_component(
        SLOT,
        ".slot { width: 300px; flex-shrink: 0; align-items: center; }",
    );
    let compact = node(&component, CLASS_ROOT).layout;
    press(&mut component, "widen");
    assert!(is_one_line(&component), "an unrelated relayout keeps the line");
    assert_eq!(node(&component, CLASS_ROOT).layout.height, compact.height);

    press(&mut component, "grow");
    assert!(!is_one_line(&component));
    press(&mut component, "shrink");
    assert!(is_one_line(&component));
    assert_eq!(node(&component, CLASS_ROOT).layout.height, compact.height);
}

/// A repaint restyles the card without laying it out again.
#[test]
fn a_restyle_without_layout_keeps_the_line() {
    let mut component = failing_component(
        SLOT,
        ".slot { width: 300px; flex-shrink: 0; } .slot:hover { background: #ff0000; }",
    );
    let slot = node(&component, "slot").layout;
    component
        .handle_input(
            &default_theme(),
            WIDTH,
            HEIGHT,
            ComponentInput::PointerMove {
                x: slot.x + 2.0,
                y: slot.y + 2.0,
            },
        )
        .unwrap();
    paint(&mut component, HEIGHT);
    assert!(is_one_line(&component));
    let cause = node(&component, CLASS_CAUSE);
    assert_eq!(
        cause.computed_style.display,
        mesh_core_elements::style::Display::None
    );
}

/// The whole surface failing is a host too: a 40 px bar.
#[test]
fn a_failed_surface_root_fits_the_surface() {
    let mut component = test_frontend_component(
        r#"
<template><text>unavailable</text></template>
<script lang="luau">error("init boom")</script>
"#,
    );
    paint(&mut component, 40);
    assert!(is_one_line(&component));
    assert!(node(&component, CLASS_ROOT).layout.height <= 40.0);
    component.surface_size_changed(WIDTH, 200);
    paint(&mut component, 200);
    assert!(!is_one_line(&component), "a taller surface has room again");
}

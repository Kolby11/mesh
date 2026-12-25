//! Delays computed from a list position
//! ([syntax guide](../../../../../../../../docs/frontend/mesh-syntax.md#staggered-lists)).

use super::*;
use crate::component::testing::first_node_with_ref;
use mesh_core_scripting::clock::ManualClock;

const LIST: &str = r#"
<template><column class="root">
  {#for item in items key={item.id}}
    <box class="tile" ref={item.id} style:animation-delay={item.delay} />
  {/for}
</column></template>
<script lang="luau">
local function staggered(ids)
    local rows = {}
    for index, id in ipairs(ids) do
        rows[index] = { id = id, delay = math.min(index - 1, 2) * 100 .. "ms" }
    end
    return rows
end
items = staggered({ "a", "b", "c", "d" })
function insert() items = staggered({ "new", "a", "b", "c", "d" }) end
function reverse() items = staggered({ "d", "c", "b", "a" }) end
function remove() items = staggered({ "b", "c", "d" }) end
</script>
<style>
.root { width: 100px; height: 100px; }
.tile { width: 10px; height: 10px; animation: rise 100ms linear backwards; }
@keyframes rise { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>"#;

struct List {
    component: FrontendSurfaceComponent,
    clock: ManualClock,
}

impl List {
    fn open(reduced_motion: bool) -> Self {
        let clock = ManualClock::hold();
        let mut component = test_frontend_component(LIST);
        if reduced_motion {
            super::super::common::reduce_motion(&mut component);
        }
        let mut list = Self { component, clock };
        list.frame(0);
        list
    }

    fn frame(&mut self, elapsed_ms: u64) {
        self.clock.advance(Duration::from_millis(elapsed_ms));
        self.component
            .paint_raster(
                &default_theme(),
                SurfaceExtent::unpadded(100, 100),
                &mut PixelBuffer::new(100, 100),
                1.0,
            )
            .unwrap();
    }

    fn call(&mut self, handler: &str) {
        self.component
            .call_namespaced_handler(handler, &[])
            .unwrap();
        self.frame(0);
    }

    #[track_caller]
    fn assert_opacity(&self, expected: &[(&str, f32)]) {
        for (reference, opacity) in expected {
            let tree = self.component.last_tree.as_ref().unwrap();
            let shown = first_node_with_ref(tree, reference)
                .unwrap()
                .computed_style
                .opacity;
            assert!(
                (shown - opacity).abs() < 0.02,
                "{reference}: {shown}, not {opacity}"
            );
        }
    }
}

#[test]
fn items_arrive_in_order_with_a_capped_delay() {
    let mut list = List::open(false);
    list.assert_opacity(&[("a", 0.0), ("b", 0.0), ("c", 0.0), ("d", 0.0)]);
    list.frame(50);
    list.assert_opacity(&[("a", 0.5), ("b", 0.0), ("c", 0.0), ("d", 0.0)]);
    list.frame(100);
    list.assert_opacity(&[("a", 1.0), ("b", 0.5), ("c", 0.0), ("d", 0.0)]);
    list.frame(100);
    list.assert_opacity(&[("b", 1.0), ("c", 0.5), ("d", 0.5)]);
}

#[test]
fn moving_an_item_neither_replays_nor_shifts_its_animation() {
    let mut list = List::open(false);
    list.frame(150);
    list.call("insert");
    list.assert_opacity(&[("new", 0.0), ("a", 1.0), ("b", 0.5), ("c", 0.0)]);
    list.frame(50);
    list.assert_opacity(&[("new", 0.5), ("a", 1.0), ("b", 1.0), ("c", 0.0)]);
    list.call("reverse");
    list.assert_opacity(&[("a", 1.0), ("b", 1.0), ("c", 0.0)]);
    list.frame(50);
    list.assert_opacity(&[("a", 1.0), ("b", 1.0), ("c", 0.5), ("d", 0.5)]);
}

#[test]
fn a_removed_item_is_new_when_it_returns() {
    let mut list = List::open(false);
    list.frame(400);
    list.call("remove");
    list.assert_opacity(&[("b", 1.0), ("c", 1.0), ("d", 1.0)]);
    list.call("reverse");
    list.assert_opacity(&[("a", 0.0), ("b", 1.0), ("c", 1.0), ("d", 1.0)]);
    list.frame(500);
    list.assert_opacity(&[("a", 1.0)]);
    assert!(!list.component.has_active_keyframe_animation);
}

#[test]
fn reduced_motion_shows_every_item_at_once() {
    let list = List::open(true);
    list.assert_opacity(&[("a", 1.0), ("b", 1.0), ("c", 1.0), ("d", 1.0)]);
}

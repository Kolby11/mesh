//! Collapsible `<details open={…}>` content: what a collapsed body leaves in
//! focus order and semantics, where focus goes, and how long children live
//! ([elements guide](../../../../../../../../docs/frontend/elements.md#progressive-disclosure)).

use super::primitives::{host, input, key_for, paint};
use super::*;
use crate::component::testing::{
    first_node_with_ref, rendered_text, runtime_bool, test_frontend_component_with_local_components,
};
use mesh_core_elements::AccessibilityTree;

const NESTED: &str = r#"
<button ref="before">Before</button>
<button ref="trigger" aria-expanded={advanced} aria-controls="advanced-body" onclick={toggle_advanced}>Advanced</button>
<details class="panel" id="advanced-body" ref="advanced" open={advanced} aria-label="Advanced settings">
  <button ref="inner">Inner</button>
  <button ref="more_trigger" aria-expanded={more} aria-controls="more-body" onclick={toggle_more}>More</button>
  <details class="panel" id="more-body" ref="more" open={more} aria-label="More settings">
    <button ref="deep">Deep</button>
  </details>
</details>
<button ref="after">After</button>
"#;
const SCRIPT: &str = r#"
advanced = false
more = false
function toggle_advanced() advanced = not advanced end
function toggle_more() more = not more end
function collapse() advanced = false end
"#;

fn press(component: &mut FrontendSurfaceComponent, key: &str) {
    for pressed in [true, false] {
        let (key, modifiers) = (key.to_owned(), KeyModifiers::default());
        input(
            component,
            if pressed {
                ComponentInput::KeyPressed { key, modifiers }
            } else {
                ComponentInput::KeyReleased { key, modifiers }
            },
        );
    }
}

fn focus(component: &mut FrontendSurfaceComponent, reference: &str) {
    component.focused_key = Some(key_for(component, reference));
}

#[track_caller]
fn assert_focus(component: &FrontendSurfaceComponent, reference: &str) {
    assert_eq!(component.focused_key, Some(key_for(component, reference)));
}

fn call(component: &mut FrontendSurfaceComponent, handler: &str) {
    component.call_namespaced_handler(handler, &[]).unwrap();
    paint(component);
}

fn is_published(component: &FrontendSurfaceComponent, reference: &str) -> bool {
    let tree = component.last_tree.as_ref().unwrap();
    let id = first_node_with_ref(tree, reference).unwrap().id;
    AccessibilityTree::publish(tree)
        .nodes
        .iter()
        .any(|node| node.id == id)
}

#[test]
fn collapsed_details_leave_layout_tab_order_and_semantics() {
    let mut component = host(NESTED, SCRIPT);
    let height = |component: &FrontendSurfaceComponent| {
        first_node_with_ref(component.last_tree.as_ref().unwrap(), "advanced")
            .unwrap()
            .layout
            .height
    };
    assert_eq!(height(&component), 0.0);
    assert!(!is_published(&component, "advanced"));
    assert!(!is_published(&component, "inner"));

    focus(&mut component, "trigger");
    press(&mut component, "Tab");
    assert_focus(&component, "after");

    focus(&mut component, "trigger");
    press(&mut component, "Enter");
    assert!(height(&component) > 0.0);
    assert!(is_published(&component, "inner"));
    assert!(
        !is_published(&component, "deep"),
        "the inner level is closed"
    );
    assert_focus(&component, "trigger");
    press(&mut component, "Tab");
    assert_focus(&component, "inner");
    press(&mut component, "Tab");
    press(&mut component, "Tab");
    assert_focus(&component, "after");
}

#[test]
fn details_without_open_stay_visible() {
    let component = host(
        r#"<details class="panel" ref="body" aria-label="Always"><button ref="inside">A</button></details>"#,
        "",
    );
    assert!(is_published(&component, "inside"));
}

#[test]
fn collapsing_around_the_focus_moves_it_to_the_control() {
    let mut component = host(NESTED, SCRIPT);
    call(&mut component, "toggle_advanced");
    call(&mut component, "toggle_more");
    focus(&mut component, "deep");
    call(&mut component, "toggle_more");
    assert_focus(&component, "more_trigger");

    call(&mut component, "toggle_more");
    focus(&mut component, "deep");
    call(&mut component, "collapse");
    assert_focus(&component, "trigger");
    assert!(
        runtime_bool(&component, "more"),
        "collapsing the outer level keeps the inner choice"
    );

    call(&mut component, "toggle_advanced");
    assert!(is_published(&component, "deep"), "and restores it");
}

#[test]
fn collapsing_elsewhere_leaves_the_focus_alone() {
    let mut component = host(NESTED, SCRIPT);
    call(&mut component, "toggle_advanced");
    focus(&mut component, "after");
    call(&mut component, "collapse");
    assert_focus(&component, "after");
}

#[test]
fn collapsing_details_nobody_controls_moves_focus_to_the_stop_before_them() {
    let mut component = host(
        r#"<button ref="before">Before</button>
<details class="panel" ref="body" open={shown}><button ref="inside">A</button></details>
<button ref="after">After</button>"#,
        "shown = true\nfunction hide() shown = false end",
    );
    focus(&mut component, "inside");
    call(&mut component, "hide");
    assert_focus(&component, "before");
}

#[test]
fn escape_does_not_collapse_details() {
    let mut component = host(NESTED, SCRIPT);
    call(&mut component, "toggle_advanced");
    focus(&mut component, "inner");
    press(&mut component, "Escape");
    assert!(runtime_bool(&component, "advanced"));
    assert_focus(&component, "inner");
}

const COUNTER: &str = r#"<template><button ref="count" onclick={add}>{n}</button></template>
<script lang="luau">
n = 0
function add() n += 1 end
</script>"#;

fn lazy_host(open: &str, body: &str) -> FrontendSurfaceComponent {
    let mut component = test_frontend_component_with_local_components(
        &format!(
            r#"
<template><column class="root">
  <button ref="trigger" aria-expanded={{open}} aria-controls="body">Advanced</button>
  <details id="body" open={{open}}>{body}</details>
</column></template>
<script lang="luau">
local Counter = require("./components/counter.mesh")
{open}
function toggle() open = not open end
</script>
<style>.root {{ width: 400px; height: 400px; }} button {{ width: 80px; height: 24px; }}</style>"#
        ),
        &[("Counter", COUNTER)],
        InterfaceCatalog::default(),
        &[],
    );
    paint(&mut component);
    component
}

#[test]
fn a_lazy_child_starts_on_first_open_and_keeps_its_runtime() {
    let mut component = lazy_host("open = false", "{#if open}<Counter />{/if}");
    let mounted = |component: &FrontendSurfaceComponent| component.runtimes.lock().unwrap().len();
    let closed = mounted(&component);
    call(&mut component, "toggle");
    assert_eq!(mounted(&component), closed + 1);
    focus(&mut component, "count");
    press(&mut component, "Enter");
    assert!(rendered_text(&component).contains(&"1".to_string()));

    focus(&mut component, "count");
    call(&mut component, "toggle");
    assert!(!rendered_text(&component).contains(&"1".to_string()));
    assert_focus(&component, "trigger");
    assert_eq!(mounted(&component), closed + 1);

    call(&mut component, "toggle");
    assert_eq!(mounted(&component), closed + 1);
    assert!(rendered_text(&component).contains(&"1".to_string()));
}

#[test]
fn an_eager_body_keeps_its_state_across_a_collapse() {
    let mut component = lazy_host("open = true", "<Counter />");
    let mounted = |component: &FrontendSurfaceComponent| component.runtimes.lock().unwrap().len();
    let open = mounted(&component);
    focus(&mut component, "count");
    press(&mut component, "Enter");
    call(&mut component, "toggle");
    assert_eq!(mounted(&component), open);
    assert_focus(&component, "trigger");
    call(&mut component, "toggle");
    assert!(rendered_text(&component).contains(&"1".to_string()));
}

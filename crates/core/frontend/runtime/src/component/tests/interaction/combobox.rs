//! Editable combobox: focus stays in the input while the keys act on an
//! option ([elements guide](../../../../../../../../docs/frontend/elements.md#combobox)).

use super::primitives::{input, key_for, paint};
use super::*;
use crate::component::testing::{first_node_with_ref, runtime_bool, runtime_value};
use mesh_core_elements::{AccessibilityRole, AccessibilityTree, NodeState};

const INLINE: &str = r#"
<input ref="field" id="field" role="combobox" value={query} aria-expanded={open} aria-controls="results" aria-label="City" oninput={typed} />
<details open={open} onopenchange={changed}>
  <list id="results" ref="results" role="listbox" aria-label="Cities" aria-busy={loading}>
    {#for city in cities key={city.id}}
      <list-item class="item" ref={city.id} role="option" autofocus={first and city.id == cities[1].id} disabled={city.disabled == true} onactivate={function() choose(city.id) end}><text>{city.id}</text></list-item>
    {/for}
  </list>
</details>
<button ref="after" onclick={after}>After</button>
"#;
const SCRIPT: &str = r#"
open = false
loading = false
first = false
query = ""
chosen = ""
reason = ""
typings = 0
clicks = 0
cities = { { id = "brno" }, { id = "oslo" }, { id = "rome" } }
function typed(value) query = value typings += 1 end
function changed(event) reason = event.reason end
function choose(id) chosen = id query = id end
function after() clicks += 1 end
function show() open = true end
function fewer() cities = { { id = "aarhus" }, { id = "oslo" } } end
function other() cities = { { id = "bern" }, { id = "bonn" } } end
function none() cities = {} end
function start_loading() loading = true end
function loaded() loading = false end
"#;

fn host_with(contents: &str, script: &str) -> FrontendSurfaceComponent {
    let mut component = super::primitives::host(contents, script);
    component.focused_key = Some(key_for(&component, "field"));
    component.focused_id = component
        .focused_key
        .as_deref()
        .map(runtime_node_id_for_key);
    paint(&mut component);
    component
}

fn press_with(component: &mut FrontendSurfaceComponent, key: &str, modifiers: KeyModifiers) {
    for pressed in [true, false] {
        let key = key.to_owned();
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

fn press(component: &mut FrontendSurfaceComponent, key: &str) {
    press_with(component, key, KeyModifiers::default());
}

fn type_text(component: &mut FrontendSurfaceComponent, text: &str) {
    input(
        component,
        ComponentInput::TextInput {
            text: text.to_owned(),
        },
    );
}

fn compose(component: &mut FrontendSurfaceComponent, preedit: Option<&str>, commit: Option<&str>) {
    input(
        component,
        ComponentInput::TextInputEdit {
            preedit_present: preedit.is_some(),
            preedit: preedit.map(str::to_owned),
            preedit_cursor_begin: 0,
            preedit_cursor_end: 0,
            commit: commit.map(str::to_owned),
            before_bytes: 0,
            after_bytes: 0,
        },
    );
}

fn call(component: &mut FrontendSurfaceComponent, handler: &str) {
    component.call_namespaced_handler(handler, &[]).unwrap();
    paint(component);
    paint(component);
}

fn text(component: &FrontendSurfaceComponent, name: &str) -> String {
    runtime_value(component, name)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

/// The option shown as active, checked against what assistive technology sees.
#[track_caller]
fn active(component: &FrontendSurfaceComponent) -> Option<String> {
    fn shown<'a>(node: &'a WidgetNode, out: &mut Vec<&'a WidgetNode>) {
        if node.state.contains(NodeState::FOCUS_VISIBLE)
            && node
                .attributes
                .get(mesh_core_elements::Prop::Role)
                .is_some_and(|role| role == "option")
        {
            out.push(node);
        }
        node.children.iter().for_each(|child| shown(child, out));
    }
    let tree = component.last_tree.as_ref().unwrap();
    let mut nodes = Vec::new();
    shown(tree, &mut nodes);
    assert!(nodes.len() <= 1);
    let semantics = AccessibilityTree::publish(tree);
    let field = first_node_with_ref(tree, "field").unwrap().id;
    let field = semantics
        .nodes
        .iter()
        .find(|node| node.id == field)
        .unwrap();
    let exposed = nodes
        .iter()
        .find(|option| semantics.nodes.iter().any(|node| node.id == option.id))
        .map(|option| option.id);
    assert_eq!(exposed.is_some(), !nodes.is_empty());
    assert_eq!(field.relationships.active_descendant, exposed);
    let snapshot = component.last_frame_snapshot.as_ref().unwrap();
    let retained = snapshot
        .semantic_nodes()
        .find(|node| node.id() == field.id)
        .unwrap();
    assert_eq!(
        retained
            .semantic()
            .unwrap()
            .relationships
            .active_descendant
            .is_some(),
        exposed.is_some(),
        "the incrementally updated projection agrees"
    );
    nodes.first().map(|node| {
        node.attributes
            .get(mesh_core_elements::Prop::Ref)
            .unwrap()
            .clone()
    })
}

#[track_caller]
fn assert_field_focused(component: &FrontendSurfaceComponent) {
    assert_eq!(component.focused_key, Some(key_for(component, "field")));
}

fn click(component: &mut FrontendSurfaceComponent, reference: &str) {
    let key = key_for(component, reference);
    let (left, top, right, bottom) =
        find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), &key, 0.0, 0.0).unwrap();
    for pressed in [true, false] {
        input(
            component,
            ComponentInput::PointerButton {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        );
    }
}

#[test]
fn arrows_open_the_popup_and_walk_the_options_without_moving_focus() {
    let mut component = host_with(INLINE, SCRIPT);
    press(&mut component, "ArrowDown");
    assert!(runtime_bool(&component, "open"));
    assert_eq!(text(&component, "reason"), "keyboard");
    assert_eq!(active(&component).as_deref(), Some("brno"));
    for expected in ["oslo", "rome", "brno"] {
        press(&mut component, "ArrowDown");
        assert_eq!(active(&component).as_deref(), Some(expected));
        assert_field_focused(&component);
    }
    press(&mut component, "ArrowUp");
    assert_eq!(active(&component).as_deref(), Some("rome"));
    type_text(&mut component, "x");
    assert_eq!(text(&component, "query"), "x", "the field still takes text");
}

#[test]
fn up_opens_at_the_last_option_and_alt_only_opens_or_closes() {
    let mut component = host_with(INLINE, SCRIPT);
    let alt = KeyModifiers {
        alt: true,
        ..Default::default()
    };
    press(&mut component, "ArrowUp");
    assert_eq!(active(&component).as_deref(), Some("rome"));
    press_with(&mut component, "ArrowUp", alt);
    assert!(!runtime_bool(&component, "open"));
    press_with(&mut component, "ArrowDown", alt);
    assert!(runtime_bool(&component, "open"));
    assert_eq!(active(&component), None);
}

#[test]
fn enter_activates_the_active_option_and_closes() {
    let mut component = host_with(INLINE, SCRIPT);
    press(&mut component, "ArrowDown");
    press(&mut component, "ArrowDown");
    press(&mut component, "Enter");
    assert_eq!(text(&component, "chosen"), "oslo");
    assert_eq!(text(&component, "query"), "oslo");
    assert_eq!(text(&component, "reason"), "select");
    assert!(!runtime_bool(&component, "open"));
    assert_eq!(active(&component), None);
    assert_field_focused(&component);
}

#[test]
fn disabled_options_are_skipped() {
    let mut component = host_with(
        INLINE,
        &SCRIPT.replace(r#"{ id = "brno" }"#, r#"{ id = "brno", disabled = true }"#),
    );
    press(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("oslo"));
}

#[test]
fn escape_closes_the_popup_and_keeps_the_text() {
    let mut component = host_with(INLINE, SCRIPT);
    type_text(&mut component, "o");
    assert!(runtime_bool(&component, "open"));
    assert_eq!(text(&component, "reason"), "input");
    press(&mut component, "Escape");
    assert!(!runtime_bool(&component, "open"));
    assert_eq!(text(&component, "query"), "o");
    assert_field_focused(&component);
}

#[test]
fn escape_in_a_dialog_closes_the_popup_before_the_dialog() {
    let contents =
        format!(r#"<dialog class="panel" open={{dialog}} aria-label="Pick">{INLINE}</dialog>"#);
    let mut component = host_with(&contents, &format!("dialog = true\n{SCRIPT}"));
    press(&mut component, "ArrowDown");
    press(&mut component, "Escape");
    assert!(!runtime_bool(&component, "open"));
    assert!(runtime_bool(&component, "dialog"));
    press(&mut component, "Escape");
    assert!(!runtime_bool(&component, "dialog"));
}

#[test]
fn tab_closes_the_popup_and_moves_past_its_options() {
    let mut component = host_with(INLINE, SCRIPT);
    press(&mut component, "ArrowDown");
    press(&mut component, "Tab");
    assert_eq!(component.focused_key, Some(key_for(&component, "after")));
    assert!(!runtime_bool(&component, "open"));
    assert_eq!(text(&component, "reason"), "focus");
    assert_eq!(text(&component, "chosen"), "", "leaving chooses nothing");
}

#[test]
fn a_press_on_an_option_chooses_it_and_leaves_the_focus() {
    let mut component = host_with(INLINE, SCRIPT);
    call(&mut component, "show");
    click(&mut component, "oslo");
    assert_eq!(text(&component, "chosen"), "oslo");
    assert_eq!(text(&component, "reason"), "select");
    assert!(!runtime_bool(&component, "open"));
    assert_field_focused(&component);
}

#[test]
fn a_press_elsewhere_closes_the_popup_and_does_its_work() {
    let mut component = host_with(INLINE, SCRIPT);
    call(&mut component, "show");
    click(&mut component, "after");
    assert!(!runtime_bool(&component, "open"));
    assert_eq!(text(&component, "reason"), "outside");
    assert_eq!(runtime_value(&component, "clicks").unwrap(), 1);
}

#[test]
fn arriving_results_keep_the_active_option_only_while_it_is_listed() {
    let mut component = host_with(INLINE, SCRIPT);
    press(&mut component, "ArrowDown");
    press(&mut component, "ArrowDown");
    call(&mut component, "fewer");
    assert_eq!(active(&component).as_deref(), Some("oslo"));
    call(&mut component, "other");
    assert_eq!(active(&component), None);
    press(&mut component, "Enter");
    assert_eq!(text(&component, "chosen"), "", "nothing is active");
    assert!(runtime_bool(&component, "open"));
}

#[test]
fn an_arrow_pressed_before_the_results_takes_their_first_option() {
    let mut component = host_with(INLINE, SCRIPT);
    call(&mut component, "none");
    press(&mut component, "ArrowDown");
    assert_eq!(active(&component), None);
    call(&mut component, "other");
    assert_eq!(active(&component).as_deref(), Some("bern"));
}

#[test]
fn typing_drops_the_active_option_for_the_offered_one() {
    let mut component = host_with(INLINE, &SCRIPT.replace("first = false", "first = true"));
    type_text(&mut component, "o");
    paint(&mut component);
    assert_eq!(active(&component).as_deref(), Some("brno"));
    press(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("oslo"));

    call(&mut component, "start_loading");
    assert_eq!(active(&component).as_deref(), Some("oslo"));
    type_text(&mut component, "s");
    paint(&mut component);
    assert_eq!(
        active(&component),
        None,
        "results of the previous text are not offered"
    );
    press(&mut component, "Enter");
    assert_eq!(text(&component, "chosen"), "");
    call(&mut component, "other");
    call(&mut component, "loaded");
    assert_eq!(active(&component).as_deref(), Some("bern"));
}

#[test]
fn composition_owns_the_keys_and_filters_only_when_committed() {
    let mut component = host_with(INLINE, SCRIPT);
    compose(&mut component, Some("お"), None);
    assert_eq!(runtime_value(&component, "typings").unwrap(), 0);
    assert!(!runtime_bool(&component, "open"));
    for key in ["ArrowDown", "Enter", "Escape"] {
        press(&mut component, key);
    }
    assert!(!runtime_bool(&component, "open"));
    compose(&mut component, None, Some("大阪"));
    assert_eq!(text(&component, "query"), "大阪");
    assert!(runtime_bool(&component, "open"));
    press(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("brno"));
    compose(&mut component, Some("か"), None);
    press(&mut component, "Enter");
    press(&mut component, "Escape");
    assert_eq!(text(&component, "chosen"), "");
    assert!(runtime_bool(&component, "open"));
}

#[test]
fn a_listbox_without_a_popup_is_always_open() {
    let contents = INLINE
        .replace(r#"<details open={open} onopenchange={changed}>"#, "<box>")
        .replace("</details>", "</box>");
    let mut component = host_with(&contents, SCRIPT);
    press(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("brno"));
    press(&mut component, "Enter");
    assert_eq!(text(&component, "chosen"), "brno");
}

#[test]
fn roles_and_positions_are_published() {
    let mut component = host_with(INLINE, SCRIPT);
    press(&mut component, "ArrowDown");
    let tree = component.last_tree.as_ref().unwrap();
    let semantics = AccessibilityTree::publish(tree);
    let node = |reference: &str| {
        let id = first_node_with_ref(tree, reference).unwrap().id;
        semantics.nodes.iter().find(|node| node.id == id).unwrap()
    };
    assert_eq!(node("field").info.role, AccessibilityRole::Combobox);
    assert_eq!(node("field").info.state.expanded, Some(true));
    assert_eq!(node("field").relationships.controls, [node("results").id]);
    assert_eq!(node("results").info.role, AccessibilityRole::Listbox);
    assert_eq!(node("oslo").info.role, AccessibilityRole::Option);
    assert_eq!(node("oslo").info.position_in_set, Some(2));
    assert_eq!(node("oslo").info.set_size, Some(3));
}

fn popover_host() -> FrontendSurfaceComponent {
    let contents = INLINE
        .replace(
            "<details open={open}",
            r#"<popover ref="popup" class="panel" open-on="click" anchor-ref="field" aria-label="Cities" open={open}"#,
        )
        .replace("</details>", "</popover>");
    host_with(&contents, SCRIPT)
}

#[test]
fn a_popover_opens_by_key_or_press_without_taking_the_focus() {
    let mut component = popover_host();
    press(&mut component, "ArrowDown");
    paint(&mut component);
    assert!(runtime_bool(&component, "open"));
    assert_field_focused(&component);
    assert_eq!(active(&component).as_deref(), Some("brno"));
    press(&mut component, "Space");
    assert!(runtime_bool(&component, "open"), "Space is text");
    press(&mut component, "Escape");
    assert!(!runtime_bool(&component, "open"));

    click(&mut component, "field");
    paint(&mut component);
    assert!(runtime_bool(&component, "open"));
    assert_field_focused(&component);
    click(&mut component, "field");
    assert!(
        runtime_bool(&component, "open"),
        "pressing again places the caret"
    );
}

/// The options are published where the popup shows them, in the full and the
/// incrementally updated projection, and are gone with the popup.
#[test]
fn a_popup_publishes_its_options_at_the_placement_the_shell_reports() {
    let mut component = popover_host();
    press(&mut component, "ArrowDown");
    paint(&mut component);
    let popup = key_for(&component, "popup");
    component.set_child_popup_placement(
        &popup,
        Some(mesh_core_elements::PlacedPopup {
            position: (30, -90),
            displacement: (0, -120),
        }),
    );
    assert!(component.wants_render(), "a moved popup is published");
    for key in ["", "ArrowDown", "ArrowDown"] {
        if key.is_empty() {
            paint(&mut component);
        } else {
            press(&mut component, key);
        }
        let tree = component.last_tree.as_ref().unwrap();
        let semantics = AccessibilityTree::publish(tree);
        let snapshot = component.last_frame_snapshot.as_ref().unwrap();
        for reference in ["popup", "results", "rome"] {
            let node = first_node_with_ref(tree, reference).unwrap();
            let popup = first_node_with_ref(tree, "popup").unwrap();
            let published = semantics
                .nodes
                .iter()
                .find(|entry| entry.id == node.id)
                .unwrap();
            let expected = (
                node.layout.x - popup.layout.x + 30.0,
                node.layout.y - popup.layout.y - 90.0,
            );
            assert_eq!(
                (published.bounds.x, published.bounds.y),
                expected,
                "{reference}"
            );
            let retained = snapshot.node_by_id(node.id).unwrap().semantic().unwrap();
            assert_eq!(
                (retained.bounds.x, retained.bounds.y),
                expected,
                "{reference}"
            );
        }
        let id = |reference| first_node_with_ref(tree, reference).unwrap().id;
        let popup = semantics
            .nodes
            .iter()
            .find(|node| node.id == id("popup"))
            .unwrap();
        assert_eq!(popup.relationships.popover_trigger, Some(id("field")));
    }
    assert_eq!(active(&component).as_deref(), Some("rome"));

    press(&mut component, "Escape");
    let tree = component.last_tree.as_ref().unwrap();
    let option = first_node_with_ref(tree, "rome").unwrap().id;
    assert!(
        !AccessibilityTree::publish(tree)
            .nodes
            .iter()
            .any(|node| node.id == option)
    );
    let snapshot = component.last_frame_snapshot.as_ref().unwrap();
    assert!(snapshot.node_by_id(option).unwrap().semantic().is_none());
}

#[test]
fn an_option_pressed_in_the_popup_surface_is_chosen_and_leaves_the_focus() {
    let mut component = popover_host();
    press(&mut component, "ArrowDown");
    paint(&mut component);
    let popup = key_for(&component, "popup");
    let (left, top, right, bottom) = {
        let popup = find_node_by_key(component.last_tree.as_ref().unwrap(), &popup).unwrap();
        find_node_bounds_by_key(popup, &key_for(&component, "oslo"), 0.0, 0.0).unwrap()
    };
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    for event in [
        ComponentInput::PointerMove { x, y },
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: false,
        },
    ] {
        component
            .handle_child_surface_input(&popup, &default_theme(), 400, 400, (0.0, 0.0), event)
            .unwrap();
        paint(&mut component);
    }
    assert_eq!(text(&component, "chosen"), "oslo");
    assert_eq!(text(&component, "reason"), "select");
    assert!(!runtime_bool(&component, "open"));
    assert_field_focused(&component);
}

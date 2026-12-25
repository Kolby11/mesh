use super::*;
use mesh_core_elements::{AccessibilityRole, AccessibilityTree, NodeState};

const WIDTH: u32 = 240;
const HEIGHT: u32 = 200;

/// A city field over four options, the second disabled. `field_attrs` adds
/// `must-match`/`autoselect`; `popup` puts the list box in a managed popover.
fn source(field_attrs: &str, popup: bool) -> String {
    let (open, close) = if popup {
        (
            r#"<popover class="shell" open={open} anchor-ref="field" open-on="combobox" onopenchange={onOpenChange} aria-label="Cities">"#,
            "</popover>",
        )
    } else {
        ("", "")
    };
    format!(
        r#"
<template>
    <column class="root">
        <input class="field" ref="field" listbox="results" value={{query}} oninput={{onQuery}} onselect={{onSelect}} {field_attrs} aria-label="City" />
        <button class="after" aria-label="After" />
        {open}
        <scroll class="viewport">
            <list class="results" ref="results" role="listbox" busy={{loading}} aria-label="Cities">
                {{#for city in shown key={{city.id}}}}
                    <list-item class="opt" value={{city.id}} label={{city.name}} disabled={{city.off}} onactivate={{onPick(city.id)}}>
                        <text class="opt-text">{{city.name}}</text>
                    </list-item>
                {{/for}}
            </list>
        </scroll>
        {close}
    </column>
</template>
<script lang="luau">
open = false
query = ""
loading = false
picked = ""
selected = ""
select_count = 0
reason = ""
open_reason = ""
all = {{
    {{ id = "ber", name = "Berlin", off = false }},
    {{ id = "bos", name = "Boston", off = true }},
    {{ id = "bru", name = "Brussels", off = false }},
    {{ id = "par", name = "Paris", off = false }},
}}
shown = all
function onQuery(value)
    query = value
    local list = {{}}
    for _, city in all do
        if value == "" or string.find(string.lower(city.name), string.lower(value), 1, true) then
            list[#list + 1] = city
        end
    end
    shown = list
end
function onSelect(event)
    selected = tostring(event.value)
    reason = event.reason
    select_count += 1
end
function onPick(id)
    picked = id
end
function onOpenChange(event)
    open_reason = event.reason
end
</script>
<style>
.root {{ width: 240px; height: 200px; }}
.field {{ width: 200px; height: 28px; }}
.after {{ width: 40px; height: 20px; }}
.shell {{ width: fit; height: fit; }}
.viewport {{ width: 200px; height: 60px; }}
.results {{ width: 200px; }}
.opt {{ width: 200px; height: 24px; }}
.opt:focus-visible {{ border-width: 2px; }}
</style>
"#
    )
}

fn repaint(component: &mut FrontendSurfaceComponent) {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(WIDTH, HEIGHT);
    // The second frame carries state the first frame's reconcile produced.
    for _ in 0..2 {
        component
            .paint_raster(
                &theme,
                SurfaceExtent::unpadded(WIDTH, HEIGHT),
                &mut buffer,
                1.0,
            )
            .unwrap();
    }
}

fn mount(field_attrs: &str, popup: bool) -> FrontendSurfaceComponent {
    let mut component = test_frontend_component(&source(field_attrs, popup));
    component.visible = true;
    repaint(&mut component);
    let (x, y) = center_of(&component, "field");
    for pressed in [true, false] {
        send(
            &mut component,
            ComponentInput::PointerButton {
                x,
                y,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        );
    }
    assert_eq!(component.focused_key, Some(class_key(&component, "field")));
    component
}

fn send(component: &mut FrontendSurfaceComponent, input: ComponentInput) -> Vec<CoreRequest> {
    let requests = component
        .handle_input(&default_theme(), WIDTH, HEIGHT, input)
        .unwrap();
    repaint(component);
    requests
}

/// Deliver `input` without painting, as when two events arrive in one turn.
fn send_unpainted(component: &mut FrontendSurfaceComponent, input: ComponentInput) {
    component
        .handle_input(&default_theme(), WIDTH, HEIGHT, input)
        .unwrap();
}

fn key_input(name: &str, alt: bool) -> ComponentInput {
    ComponentInput::KeyPressed {
        key: name.into(),
        modifiers: KeyModifiers {
            alt,
            ..KeyModifiers::default()
        },
    }
}

fn key(component: &mut FrontendSurfaceComponent, name: &str) {
    send(component, key_input(name, false));
}

fn edit(commit: Option<&str>, preedit: Option<&str>) -> ComponentInput {
    ComponentInput::TextInputEdit {
        preedit_present: preedit.is_some(),
        preedit: preedit.map(str::to_owned),
        preedit_cursor_begin: 0,
        preedit_cursor_end: preedit.map_or(0, |text| text.len() as i32),
        commit: commit.map(str::to_owned),
        before_bytes: 0,
        after_bytes: 0,
    }
}

fn type_text(component: &mut FrontendSurfaceComponent, text: &str) {
    send(component, edit(Some(text), None));
}

fn tree(component: &FrontendSurfaceComponent) -> &WidgetNode {
    component.last_tree.as_ref().expect("rendered tree")
}

fn class_key(component: &FrontendSurfaceComponent, class: &str) -> String {
    first_node_by_class(tree(component), class)
        .and_then(WidgetNode::mesh_key)
        .unwrap_or_else(|| panic!("{class} key"))
        .to_owned()
}

fn center_of(component: &FrontendSurfaceComponent, class: &str) -> (f32, f32) {
    let key = class_key(component, class);
    let (left, top, right, bottom) =
        find_node_bounds_by_key(tree(component), &key, 0.0, 0.0).expect("bounds");
    ((left + right) / 2.0, (top + bottom) / 2.0)
}

fn options(component: &FrontendSurfaceComponent) -> Vec<&WidgetNode> {
    fn collect<'a>(node: &'a WidgetNode, out: &mut Vec<&'a WidgetNode>) {
        if node
            .attributes
            .get(Prop::Class)
            .is_some_and(|class| class == "opt")
        {
            out.push(node);
        }
        for child in &node.children {
            collect(child, out);
        }
    }
    let mut out = Vec::new();
    collect(tree(component), &mut out);
    out
}

fn value_of(node: &WidgetNode) -> String {
    node.attributes.get(Prop::Value).cloned().unwrap_or_default()
}

/// The option that shows focus, by `value`.
fn active(component: &FrontendSurfaceComponent) -> Option<String> {
    options(component)
        .into_iter()
        .find(|node| node.state.contains(NodeState::FOCUS_VISIBLE))
        .map(value_of)
}

fn script(component: &FrontendSurfaceComponent, name: &str) -> String {
    component
        .runtimes
        .lock()
        .unwrap()
        .values()
        .find_map(|runtime| runtime.script_ctx.state().get(name))
        .map(|value| match value {
            serde_json::Value::String(text) => text,
            other => other.to_string(),
        })
        .unwrap_or_default()
}

fn set_script(component: &mut FrontendSurfaceComponent, name: &str, value: serde_json::Value) {
    for runtime in component.runtimes.lock().unwrap().values_mut() {
        runtime.script_ctx.assign_global(name, &value).unwrap();
    }
    component.invalidate_script_state();
    repaint(component);
}

fn field_text(component: &FrontendSurfaceComponent) -> String {
    first_node_by_class(tree(component), "field")
        .and_then(|node| node.attributes.get(Prop::Value).cloned())
        .unwrap_or_default()
}

fn is_open(component: &FrontendSurfaceComponent) -> bool {
    script(component, "open") == "true"
}

#[test]
fn arrows_move_the_active_option_past_disabled_ones_and_wrap_while_focus_stays_in_the_field() {
    let mut component = mount("", false);
    let field = class_key(&component, "field");
    assert_eq!(active(&component), None);

    key(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("ber"));
    key(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("bru"), "Boston is disabled");
    key(&mut component, "ArrowDown");
    key(&mut component, "ArrowDown");
    assert_eq!(active(&component).as_deref(), Some("ber"), "Down wraps");
    key(&mut component, "ArrowUp");
    assert_eq!(active(&component).as_deref(), Some("par"), "Up wraps");
    key(&mut component, "Home");
    assert_eq!(active(&component).as_deref(), Some("ber"));
    key(&mut component, "End");
    assert_eq!(active(&component).as_deref(), Some("par"));

    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));
    let focused: Vec<_> = options(&component)
        .into_iter()
        .filter(|node| node.state.contains(NodeState::FOCUSED))
        .collect();
    assert!(focused.is_empty(), "no option takes focus");
}

#[test]
fn home_and_end_stay_with_the_caret_until_the_user_moves_into_the_list() {
    let mut component = mount(r#"autoselect="true""#, false);
    type_text(&mut component, "b");
    assert_eq!(active(&component).as_deref(), Some("ber"), "autoselect");
    key(&mut component, "End");
    assert_eq!(active(&component).as_deref(), Some("ber"));
}

#[test]
fn page_keys_move_by_the_viewport_without_wrapping() {
    let mut component = mount("", false);
    key(&mut component, "ArrowDown");
    // The 60 px viewport fits two 24 px options, so a page is one option.
    key(&mut component, "PageDown");
    assert_eq!(active(&component).as_deref(), Some("bru"));
    key(&mut component, "PageDown");
    key(&mut component, "PageDown");
    assert_eq!(active(&component).as_deref(), Some("par"), "clamped at the end");
    key(&mut component, "PageUp");
    key(&mut component, "PageUp");
    key(&mut component, "PageUp");
    assert_eq!(active(&component).as_deref(), Some("ber"), "clamped at the start");
}

#[test]
fn the_active_option_scrolls_into_view() {
    let mut component = mount("", false);
    key(&mut component, "ArrowUp");
    assert_eq!(active(&component).as_deref(), Some("par"));
    let viewport = first_node_by_class(tree(&component), "viewport").unwrap().id;
    let target = component
        .scroll_animations
        .get(&viewport)
        .map(|animation| animation.target.y)
        .or_else(|| component.scroll_offsets.get(&viewport).map(|offset| offset.y))
        .unwrap_or_default();
    assert!(target > 0.0, "the last option lies below the 60 px viewport");
}

#[test]
fn enter_commits_the_active_option_and_writes_its_label() {
    let mut component = mount("", false);
    key(&mut component, "ArrowDown");
    key(&mut component, "ArrowDown");
    key(&mut component, "Enter");

    assert_eq!(script(&component, "selected"), "bru");
    assert_eq!(script(&component, "reason"), "enter");
    assert_eq!(script(&component, "picked"), "bru", "the option's own handler ran");
    assert_eq!(field_text(&component), "Brussels");
    assert_eq!(script(&component, "query"), "Brussels", "oninput saw the new text");
    assert_eq!(active(&component), None);
}

#[test]
fn free_text_enter_commits_the_text_and_must_match_enter_commits_nothing() {
    let mut component = mount("", false);
    type_text(&mut component, "zz");
    key(&mut component, "Enter");
    assert_eq!(script(&component, "selected"), "nil");
    assert_eq!(script(&component, "reason"), "enter");
    assert_eq!(field_text(&component), "zz");

    let mut component = mount(r#"must-match="true""#, false);
    type_text(&mut component, "zz");
    key(&mut component, "Enter");
    assert_eq!(script(&component, "select_count"), "0");
}

#[test]
fn escape_clears_free_text_and_reverts_must_match_to_the_last_commit() {
    let mut component = mount("", false);
    type_text(&mut component, "pa");
    key(&mut component, "Escape");
    assert_eq!(field_text(&component), "");
    assert_eq!(script(&component, "query"), "");

    let mut component = mount(r#"must-match="true""#, false);
    key(&mut component, "ArrowDown");
    key(&mut component, "Enter");
    assert_eq!(field_text(&component), "Berlin");
    type_text(&mut component, "x");
    assert_eq!(field_text(&component), "Berlinx");
    key(&mut component, "Escape");
    assert_eq!(field_text(&component), "Berlin");
}

#[test]
fn leaving_a_must_match_field_drops_uncommitted_text_and_tab_commits_a_chosen_option() {
    let mut component = mount(r#"must-match="true""#, false);
    type_text(&mut component, "pa");
    key(&mut component, "Tab");
    assert_ne!(component.focused_key, Some(class_key(&component, "field")));
    assert_eq!(field_text(&component), "");
    assert_eq!(script(&component, "select_count"), "0");

    let mut component = mount(r#"must-match="true""#, false);
    type_text(&mut component, "pa");
    key(&mut component, "ArrowDown");
    key(&mut component, "Tab");
    assert_eq!(script(&component, "selected"), "par");
    assert_eq!(script(&component, "reason"), "tab");
    assert_eq!(field_text(&component), "Paris");
    assert_ne!(component.focused_key, Some(class_key(&component, "field")));
}

#[test]
fn composing_text_keeps_navigation_keys_and_filtering_with_the_input_method() {
    let mut component = mount(r#"autoselect="true""#, false);
    type_text(&mut component, "b");
    assert_eq!(options(&component).len(), 3);
    assert_eq!(active(&component).as_deref(), Some("ber"));

    send(&mut component, edit(None, Some("ru")));
    assert_eq!(script(&component, "query"), "b", "preedit does not filter");
    assert_eq!(options(&component).len(), 3);
    for name in ["ArrowDown", "Enter", "Escape"] {
        key(&mut component, name);
    }
    assert_eq!(active(&component).as_deref(), Some("ber"));
    assert_eq!(script(&component, "select_count"), "0");
    assert_eq!(script(&component, "query"), "b");

    send(&mut component, edit(Some("ru"), None));
    assert_eq!(script(&component, "query"), "bru", "committed text filters");
    assert_eq!(active(&component).as_deref(), Some("bru"));
}

#[test]
fn the_active_option_follows_its_value_when_results_are_replaced() {
    let mut component = mount("", false);
    key(&mut component, "ArrowUp");
    assert_eq!(active(&component).as_deref(), Some("par"));

    // Late results reorder and shrink the list; Paris survives.
    set_script(
        &mut component,
        "shown",
        serde_json::json!([
            { "id": "par", "name": "Paris", "off": false },
            { "id": "pra", "name": "Prague", "off": false },
        ]),
    );
    assert_eq!(active(&component).as_deref(), Some("par"));

    set_script(
        &mut component,
        "shown",
        serde_json::json!([{ "id": "pra", "name": "Prague", "off": false }]),
    );
    assert_eq!(active(&component), None, "a vanished option is not replaced silently");
    key(&mut component, "Enter");
    assert_eq!(script(&component, "selected"), "nil", "free text, not Prague");
}

#[test]
fn enter_never_commits_an_option_that_has_not_been_shown_as_active() {
    let mut component = mount(r#"must-match="true" autoselect="true""#, false);
    type_text(&mut component, "b");
    assert_eq!(active(&component).as_deref(), Some("ber"));

    // The text changes and Enter arrives before a frame shows the new
    // results: the old first option must not be committed for the new text.
    send_unpainted(&mut component, edit(Some("r"), None));
    send_unpainted(&mut component, key_input("Enter", false));
    repaint(&mut component);
    assert_eq!(script(&component, "select_count"), "0");
    assert_eq!(active(&component).as_deref(), Some("bru"));

    key(&mut component, "Enter");
    assert_eq!(script(&component, "selected"), "bru");
}

#[test]
fn a_busy_list_box_holds_autoselect_and_empty_results_commit_nothing() {
    let mut component = mount(r#"must-match="true" autoselect="true""#, false);
    type_text(&mut component, "p");
    assert_eq!(active(&component).as_deref(), Some("par"));

    set_script(&mut component, "loading", serde_json::json!(true));
    key(&mut component, "Enter");
    assert_eq!(script(&component, "select_count"), "0", "stale while loading");

    set_script(&mut component, "shown", serde_json::json!([]));
    assert_eq!(active(&component), None);
    set_script(&mut component, "loading", serde_json::json!(false));
    key(&mut component, "ArrowDown");
    key(&mut component, "Enter");
    assert_eq!(script(&component, "select_count"), "0", "nothing to commit");

    set_script(
        &mut component,
        "shown",
        serde_json::json!([{ "id": "pra", "name": "Prague", "off": false }]),
    );
    assert_eq!(active(&component).as_deref(), Some("pra"));
    key(&mut component, "Enter");
    assert_eq!(script(&component, "selected"), "pra");
}

#[test]
fn a_click_commits_an_option_and_leaves_focus_in_the_field() {
    let mut component = mount("", false);
    let field = class_key(&component, "field");
    // The 60 px viewport shows the first two options whole.
    let first = options(&component)[0];
    let (x, y) = (
        first.layout.x + first.layout.width / 2.0,
        first.layout.y + first.layout.height / 2.0,
    );
    send(&mut component, ComponentInput::PointerMove { x, y });
    assert_eq!(active(&component).as_deref(), Some("ber"), "hover moves the active option");
    send(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));
    send(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: false,
        },
    );
    assert_eq!(script(&component, "selected"), "ber");
    assert_eq!(script(&component, "reason"), "click");
    assert_eq!(script(&component, "picked"), "ber");
    assert_eq!(field_text(&component), "Berlin");
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));
}

#[test]
fn a_disabled_option_is_not_committed_by_a_click() {
    let mut component = mount("", false);
    let second = options(&component)[1];
    let (x, y) = (
        second.layout.x + second.layout.width / 2.0,
        second.layout.y + second.layout.height / 2.0,
    );
    send(&mut component, ComponentInput::PointerMove { x, y });
    for pressed in [true, false] {
        send(
            &mut component,
            ComponentInput::PointerButton {
                x,
                y,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        );
    }
    assert_eq!(script(&component, "select_count"), "0");
    assert_eq!(active(&component), None);
}

#[test]
fn keyboard_navigation_wins_over_a_resting_pointer() {
    let mut component = mount("", false);
    let first = options(&component)[0];
    let (x, y) = (
        first.layout.x + first.layout.width / 2.0,
        first.layout.y + first.layout.height / 2.0,
    );
    send(&mut component, ComponentInput::PointerMove { x, y });
    assert_eq!(active(&component).as_deref(), Some("ber"));
    key(&mut component, "ArrowUp");
    assert_eq!(active(&component).as_deref(), Some("par"));
    // The same position again is not motion onto another option.
    send(&mut component, ComponentInput::PointerMove { x, y });
    assert_eq!(active(&component).as_deref(), Some("par"));
}

#[test]
fn typing_and_arrows_open_the_popup_and_escape_closes_it_before_touching_the_text() {
    let mut component = mount("", true);
    let field = class_key(&component, "field");
    assert!(!is_open(&component));

    type_text(&mut component, "b");
    assert!(is_open(&component));
    assert_eq!(script(&component, "open_reason"), "input");
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));

    key(&mut component, "Escape");
    assert!(!is_open(&component));
    assert_eq!(script(&component, "open_reason"), "escape");
    assert_eq!(field_text(&component), "b", "the first Escape only closes");
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));
    key(&mut component, "Escape");
    assert_eq!(field_text(&component), "");

    send(&mut component, key_input("ArrowDown", true));
    assert!(is_open(&component));
    assert_eq!(active(&component), None, "Alt+Down opens without moving");
    send(&mut component, key_input("ArrowUp", true));
    assert!(!is_open(&component));

    key(&mut component, "ArrowDown");
    assert!(is_open(&component));
    assert_eq!(active(&component).as_deref(), Some("ber"));
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));

    key(&mut component, "Enter");
    assert!(!is_open(&component));
    assert_eq!(script(&component, "open_reason"), "commit");
    assert_eq!(script(&component, "selected"), "ber");
    assert_eq!(field_text(&component), "Berlin");
    assert!(!is_open(&component), "writing the label does not reopen the popup");
}

#[test]
fn space_types_into_a_popup_combobox_instead_of_toggling_it() {
    let mut component = mount("", true);
    send(&mut component, key_input(" ", false));
    send(
        &mut component,
        ComponentInput::KeyReleased {
            key: " ".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    assert!(!is_open(&component), "a combobox field is not a toggle button");
}

#[test]
fn an_outside_press_and_tab_close_the_popup_and_a_must_match_field_reverts() {
    let mut component = mount(r#"must-match="true""#, true);
    type_text(&mut component, "pa");
    assert!(is_open(&component));
    let (x, y) = center_of(&component, "after");
    for pressed in [true, false] {
        send(
            &mut component,
            ComponentInput::PointerButton {
                x,
                y,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        );
    }
    assert!(!is_open(&component));
    assert_eq!(field_text(&component), "");

    let mut component = mount("", true);
    type_text(&mut component, "pa");
    key(&mut component, "Tab");
    assert!(!is_open(&component));
    assert_eq!(field_text(&component), "pa", "free text survives Tab");
}

#[test]
fn a_press_on_a_popup_option_commits_without_moving_focus() {
    let mut component = mount("", true);
    let field = class_key(&component, "field");
    type_text(&mut component, "b");
    assert!(is_open(&component));

    let shell = first_node_by_class(tree(&component), "shell").expect("popover");
    let shell_key = shell.mesh_key().unwrap().to_owned();
    let option = options(&component)[0];
    let (x, y) = (
        option.layout.x - shell.layout.x + option.layout.width / 2.0,
        option.layout.y - shell.layout.y + option.layout.height / 2.0,
    );
    let mut popup = |component: &mut FrontendSurfaceComponent, input: ComponentInput| {
        component
            .handle_child_surface_input(&shell_key, &default_theme(), WIDTH, HEIGHT, (0.0, 0.0), input)
            .unwrap();
        repaint(component);
    };
    popup(&mut component, ComponentInput::PointerMove { x, y });
    assert_eq!(active(&component).as_deref(), Some("ber"));
    popup(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));
    assert!(is_open(&component), "a press inside the popup is not outside");
    popup(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: false,
        },
    );
    assert_eq!(script(&component, "selected"), "ber");
    assert_eq!(field_text(&component), "Berlin");
    assert!(!is_open(&component));
    assert_eq!(component.focused_key.as_deref(), Some(field.as_str()));
}

#[test]
fn the_semantic_tree_relates_field_list_box_and_active_option() {
    let mut component = mount("", false);
    key(&mut component, "ArrowDown");
    key(&mut component, "ArrowDown");

    let published = AccessibilityTree::publish(tree(&component));
    let field_id = first_node_by_class(tree(&component), "field").unwrap().id;
    let list_id = first_node_by_class(tree(&component), "results").unwrap().id;
    let option_ids: Vec<_> = options(&component).iter().map(|node| node.id).collect();
    let node = |id| {
        published
            .nodes
            .iter()
            .find(|node| node.id == id)
            .expect("semantic node")
    };

    let field = node(field_id);
    assert_eq!(field.info.role, AccessibilityRole::Combobox);
    assert!(field.info.focused);
    assert_eq!(field.info.state.expanded, Some(true));
    assert_eq!(field.relationships.controls, vec![list_id]);
    assert_eq!(field.relationships.active_descendant, Some(option_ids[2]));
    assert_eq!(node(list_id).info.role, AccessibilityRole::ListBox);
    assert_eq!(
        node(list_id).relationships.active_descendant,
        Some(option_ids[2])
    );
    let third = node(option_ids[2]);
    assert_eq!(third.info.role, AccessibilityRole::Option);
    assert_eq!((third.info.position_in_set, third.info.set_size), (Some(3), Some(4)));
    assert!(!third.info.focused);
    assert!(node(option_ids[1]).info.state.disabled);
}

#[test]
fn a_closed_popup_combobox_is_collapsed_and_an_open_one_names_its_active_option() {
    let mut component = mount("", true);
    let field_id = first_node_by_class(tree(&component), "field").unwrap().id;
    let field = |component: &FrontendSurfaceComponent| {
        AccessibilityTree::publish(tree(component))
            .nodes
            .into_iter()
            .find(|node| node.id == field_id)
            .expect("field")
    };
    assert_eq!(field(&component).info.state.expanded, Some(false));

    key(&mut component, "ArrowDown");
    let list_id = first_node_by_class(tree(&component), "results").unwrap().id;
    let first = options(&component)[0].id;
    let published = field(&component);
    assert_eq!(published.info.state.expanded, Some(true));
    assert_eq!(published.relationships.controls, vec![list_id]);
    assert_eq!(published.relationships.active_descendant, Some(first));
}

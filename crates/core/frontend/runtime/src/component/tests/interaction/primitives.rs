use super::*;
use mesh_core_frontend_shell_adapter::ShellComponent;

pub(super) fn host(contents: &str, script: &str) -> FrontendSurfaceComponent {
    let mut component = test_frontend_component_with_required_icons(
        &format!(
            r#"
<template><column class="root">{contents}</column></template>
<script lang="luau">{script}</script>
<style>
.root {{ width: 400px; height: 400px; }}
button {{ width: 80px; height: 24px; }}
.panel {{ width: 200px; height: fit; min-height: 30px; }}
.item {{ width: 100px; height: 24px; }}
.scroller {{ width: 200px; height: 100px; overflow: auto; }}
.tall {{ width: 300px; height: 600px; }}
</style>"#
        ),
        &[],
    );
    paint(&mut component);
    component
}

pub(super) fn paint(component: &mut FrontendSurfaceComponent) {
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(400, 400),
            &mut PixelBuffer::new(400, 400),
            1.0,
        )
        .unwrap();
}

pub(super) fn key_for(component: &FrontendSurfaceComponent, reference: &str) -> String {
    first_node_with_ref(component.last_tree.as_ref().unwrap(), reference)
        .unwrap()
        .mesh_key()
        .unwrap()
        .to_owned()
}

fn focus(component: &mut FrontendSurfaceComponent, reference: &str) {
    component.focused_key = Some(key_for(component, reference));
}

pub(super) fn input(component: &mut FrontendSurfaceComponent, input: ComponentInput) {
    component
        .handle_input(&default_theme(), 400, 400, input)
        .unwrap();
    paint(component);
}

fn key(component: &mut FrontendSurfaceComponent, key: &str, shift: bool) {
    input(
        component,
        ComponentInput::KeyPressed {
            key: key.into(),
            modifiers: KeyModifiers {
                shift,
                ..Default::default()
            },
        },
    );
}

fn assert_focus(component: &FrontendSurfaceComponent, reference: &str) {
    assert_eq!(component.focused_key, Some(key_for(component, reference)));
}

fn release(component: &mut FrontendSurfaceComponent, key: &str) {
    input(
        component,
        ComponentInput::KeyReleased {
            key: key.into(),
            modifiers: KeyModifiers::default(),
        },
    );
}

const DIALOG: &str = r#"
<button ref="trigger" onclick={show}>Open</button>
<dialog class="panel" ref="dialog" open={opened} aria-label="Test" onopenchange={changed}>
  <button ref="first" onclick={nest}>First</button>
  <button ref="last">Last</button>
  <sheet class="panel" ref="sheet" open={nested} aria-label="Nested">
    <button ref="nested">Nested</button>
  </sheet>
</dialog>
<button ref="away" onclick={away}>Away</button>
"#;
const SCRIPT: &str = r#"
opened = false
nested = false
clicks = 0
reason = ""
function show() opened = true end
function nest() nested = true end
function away() clicks += 1 end
function changed(event) reason = event.reason end
"#;

fn open_dialog(component: &mut FrontendSurfaceComponent) {
    focus(component, "trigger");
    key(component, "Enter", false);
    assert_focus(component, "first");
}

#[test]
fn modal_tab_wraps_both_directions_and_escape_restores_trigger() {
    let mut component = host(DIALOG, SCRIPT);
    open_dialog(&mut component);
    key(&mut component, "Tab", true);
    assert_focus(&component, "last");
    key(&mut component, "Tab", false);
    assert_focus(&component, "first");
    key(&mut component, "Escape", false);
    assert!(!runtime_bool(&component, "opened"));
    assert_focus(&component, "trigger");
    let dialog = first_node_with_ref(component.last_tree.as_ref().unwrap(), "dialog").unwrap();
    assert_eq!(dialog.layout.height, 0.0);
    assert!(
        !mesh_core_elements::AccessibilityTree::publish(component.last_tree.as_ref().unwrap())
            .nodes
            .iter()
            .any(|node| node.id == dialog.id)
    );
}

#[test]
fn nested_modal_escape_closes_only_sheet_and_returns_to_its_opener() {
    let mut component = host(DIALOG, SCRIPT);
    open_dialog(&mut component);
    key(&mut component, "Enter", false);
    assert_focus(&component, "nested");
    key(&mut component, "Escape", false);
    assert!(!runtime_bool(&component, "nested"));
    assert!(runtime_bool(&component, "opened"));
    assert_focus(&component, "first");
}

#[test]
fn outside_press_dismisses_without_activating_background_on_release() {
    let mut component = host(DIALOG, SCRIPT);
    open_dialog(&mut component);
    let away = key_for(&component, "away");
    let (left, top, right, bottom) =
        find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), &away, 0.0, 0.0).unwrap();
    let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    input(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    assert!(!runtime_bool(&component, "opened"));
    input(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: false,
        },
    );
    assert_eq!(runtime_number(&component, "clicks"), 0.0);
    assert_focus(&component, "trigger");
}

#[test]
fn empty_modal_keeps_focus_and_tab_inside_scope() {
    let mut component = host(
        r#"<button ref="away"/><dialog ref="empty" class="panel" open="true" aria-label="Empty"/>"#,
        "",
    );
    assert_focus(&component, "empty");
    key(&mut component, "Tab", false);
    assert_focus(&component, "empty");
}

#[test]
fn opening_dialog_focuses_its_first_text_field_before_earlier_buttons() {
    let component = host(
        r#"<dialog class="panel" open="true" aria-label="Search">
  <button ref="close"/>
  <input ref="search" class="item" aria-label="Search"/>
</dialog>"#,
        "",
    );
    assert_focus(&component, "search");
}

#[test]
fn autofocus_wins_over_text_fields_and_false_opts_the_scope_out() {
    let component = host(
        r#"<dialog class="panel" open="true" aria-label="Pick">
  <input ref="search" class="item" aria-label="Search"/>
  <button ref="ok" autofocus="true"/>
</dialog>"#,
        "",
    );
    assert_focus(&component, "ok");

    let component = host(
        r#"<button ref="away"/>
<dialog class="panel" open="true" aria-label="Quiet" modal="false" autofocus="false">
  <button ref="inside"/>
</dialog>"#,
        "",
    );
    assert_ne!(component.focused_key, Some(key_for(&component, "inside")));
}

const MENU: &str = r#"
<menu class="panel" ref="menu" aria-label="Commands">
  <menu-item class="item" ref="alpha" aria-label="Alpha"/>
  <column>
    <menu-item class="item" ref="beta" aria-label="Beta"/>
    <menu-item class="item" ref="disabled" aria-label="Bravo" disabled="true"/>
    <menu-item class="item" ref="bravo" aria-label="Bravo"/>
  </column>
  <menu-item class="panel" ref="more" aria-label="More">
    <text>More</text>
    <menu class="panel" ref="submenu" open={submenu} aria-label="More commands">
      <menu-item class="item" ref="child1"><text>Child one</text></menu-item>
      <menu-item class="item" ref="child2"><text>Child two</text></menu-item>
    </menu>
  </menu-item>
</menu>
"#;

#[test]
fn configured_activation_respects_control_kind_and_submenu_focus() {
    let mut component = host(
        r#"
        <switch ref="wifi" class="item" onchange={toggle} aria-label="Wi-Fi"/>
        <menu class="panel" ref="menu" aria-label="Commands">
          <button role="menuitem" ref="button" onclick={click}>Button</button>
          <command-item ref="row" class="item" onactivate={activate} aria-label="Command"/>
          <menu-item ref="parent" class="panel" aria-label="More">
            <menu class="panel" open={submenu} aria-label="More commands">
              <menu-item ref="child" class="item" onactivate={activate} aria-label="Child"/>
            </menu>
          </menu-item>
        </menu>"#,
        r#"
        submenu = false
        clicks = 0
        changes = 0
        commands = 0
        function click() clicks += 1 end
        function toggle() changes += 1 end
        function activate() commands += 1 end
        "#,
    );
    component.apply_settings(&crate::component::testing::test_settings_store_with(
        "shell",
        serde_json::json!({"keyboard": {
            "button_activation_keys": ["F6"],
            "toggle_activation_keys": ["F7", "m"]
        }}),
    )).unwrap();
    paint(&mut component);
    focus(&mut component, "button");
    key(&mut component, "F7", false);
    release(&mut component, "F7");
    assert_eq!(runtime_number(&component, "clicks"), 0.0);
    key(&mut component, "F6", false);
    assert_eq!(runtime_number(&component, "clicks"), 1.0);
    release(&mut component, "F6");
    assert_eq!(runtime_number(&component, "clicks"), 1.0);
    for (reference, counter) in [("wifi", "changes"), ("row", "commands")] {
        focus(&mut component, reference);
        key(&mut component, "F7", false);
        assert_eq!(runtime_number(&component, counter), 0.0);
        release(&mut component, "F7");
        assert_eq!(runtime_number(&component, counter), 1.0);
    }
    key(&mut component, "m", false);
    input(&mut component, ComponentInput::Char { ch: 'm' });
    assert_focus(&component, "row");
    release(&mut component, "m");
    assert_eq!(runtime_number(&component, "commands"), 2.0);
    focus(&mut component, "parent");
    key(&mut component, "Enter", false);
    release(&mut component, "Enter");
    assert!(!runtime_bool(&component, "submenu"));
    key(&mut component, "F7", false);
    assert!(runtime_bool(&component, "submenu"));
    assert_focus(&component, "child");
    release(&mut component, "F7");
    assert_eq!(runtime_number(&component, "commands"), 2.0);
}

#[test]
fn tabs_skip_disabled_rows_and_activate_the_new_panel_once() {
    let mut component = host(
        r#"
        <tabs class="panel" aria-label="Sections">
          <tab ref="first" class="item" selected="true" onactivate={activate}>One</tab>
          <tab ref="disabled" class="item" disabled="true" onactivate={activate}>Two</tab>
          <tab ref="last" class="item" onactivate={activate}>Three</tab>
        </tabs>"#,
        "count = 0\nfunction activate() count += 1 end",
    );
    focus(&mut component, "first");
    for (number, (binding, reference)) in [
        ("ArrowRight", "last"),
        ("ArrowDown", "first"),
        ("End", "last"),
        ("Home", "first"),
    ].into_iter().enumerate() {
        key(&mut component, binding, false);
        release(&mut component, binding);
        assert_focus(&component, reference);
        assert_eq!(runtime_number(&component, "count"), (number + 1) as f64);
    }
}

#[test]
fn menu_typeahead_accumulates_cycles_skips_disabled_and_expires() {
    let mut component = host(MENU, "submenu = false");
    focus(&mut component, "alpha");
    input(&mut component, ComponentInput::Char { ch: 'b' });
    assert_focus(&component, "beta");
    input(&mut component, ComponentInput::Char { ch: 'b' });
    assert_focus(&component, "bravo");
    component.primitives.typed_at = Some(Instant::now() - Duration::from_secs(1));
    input(
        &mut component,
        ComponentInput::TextInput { text: "be".into() },
    );
    assert_focus(&component, "beta");
    input(&mut component, ComponentInput::Char { ch: 't' });
    assert_focus(&component, "beta");
}

#[test]
fn menu_arrows_cross_wrappers_and_submenus_keep_their_own_roving_scope() {
    let mut component = host(MENU, "submenu = false");
    focus(&mut component, "alpha");
    key(&mut component, "ArrowDown", false);
    assert_focus(&component, "beta");
    key(&mut component, "ArrowDown", false);
    assert_focus(&component, "bravo");
    key(&mut component, "End", false);
    assert_focus(&component, "more");
    key(&mut component, "ArrowRight", false);
    assert!(runtime_bool(&component, "submenu"));
    assert_focus(&component, "child1");
    key(&mut component, "ArrowUp", false);
    assert_focus(&component, "child2");
    key(&mut component, "Escape", false);
    assert!(!runtime_bool(&component, "submenu"));
    assert_focus(&component, "more");
    key(&mut component, "Home", false);
    assert_focus(&component, "alpha");
}

#[test]
fn submenu_typeahead_uses_rendered_text_and_left_returns_to_parent_item() {
    let mut component = host(MENU, "submenu = false");
    focus(&mut component, "more");
    key(&mut component, "ArrowRight", false);
    input(
        &mut component,
        ComponentInput::TextInput {
            text: "child t".into(),
        },
    );
    assert_focus(&component, "child2");
    key(&mut component, "ArrowLeft", false);
    assert_focus(&component, "more");
    assert!(!runtime_bool(&component, "submenu"));
}

#[test]
fn opening_modal_does_not_activate_its_first_button_on_trigger_key_release() {
    let mut component = host(DIALOG, SCRIPT);
    open_dialog(&mut component);
    input(
        &mut component,
        ComponentInput::KeyReleased {
            key: "Enter".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    assert!(!runtime_bool(&component, "nested"));
    assert_focus(&component, "first");
}

#[test]
fn clicking_a_submenu_parent_opens_and_focuses_the_child_menu() {
    let mut component = host(MENU, "submenu = false");
    let target = key_for(&component, "more");
    let (left, top, right, _) =
        find_node_bounds_by_key(component.last_tree.as_ref().unwrap(), &target, 0.0, 0.0).unwrap();
    let (x, y) = ((left + right) / 2.0, top + 5.0);
    input(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    assert!(runtime_bool(&component, "submenu"));
    assert_focus(&component, "child1");
}

#[test]
fn submenu_triangle_holds_diagonal_travel_and_releases_on_reversal() {
    for (offset, start_x, cross_x, reverse_x) in [(100, 8.0, 60.0, 36.0), (-100, 92.0, 40.0, 64.0)]
    {
        let markup = format!(
            r#"
            <menu class="panel" style="margin-left: 110px; flex-direction: column;" aria-label="Commands">
                <menu-item class="item" ref="first" aria-label="First">
                    <menu open={{first}} open-on="hover" ref="child" style="position: absolute; left: {offset}px; top: 0px; width: 100px; height: 100px;" aria-label="First group">
                        <menu-item class="item" aria-label="Child" />
                    </menu>
                </menu-item>
                <menu-item class="item" ref="second" aria-label="Second">
                    <menu open={{second}} open-on="hover" aria-label="Second group">
                        <menu-item class="item" aria-label="Another child" />
                    </menu>
                </menu-item>
            </menu>"#
        );
        let mut component = host(&markup, "first = false; second = false");
        let bounds = |component: &FrontendSurfaceComponent, name| {
            find_node_bounds_by_key(
                component.last_tree.as_ref().unwrap(),
                &key_for(component, name),
                0.0,
                0.0,
            )
            .unwrap()
        };
        let (left, top, _, _) = bounds(&component, "first");
        input(
            &mut component,
            ComponentInput::PointerMove {
                x: left + start_x,
                y: top + 8.0,
            },
        );
        assert!(runtime_bool(&component, "first"));
        let panel = bounds(&component, "child");
        let origin = component.hovered_pos;
        let (left, top, _, _) = bounds(&component, "second");
        input(
            &mut component,
            ComponentInput::PointerMove {
                x: left + cross_x,
                y: top + 2.0,
            },
        );
        assert!(
            runtime_bool(&component, "first"),
            "offset {offset}, from {origin:?} across {:?} toward {panel:?}",
            component.hovered_pos
        );
        assert!(!runtime_bool(&component, "second"));
        input(
            &mut component,
            ComponentInput::PointerMove {
                x: left + reverse_x,
                y: top + 2.0,
            },
        );
        assert!(!runtime_bool(&component, "first"));
        assert!(runtime_bool(&component, "second"));
        let (left, top, _, _) = bounds(&component, "first");
        input(
            &mut component,
            ComponentInput::PointerMove {
                x: left + start_x,
                y: top + 8.0,
            },
        );
        let (left, top, _, _) = bounds(&component, "second");
        input(
            &mut component,
            ComponentInput::PointerMove {
                x: left + cross_x,
                y: top + 2.0,
            },
        );
        assert!(component.disclosures.pending_menu_open());
        focus(&mut component, "first");
        key(&mut component, "Right", false);
        assert!(!component.disclosures.pending_menu_open());
        let tree = component.last_tree.take().unwrap();
        component
            .run_due_disclosures(
                &tree,
                std::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .unwrap();
        component.last_tree = Some(tree);
        paint(&mut component);
        assert!(runtime_bool(&component, "first"));
        assert!(!runtime_bool(&component, "second"));
    }
}

fn input_value(component: &FrontendSurfaceComponent, reference: &str) -> String {
    first_node_with_ref(component.last_tree.as_ref().unwrap(), reference)
        .and_then(|node| node.attributes.get(Prop::Value).cloned())
        .unwrap_or_default()
}

#[test]
fn typing_survives_a_sibling_branch_changing_length() {
    let mut component = host(
        r#"{#if draft == ""}
    <text>Start</text><text>Recent</text>
{:else}
    <text>Results</text>
{/if}
<input ref="query" class="item" aria-label="Search" value={draft} oninput={change}/>
<input ref="other" class="item" aria-label="Other"/>"#,
        r#"draft = ""
function change(value) draft = value end"#,
    );
    focus(&mut component, "query");
    for ch in ["a", "b"] {
        input(&mut component, ComponentInput::TextInput { text: ch.into() });
        assert_focus(&component, "query");
    }
    assert_eq!(input_value(&component, "query"), "ab");
    assert_eq!(input_value(&component, "other"), "");
    key(&mut component, "Backspace", false);
    key(&mut component, "Backspace", false);
    assert_focus(&component, "query");
    assert_eq!(input_value(&component, "query"), "");
}

#[test]
fn a_keydown_handler_can_clear_its_own_input() {
    let mut component = host(
        r#"<input ref="bound" class="item" aria-label="Bound" value={draft}
    oninput={onDraft} onkeydown={submitBound}/>
<input ref="direct" class="item" aria-label="Direct" onkeydown={submitDirect}/>"#,
        r#"
draft = ""
submitted = ""
function onDraft(value) draft = value end
function submitBound(event)
    if event.key == "Enter" then
        submitted = draft
        draft = ""
    end
end
function submitDirect(event)
    if event.key == "Enter" then
        refs.direct:set_value("")
    end
end
"#,
    );

    for reference in ["bound", "direct"] {
        focus(&mut component, reference);
        input(
            &mut component,
            ComponentInput::TextInput {
                text: "hello".into(),
            },
        );
        assert_eq!(input_value(&component, reference), "hello");
        key(&mut component, "Enter", false);
        assert_eq!(
            input_value(&component, reference),
            "",
            "{reference} input clears from its own keydown"
        );
        input(&mut component, ComponentInput::TextInput { text: "x".into() });
        assert_eq!(input_value(&component, reference), "x");
    }
    assert_eq!(
        runtime_value(&component, "submitted"),
        Some(serde_json::json!("hello"))
    );
}

fn unpainted(component: &mut FrontendSurfaceComponent, events: Vec<ComponentInput>) {
    for event in events {
        component
            .handle_input(&default_theme(), 400, 400, event)
            .unwrap();
    }
}

fn type_then_enter() -> Vec<ComponentInput> {
    vec![
        ComponentInput::TextInput {
            text: "hello".into(),
        },
        ComponentInput::KeyPressed {
            key: "Enter".into(),
            modifiers: KeyModifiers::default(),
        },
    ]
}

#[test]
fn a_bound_input_clears_when_its_value_is_set_and_reset_before_a_paint() {
    // The second form reads the draft in a condition, which rebuilds the
    // template instead of patching the binding.
    for prefix in ["", r#"{#if draft ~= ""}<text>Typing</text>{/if}"#] {
        let mut component = host(
            &format!(
                r#"{prefix}<input ref="bound" class="item" aria-label="Bound" value={{draft}}
    oninput={{onDraft}} onkeydown={{submit}}/>"#
            ),
            r#"
draft = ""
submitted = ""
function onDraft(value) draft = value end
function submit(event)
    if event.key == "Enter" then
        submitted = draft
        draft = ""
    end
end
"#,
        );
        focus(&mut component, "bound");
        unpainted(&mut component, type_then_enter());
        paint(&mut component);
        assert_eq!(
            runtime_value(&component, "submitted"),
            Some(serde_json::json!("hello"))
        );
        assert_eq!(input_value(&component, "bound"), "", "prefix {prefix:?}");
        input(&mut component, ComponentInput::TextInput { text: "x".into() });
        assert_eq!(input_value(&component, "bound"), "x");
    }
}

#[test]
fn a_change_handler_that_resets_what_the_input_handler_stored_clears_the_field() {
    let mut component = host(
        r#"<input ref="code" class="item" aria-label="Code" value={code}
    oninput={store} onchange={submitWhenComplete}/>"#,
        r#"
code = ""
submitted = ""
function store(value) code = value end
function submitWhenComplete(value)
    if #value == 4 then
        submitted = value
        code = ""
    end
end
"#,
    );
    focus(&mut component, "code");
    input(&mut component, ComponentInput::TextInput { text: "1234".into() });
    assert_eq!(
        runtime_value(&component, "submitted"),
        Some(serde_json::json!("1234"))
    );
    assert_eq!(input_value(&component, "code"), "");
}

#[test]
fn typed_text_the_script_does_not_store_is_kept() {
    let mut component = host(
        r#"<input ref="bound" class="item" aria-label="Bound" value={name}
    oninput={onName} onkeydown={touch}/>
<text>{other}</text>"#,
        r#"
name = "Bob"
other = 0
function onName(value) other += 1 end
function touch() other += 1 end
"#,
    );
    focus(&mut component, "bound");
    unpainted(&mut component, type_then_enter());
    paint(&mut component);
    assert_eq!(input_value(&component, "bound"), "Bobhello");
}

#[test]
fn a_closed_popover_does_not_extend_its_scroll_container() {
    let component = host(
        r#"<column ref="scroller" class="scroller">
  <button ref="trigger">Open</button>
  <popover open={opened} anchor-ref="trigger"><box class="tall"/></popover>
</column>"#,
        "opened = false",
    );
    let scroller = first_node_with_ref(component.last_tree.as_ref().unwrap(), "scroller").unwrap();
    let metrics = scroller.scroll_metrics.unwrap();
    assert_eq!((metrics.max_x, metrics.max_y), (0.0, 0.0), "{metrics:?}");
}

#[test]
fn input_after_an_if_chain_keeps_focus_when_the_chain_changes_branch() {
    let mut component = host(
        r#"{#if searching}
  <column class="item" ref="results"><text>results</text></column>
{:else}
  <column class="item" ref="pinned"><text>pinned</text></column>
  <column class="item" ref="recent"><text>recent</text></column>
{/if}
<input ref="search" class="item" aria-label="Search" value={query} oninput={onSearch}/>"#,
        r#"
query = ""
searching = false
function onSearch(value)
    query = value
    searching = value ~= ""
end
"#,
    );

    focus(&mut component, "search");
    for (typed, expected) in [("a", "a"), ("b", "ab"), ("c", "abc")] {
        input(
            &mut component,
            ComponentInput::Char {
                ch: typed.chars().next().unwrap(),
            },
        );
        assert_focus(&component, "search");
        assert_eq!(input_value(&component, "search"), expected);
    }
    input(
        &mut component,
        ComponentInput::TextInput { text: "d".into() },
    );
    assert_eq!(input_value(&component, "search"), "abcd");
}

#[test]
fn rows_of_a_loop_with_a_conditional_body_have_unique_keys_and_act_on_their_own_row() {
    for keyed in [false, true] {
        let key_attr = if keyed { " key={row.id}" } else { "" };
        let mut component = host(
            &format!(
                r#"{{#for row in rows{key_attr}}}
  {{#if row.shown}}
    <button class="item" aria-label={{row.id}} onclick={{pick}}>{{row.id}}</button>
  {{/if}}
{{/for}}"#
            ),
            r#"
rows = { {id="a", shown=true}, {id="a", shown=true}, {id="a", shown=true} }
picked = ""
function pick(event) picked = "hit" end
"#,
        );
        let mut keys = Vec::new();
        collect_button_keys(component.last_tree.as_ref().unwrap(), &mut keys);
        let unique: std::collections::HashSet<_> = keys.iter().collect();
        assert_eq!(keys.len(), 3, "keyed={keyed}");
        assert_eq!(unique.len(), 3, "keyed={keyed}: {keys:?}");

        component.focused_key = Some(keys[1].clone());
        paint(&mut component);
        assert_eq!(component.focused_key.as_deref(), Some(keys[1].as_str()));
        key(&mut component, "Tab", false);
        assert_eq!(
            component.focused_key.as_deref(),
            Some(keys[2].as_str()),
            "keyed={keyed}: Tab from row 2 reaches row 3"
        );
    }
}

fn collect_button_keys(node: &mesh_core_elements::WidgetNode, keys: &mut Vec<String>) {
    if node.tag == "button" {
        keys.push(node.mesh_key().unwrap().to_owned());
    }
    for child in &node.children {
        collect_button_keys(child, keys);
    }
}

const SCROLLER: &str = r#"
<button ref="outside">Outside</button>
<scroll class="scroller" ref="scroller">
  <column class="tall" style="flex-shrink: 0">
    <button ref="one">One</button>
    <button ref="two">Two</button>
    <button ref="own" onkeydown={pressed}>Own</button>
  </column>
</scroll>
"#;

fn scroll_target(component: &FrontendSurfaceComponent) -> f32 {
    let id = first_node_with_ref(component.last_tree.as_ref().unwrap(), "scroller")
        .unwrap()
        .id;
    component
        .scroll_animations
        .get(&id)
        .map(|animation| animation.target.y)
        .or_else(|| component.scroll_offsets.get(&id).map(|offset| offset.y))
        .unwrap_or_default()
}

#[test]
fn arrows_walk_the_controls_of_a_scroll_container_then_leave_a_key_handler_alone() {
    let mut component = host(SCROLLER, "keys = 0 function pressed() keys += 1 end");
    focus(&mut component, "one");
    key(&mut component, "ArrowDown", false);
    assert_focus(&component, "two");
    key(&mut component, "ArrowUp", false);
    assert_focus(&component, "one");
    focus(&mut component, "own");
    key(&mut component, "ArrowUp", false);
    assert_focus(&component, "own");
    assert_eq!(scroll_target(&component), 0.0);
}

#[test]
fn arrows_scroll_the_container_under_the_pointer_when_focus_is_outside() {
    let mut component = host(SCROLLER, "function pressed() end");
    focus(&mut component, "outside");
    key(&mut component, "ArrowDown", false);
    assert_eq!(scroll_target(&component), 0.0, "the pointer is elsewhere");
    input(&mut component, ComponentInput::PointerMove { x: 150.0, y: 90.0 });
    key(&mut component, "ArrowDown", false);
    assert!(scroll_target(&component) > 0.0);
    assert_focus(&component, "outside");
}

#[test]
fn the_focused_element_keeps_its_keys_when_scrolled_out_of_view() {
    let mut component = host(
        SCROLLER,
        "keys = 0 function pressed() keys += 1 refs.outside:focus() end",
    );
    focus(&mut component, "own");
    let scroller = first_node_with_ref(component.last_tree.as_ref().unwrap(), "scroller")
        .unwrap()
        .id;
    component
        .scroll_offsets
        .insert(scroller, ScrollOffsetState { x: 0.0, y: 500.0 });
    component.invalidate_interaction_restyle();
    paint(&mut component);

    key(&mut component, "a", false);
    assert_focus(&component, "outside");
}

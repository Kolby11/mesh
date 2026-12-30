use super::super::*;
use crate::component::testing::{
    event_node, root_with, runtime_number, runtime_value, test_frontend_component,
};
use mesh_core_elements::Prop;
use mesh_core_frontend_shell_adapter::ShellComponent;

fn key(
    component: &mut FrontendSurfaceComponent,
    key: &str,
    modifiers: KeyModifiers,
) {
    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::KeyPressed {
                key: key.into(),
                modifiers,
            },
        )
        .unwrap();
}

fn focused_input_fixture(initial: &str, readonly: bool) -> (FrontendSurfaceComponent, NodeId) {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
input_seen = ""
change_count = 0
function onInputChange(value)
    input_seen = value
    change_count = change_count + 1
end
</script>
"#,
    );
    let mut input = event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        160.0,
        24.0,
        &[("change", "onInputChange")],
    );
    if readonly {
        input.attributes.insert(Prop::Readonly, "true".into());
    }
    let input_id = input.id;
    component.last_tree = Some(root_with(vec![input]));
    component.focused_key = Some("root/0".into());
    component.input_values.insert(input_id, initial.into());
    component.input_cursors.insert(input_id, initial.len());
    (component, input_id)
}

#[test]
fn input_caret_movement_handles_arrows_home_end_and_ctrl_words() {
    let (mut component, input_id) = focused_input_fixture("hello café world", false);
    let none = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };

    // Ctrl+ArrowLeft jumps to start of "world".
    key(&mut component, "ArrowLeft", ctrl);
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello café ".len())
    );
    assert_eq!(component.input_selection_anchor(input_id), None);

    // ArrowLeft moves back across space, then across 'é' (2 UTF-8 bytes).
    key(&mut component, "ArrowLeft", none);
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello café".len())
    );
    key(&mut component, "ArrowLeft", none);
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello caf".len())
    );

    // Home jumps to byte 0; Ctrl+ArrowRight jumps to end of "hello"; End jumps to len.
    key(&mut component, "Home", none);
    assert_eq!(component.input_cursors.get(&input_id).copied(), Some(0));

    key(&mut component, "ArrowRight", ctrl);
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello".len())
    );

    key(&mut component, "End", none);
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello café world".len())
    );

    // Pure caret moves never fire input/change handlers.
    assert_eq!(runtime_value(&component, "change_count"), Some(serde_json::json!(0)));
}

#[test]
fn input_shift_selection_and_collapse_update_ime_anchor_and_replace_on_type() {
    let (mut component, input_id) = focused_input_fixture("hello café world", false);
    let none = KeyModifiers::default();
    let shift = KeyModifiers {
        shift: true,
        ..Default::default()
    };
    let ctrl_shift = KeyModifiers {
        ctrl: true,
        shift: true,
        ..Default::default()
    };

    // Place caret before "café".
    component.input_cursors.insert(input_id, "hello ".len());

    // Shift+Ctrl+ArrowRight selects "café".
    key(&mut component, "ArrowRight", ctrl_shift);
    assert_eq!(
        component.input_selection_anchor(input_id),
        Some("hello ".len())
    );
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello café".len())
    );
    let ime_state = component.text_input_state().expect("focused text input state");
    assert_eq!(ime_state.anchor, "hello ".len());
    assert_eq!(ime_state.cursor, "hello café".len());

    // Typing via TextInput replaces the active selection ("café" -> "tea").
    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::TextInput { text: "tea".into() },
        )
        .unwrap();
    assert_eq!(
        component.input_values.get(&input_id).map(String::as_str),
        Some("hello tea world")
    );
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello tea".len())
    );
    assert_eq!(component.input_selection_anchor(input_id), None);
    assert_eq!(
        runtime_value(&component, "input_seen"),
        Some(serde_json::json!("hello tea world"))
    );

    // Shift+ArrowLeft selects 'a', then non-shift ArrowLeft collapses to selection start.
    key(&mut component, "ArrowLeft", shift);
    assert_eq!(
        component.input_selection_anchor(input_id),
        Some("hello tea".len())
    );
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello te".len())
    );
    key(&mut component, "ArrowLeft", none);
    assert_eq!(component.input_selection_anchor(input_id), None);
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("hello te".len())
    );
}

#[test]
fn input_ctrl_a_backspace_and_char_replace_selection() {
    let (mut component, input_id) = focused_input_fixture("replace me", false);
    let none = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };

    // Ctrl+A selects the entire value.
    component.input_cursors.insert(input_id, 3);
    key(&mut component, "a", ctrl);
    assert_eq!(component.input_selection_anchor(input_id), Some(0));
    assert_eq!(
        component.input_cursors.get(&input_id).copied(),
        Some("replace me".len())
    );

    // Char input replaces the full selection.
    component
        .handle_input(&default_theme(), 240, 160, ComponentInput::Char { ch: 'X' })
        .unwrap();
    assert_eq!(
        component.input_values.get(&input_id).map(String::as_str),
        Some("X")
    );
    assert_eq!(component.input_cursors.get(&input_id).copied(), Some(1));
    assert_eq!(component.input_selection_anchor(input_id), None);

    // Ctrl+A + Backspace empties the input.
    key(&mut component, "a", ctrl);
    key(&mut component, "Backspace", none);
    assert_eq!(
        component.input_values.get(&input_id).map(String::as_str),
        Some("")
    );
    assert_eq!(component.input_cursors.get(&input_id).copied(), Some(0));
    assert_eq!(component.input_selection_anchor(input_id), None);
    assert_eq!(
        runtime_value(&component, "input_seen"),
        Some(serde_json::json!(""))
    );
}

#[test]
fn readonly_input_allows_caret_selection_but_ignores_deletion() {
    let (mut component, input_id) = focused_input_fixture("locked", true);
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };

    key(&mut component, "a", ctrl);
    assert_eq!(component.input_selection_anchor(input_id), Some(0));
    assert_eq!(component.input_cursors.get(&input_id).copied(), Some(6));

    key(&mut component, "Backspace", KeyModifiers::default());
    key(&mut component, "Delete", KeyModifiers::default());
    assert_eq!(
        component.input_values.get(&input_id).map(String::as_str),
        Some("locked")
    );
    assert_eq!(
        runtime_value(&component, "change_count"),
        Some(serde_json::json!(0))
    );
}

#[test]
fn slider_keyboard_supports_home_end_page_up_page_down_and_arrows() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
slider_seen = -1
release_seen = -1
function onSliderChange(value)
    slider_seen = value
end
function onSliderRelease(value)
    release_seen = value
end
</script>
"#,
    );
    let mut slider = event_node(
        "slider",
        "root/0",
        0.0,
        0.0,
        200.0,
        24.0,
        &[("change", "onSliderChange"), ("release", "onSliderRelease")],
    );
    slider.attributes.insert(Prop::Min, "0".into());
    slider.attributes.insert(Prop::Max, "100".into());
    slider.attributes.insert(Prop::Step, "2".into());
    slider.attributes.insert(Prop::Value, "50".into());
    component.last_tree = Some(root_with(vec![slider]));
    component.focused_key = Some("root/0".into());
    let none = KeyModifiers::default();

    // ArrowRight steps by `step` (2).
    key(&mut component, "ArrowRight", none);
    assert!((runtime_number(&component, "slider_seen") - 52.0).abs() < 0.001);
    assert!((runtime_number(&component, "release_seen") - 52.0).abs() < 0.001);

    // PageUp steps by large step: max(2 * 10, (100 - 0) * 0.1) = 20 -> 72.
    key(&mut component, "PageUp", none);
    assert!((runtime_number(&component, "slider_seen") - 72.0).abs() < 0.001);

    // PageDown steps down by large step (20) -> 52.
    key(&mut component, "PageDown", none);
    assert!((runtime_number(&component, "slider_seen") - 52.0).abs() < 0.001);

    // Home jumps to min (0).
    key(&mut component, "Home", none);
    assert!((runtime_number(&component, "slider_seen") - 0.0).abs() < 0.001);

    // End jumps to max (100).
    key(&mut component, "End", none);
    assert!((runtime_number(&component, "slider_seen") - 100.0).abs() < 0.001);
    assert!((runtime_number(&component, "release_seen") - 100.0).abs() < 0.001);
}

fn key_requests(
    component: &mut FrontendSurfaceComponent,
    key: &str,
    modifiers: KeyModifiers,
) -> Vec<CoreRequest> {
    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::KeyPressed {
                key: key.into(),
                modifiers,
            },
        )
        .unwrap()
}

fn clipboard_writes(requests: &[CoreRequest]) -> Vec<&str> {
    requests
        .iter()
        .filter_map(|request| match request {
            CoreRequest::WriteClipboard { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn ctrl_c_and_ctrl_x_copy_and_cut_an_input_selection() {
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };
    let (mut component, input_id) = focused_input_fixture("hello café world", false);
    component.input_cursors.insert(input_id, "hello café".len());
    component.set_input_selection_anchor(input_id, Some("hello ".len()));

    let copied = key_requests(&mut component, "c", ctrl);
    assert_eq!(clipboard_writes(&copied), ["café"]);
    assert_eq!(component.input_values[&input_id], "hello café world");
    assert_eq!(component.input_selection_anchor(input_id), Some("hello ".len()));

    let cut = key_requests(&mut component, "x", ctrl);
    assert_eq!(clipboard_writes(&cut), ["café"]);
    assert_eq!(component.input_values[&input_id], "hello  world");
    assert_eq!(component.input_cursors[&input_id], "hello ".len());
    assert_eq!(component.input_selection_anchor(input_id), None);
    assert_eq!(runtime_value(&component, "input_seen"), Some(serde_json::json!("hello  world")));

    // Nothing selected: nothing reaches the clipboard and the text stays.
    let nothing = key_requests(&mut component, "x", ctrl);
    assert!(clipboard_writes(&nothing).is_empty());
    assert_eq!(component.input_values[&input_id], "hello  world");
}

#[test]
fn ctrl_x_copies_from_a_readonly_input_without_changing_it() {
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };
    let (mut component, input_id) = focused_input_fixture("hello", true);
    component.set_input_selection_anchor(input_id, Some(0));
    let cut = key_requests(&mut component, "x", ctrl);
    assert_eq!(clipboard_writes(&cut), ["hello"]);
    assert_eq!(component.input_values[&input_id], "hello");
}

#[test]
fn a_masked_input_gives_its_text_to_neither_the_clipboard_nor_the_input_method() {
    let ctrl = KeyModifiers {
        ctrl: true,
        ..Default::default()
    };
    for (prop, value) in [(Prop::Type, "password"), (Prop::Masked, "true")] {
        let (mut component, input_id) = focused_input_fixture("hunter2", false);
        let mut tree = component.last_tree.take().unwrap();
        tree.children[0].attributes.insert(prop, value.into());
        component.last_tree = Some(tree);
        component.set_input_selection_anchor(input_id, Some(0));

        for shortcut in ["c", "x"] {
            let requests = key_requests(&mut component, shortcut, ctrl);
            assert!(clipboard_writes(&requests).is_empty(), "{value} Ctrl+{shortcut}");
        }
        assert_eq!(component.input_values[&input_id], "hunter2");

        let state = component.text_input_state().expect("a focused input reports state");
        assert!(state.masked, "{value}");
        assert_eq!(state.surrounding_text, "", "{value}");
        assert_eq!((state.cursor, state.anchor), (0, 0), "{value}");
    }
}

fn pointer(component: &mut FrontendSurfaceComponent, input: ComponentInput) {
    component
        .handle_input(&default_theme(), 240, 160, input)
        .unwrap();
}

fn press_at(component: &mut FrontendSurfaceComponent, x: f32) {
    pointer(
        component,
        ComponentInput::PointerButton {
            x,
            y: 12.0,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
}

fn release_at(component: &mut FrontendSurfaceComponent, x: f32) {
    pointer(
        component,
        ComponentInput::PointerButton {
            x,
            y: 12.0,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: false,
        },
    );
}

/// Caret positions reached by pressing at every pixel across the field.
fn carets_across(component: &mut FrontendSurfaceComponent, input_id: NodeId) -> Vec<usize> {
    let mut seen: Vec<usize> = Vec::new();
    for x in 0..160 {
        press_at(component, x as f32 + 0.5);
        release_at(component, x as f32 + 0.5);
        let cursor = component.input_cursors[&input_id];
        assert_eq!(component.input_selection_anchor(input_id), None, "x={x}");
        assert!(seen.last().is_none_or(|last| *last <= cursor), "x={x}: the caret moved back");
        if seen.last() != Some(&cursor) {
            seen.push(cursor);
        }
    }
    seen
}

#[test]
fn a_press_places_the_caret_and_a_drag_selects() {
    let value = "hello world";
    let (mut component, input_id) = focused_input_fixture(value, false);
    assert_eq!(
        carets_across(&mut component, input_id),
        (0..=value.len()).collect::<Vec<_>>(),
        "every caret stop of a value that fits is reachable"
    );

    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let clusters = format!("a{family}e\u{301}b");
    let (mut clustered, clustered_id) = focused_input_fixture(&clusters, false);
    let stops = mesh_core_interaction::caret_stops(&clusters);
    let seen = carets_across(&mut clustered, clustered_id);
    assert!(seen.iter().all(|cursor| stops.contains(cursor)), "{seen:?} leaves {stops:?}");
    assert_eq!((seen[0], seen[seen.len() - 1]), (0, clusters.len()));

    press_at(&mut component, 0.5);
    pointer(&mut component, ComponentInput::PointerMove { x: 159.0, y: 12.0 });
    assert_eq!(component.input_cursors[&input_id], value.len());
    assert_eq!(component.input_selection_anchor(input_id), Some(0));
    pointer(&mut component, ComponentInput::PointerMove { x: 0.5, y: 12.0 });
    assert_eq!(component.input_cursors[&input_id], 0);
    assert_eq!(component.input_selection_anchor(input_id), None);
    release_at(&mut component, 0.5);

    // Moving without a held press leaves the caret alone.
    pointer(&mut component, ComponentInput::PointerMove { x: 159.0, y: 12.0 });
    assert_eq!(component.input_cursors[&input_id], 0);
    assert_eq!(runtime_value(&component, "change_count"), Some(serde_json::json!(0)));
}

#[test]
fn a_press_in_a_scrolled_field_lands_where_the_text_is_painted() {
    let value = "W".repeat(60);
    let (mut component, input_id) = focused_input_fixture(&value, false);

    // Focused with the caret at the end, the field shows the end of its value.
    press_at(&mut component, 159.0);
    release_at(&mut component, 159.0);
    assert_eq!(component.input_cursors[&input_id], value.len());
    press_at(&mut component, 0.5);
    release_at(&mut component, 0.5);
    let first_visible = component.input_cursors[&input_id];
    assert!(
        first_visible > 0 && first_visible < value.len(),
        "the left edge of a scrolled field is not the start of its value: {first_visible}"
    );
}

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

use super::common::*;
use super::*;

#[test]
fn selection_input_contract_key_pressed_preserves_modifiers() {
    let input = component_key_pressed_input("C".into(), true, false, true);
    match input {
        ComponentInput::KeyPressed { key, modifiers } => {
            assert_eq!(key, "C");
            assert!(modifiers.ctrl);
            assert!(!modifiers.shift);
            assert!(modifiers.alt);
        }
        other => panic!("expected key press input, got {other:?}"),
    }
}

#[test]
fn selection_input_contract_key_released_preserves_modifiers() {
    let input = component_key_released_input(
        "Enter".into(),
        KeyModifiers {
            ctrl: true,
            shift: true,
            alt: false,
        },
    );
    match input {
        ComponentInput::KeyReleased { key, modifiers } => {
            assert_eq!(key, "Enter");
            assert!(modifiers.ctrl);
            assert!(modifiers.shift);
            assert!(!modifiers.alt);
        }
        other => panic!("expected key release input, got {other:?}"),
    }
}

#[test]
fn selection_input_contract_debug_shortcuts_remain_global() {
    assert!(matches!(
        shell_global_shortcut_request("d", true, true),
        Some(CoreRequest::ToggleDebugOverlay)
    ));
    assert!(shell_global_shortcut_request("Tab", true, false).is_none());
    assert!(matches!(
        shell_global_shortcut_request("c", true, true),
        Some(CoreRequest::ToggleDebugElementPicker)
    ));
}

#[test]
fn holding_a_shell_shortcut_acts_once() {
    use mesh_core_presentation::{KeyMods, WindowEvent, WindowKeyEvent};
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        open: false,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));
    shell.render_components().unwrap();
    let mods = KeyMods {
        ctrl: true,
        shift: true,
        alt: false,
    };
    let mut send = |event| {
        shell.presentation_engine.testing_push_event(WindowEvent::Key {
            surface_id: "@test/popover-host".into(),
            event,
        });
        shell.dispatch_wayland().unwrap();
        shell.debug.enabled
    };

    assert!(send(WindowKeyEvent::Pressed("d".into(), mods.clone())));
    assert!(send(WindowKeyEvent::Repeated("d".into(), mods.clone())));
    assert!(send(WindowKeyEvent::Repeated("d".into(), mods.clone())));
    assert!(!send(WindowKeyEvent::Pressed("d".into(), mods)));
}

#[test]
fn the_shell_switch_chord_requests_the_next_profile_from_any_surface() {
    assert!(matches!(
        shell_global_shortcut_request("p", true, true),
        Some(CoreRequest::SwitchProfile { profile_id }) if profile_id == "next"
    ));
    assert!(
        shell_global_shortcut_request_with(
            &mesh_core_config::KeyboardSettings::default(),
            "p",
            true,
            true,
            false,
            || None,
        )
        .is_none(),
        "with no other profile the chord does nothing"
    );
}

#[test]
fn keyboard_shortcuts_shell_global_shortcuts_still_win() {
    assert!(matches!(
        shell_global_shortcut_request("d", true, true),
        Some(CoreRequest::ToggleDebugOverlay)
    ));
    assert!(shell_global_shortcut_request("Tab", true, false).is_none());
}

#[test]
fn keyboard_regression_shell_global_shortcut_precedence_stays_global() {
    assert!(matches!(
        shell_global_shortcut_request("d", true, true),
        Some(CoreRequest::ToggleDebugOverlay)
    ));
    assert!(shell_global_shortcut_request("Tab", true, false).is_none());
    assert!(shell_global_shortcut_request("m", false, false).is_none());
}

#[test]
fn selection_clipboard_shell_request_writes_text() {
    let mut shell = Shell::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    shell.clipboard = Box::new(RecordingClipboard {
        writes: writes.clone(),
    });

    shell
        .apply_request(CoreRequest::WriteClipboard {
            text: "proof copy".into(),
        })
        .unwrap();

    assert_eq!(writes.lock().unwrap().as_slice(), ["proof copy"]);
}

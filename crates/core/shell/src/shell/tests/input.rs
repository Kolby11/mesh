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
fn sticky_keys_latch_a_shortcut_once_and_consume_its_printable_commit() {
    use mesh_core_presentation::{WindowEvent, WindowKeyEvent};
    use std::sync::atomic::Ordering;

    let mut shell = super::session_lock::test_shell("pw");
    let (component, seen) =
        super::session_lock::recording("@test/keys", mesh_core_wayland::SurfaceRole::Layer);
    let masked = component.masked.clone();
    masked.store(false, Ordering::SeqCst);
    shell.register_component(component);
    let chord = |shell: &mut Shell, change_focus| {
        let surface_id = || "@test/keys".into();
        let key = |event| WindowEvent::Key {
            surface_id: surface_id(),
            event,
        };
        let press = |name: &str| key(WindowKeyEvent::Pressed(name.into(), Default::default()));
        let release = |name: &str| key(WindowKeyEvent::Released(name.into()));
        for event in [
            press("Control_L"),
            release("Control_L"),
            press("Shift_R"),
            release("Shift_R"),
        ] {
            shell.presentation_engine.testing_push_event(event);
        }
        if change_focus {
            shell.presentation_engine.testing_push_event(WindowEvent::KeyboardEnter {
                surface_id: surface_id(),
            });
        }
        let text = || WindowEvent::TextInput {
            surface_id: surface_id(),
            text: "d".into(),
        };
        for event in [
            press("d"),
            text(),
            key(WindowKeyEvent::Repeated("d".into(), Default::default())),
            text(),
            release("d"),
            press("d"),
            text(),
            release("d"),
        ] {
            shell.presentation_engine.testing_push_event(event);
        }
        shell.dispatch_wayland().unwrap();
        let d_count = seen.lock().unwrap().iter().filter(|key| *key == "d").count();
        seen.lock().unwrap().clear();
        d_count
    };

    assert_eq!(chord(&mut shell, false), 6, "off by default");
    assert!(!shell.debug.enabled);
    shell.settings.keyboard.sticky_keys = true;
    assert_eq!(chord(&mut shell, true), 6, "focus resets the latch");
    masked.store(true, Ordering::SeqCst);
    assert_eq!(chord(&mut shell, false), 6, "no latch in a masked field");
    assert!(!shell.debug.enabled);
    masked.store(false, Ordering::SeqCst);
    assert_eq!(chord(&mut shell, false), 2, "only the final plain d reaches the field");
    assert!(shell.debug.enabled);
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

use super::*;
use crate::component::tests::interaction::primitives::{host, input, key_for};

const PANEL: &str = r#"
<box ref="panel" class="panel" light-dismiss={expanded} ondismiss={dismissed}>
  <button ref="inside" class="item" onclick={toggle}>Inside</button>
</box>
<button ref="away" class="item" onclick={away}>Away</button>
"#;
const SCRIPT: &str = r#"
expanded = false
keep = false
dismissals = 0
clicks = 0
reason = ""
function toggle() expanded = not expanded end
function away() clicks += 1 end
function dismissed(event)
    dismissals += 1
    reason = event.reason
    if not keep then expanded = false end
end
"#;

fn press(component: &mut FrontendSurfaceComponent, reference: &str) {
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

fn script(component: &FrontendSurfaceComponent, name: &str) -> serde_json::Value {
    component
        .runtimes
        .lock()
        .unwrap()
        .values()
        .find_map(|runtime| runtime.script_ctx.state().get(name))
        .unwrap()
}

fn count(component: &FrontendSurfaceComponent, name: &str) -> f64 {
    script(component, name).as_f64().unwrap()
}

#[test]
fn a_press_outside_the_element_fires_dismiss_only_while_enabled() {
    let mut component = host(PANEL, SCRIPT);
    press(&mut component, "away");
    assert_eq!(count(&component, "dismissals"), 0.0);
    assert!(!component.awaits_outside_interaction());

    press(&mut component, "inside");
    assert_eq!(script(&component, "expanded"), true);
    assert!(component.awaits_outside_interaction());
    assert_eq!(count(&component, "dismissals"), 0.0);

    press(&mut component, "away");
    assert_eq!(script(&component, "expanded"), false);
    assert_eq!(script(&component, "reason"), "outside");
    assert_eq!(
        count(&component, "clicks"),
        2.0,
        "the press still reaches what it landed on"
    );
    assert!(!component.awaits_outside_interaction());
}

/// Hyprland hands a press beyond the surface to it, then clears the grab.
#[test]
fn one_press_reported_twice_fires_dismiss_once() {
    let mut component = host(PANEL, &SCRIPT.replace("keep = false", "keep = true"));
    press(&mut component, "inside");
    press(&mut component, "away");
    component.interacted_outside_shell(false).unwrap();
    assert_eq!(count(&component, "dismissals"), 1.0);

    component.pointer_pressed_on_other_surface().unwrap();
    assert_eq!(count(&component, "dismissals"), 2.0, "a new press asks again");
}

#[test]
fn keyboard_focus_leaving_the_shell_reports_its_own_reason() {
    let mut component = host(PANEL, SCRIPT);
    press(&mut component, "inside");
    component.interacted_outside_shell(true).unwrap();
    assert_eq!(script(&component, "reason"), "focus");
    assert_eq!(script(&component, "expanded"), false);
}

#[test]
fn a_press_in_a_popover_counts_as_inside_the_element_that_declares_it() {
    let popover = |reference: &str| {
        format!(
            r#"<popover ref="{reference}" class="panel" open="true" anchor-ref="inside">
  <button class="item">Choice</button>
</popover>"#
        )
    };
    let contents = format!(
        "{}{}",
        PANEL.replace("</box>", &format!("{}</box>", popover("own"))),
        popover("other")
    );
    let mut component = host(&contents, SCRIPT);
    press(&mut component, "inside");
    assert!(component.awaits_outside_interaction());

    for (reference, dismissals) in [("own", 0.0), ("other", 1.0)] {
        let key = key_for(&component, reference);
        for event in [
            ComponentInput::PointerMove { x: 10.0, y: 10.0 },
            ComponentInput::PointerButton {
                x: 10.0,
                y: 10.0,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed: true,
            },
        ] {
            component
                .handle_child_surface_input(&key, &default_theme(), 400, 400, (0.0, 0.0), event)
                .unwrap();
        }
        assert_eq!(count(&component, "dismissals"), dismissals, "{reference}");
    }
}

/// `pointerdown` reaches only the innermost target; `presswithin` reaches every
/// element around the press, whichever control or popover takes it.
#[test]
fn a_press_on_a_control_or_popover_inside_fires_presswithin() {
    let mut component = host(
        r#"
<box onpresswithin={pressedOuter}>
  <box ref="panel" class="panel" onpresswithin={pressedInner}>
    <button ref="inside" class="item" onclick={toggle}>Inside</button>
    <popover ref="own" class="panel" open="true" anchor-ref="inside">
      <button class="item">Choice</button>
    </popover>
  </box>
  <button ref="away" class="item" onclick={away}>Away</button>
</box>
"#,
        &format!(
            "{SCRIPT}\ninner = 0\nouter = 0\n\
             function pressedInner() inner += 1 end\nfunction pressedOuter() outer += 1 end\n"
        ),
    );
    let counts = |component: &_| (count(component, "inner"), count(component, "outer"));
    press(&mut component, "inside");
    assert_eq!(counts(&component), (1.0, 1.0));
    assert_eq!(script(&component, "expanded"), true, "the control still acts");
    press(&mut component, "away");
    assert_eq!(counts(&component), (1.0, 2.0));

    let key = key_for(&component, "own");
    component
        .handle_child_surface_input(
            &key,
            &default_theme(),
            400,
            400,
            (0.0, 0.0),
            ComponentInput::PointerButton {
                x: 10.0,
                y: 10.0,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed: true,
            },
        )
        .unwrap();
    assert_eq!(counts(&component), (2.0, 3.0));
}

use super::reflow::component_with_embedded_popover;
use super::*;
use mesh_core_elements::HOVER_INTENT_CLOSE_DELAY;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 30;

fn host(popover_src: &str) -> FrontendSurfaceComponent {
    component_with_embedded_popover(
        r#"
<template>
    <row class="bar">
        <button class="away" aria-label="Elsewhere" />
        <box class="spacer" />
        <button class="trigger" ref="trigger" title="Trigger tip" aria-label="Trigger">
            <EdgePopover />
        </button>
    </row>
</template>
<script lang="luau">
local EdgePopover = require("@mesh/test-popover")
</script>
<style>
.bar { width: 200px; height: 30px; }
.away { width: 24px; height: 24px; flex-shrink: 0; }
.spacer { flex-grow: 1; }
.trigger { width: 24px; height: 24px; flex-shrink: 0; }
.trigger:expanded { border-width: 3px; }
</style>
"#,
        popover_src,
    )
}

fn disclosure_popover(open_on: &str) -> String {
    format!(
        r#"
<template>
    <popover open={{open}} class="shell" anchor-ref="trigger" open-on="{open_on}"
        onopenchange={{onOpenChange}} aria-label="Panel">
        <column class="panel">
            <button class="inner" aria-label="Inner" />
            <slider class="level" min="0" max="100" value="{{level}}" />
        </column>
    </popover>
</template>
<script lang="luau">
open = false
level = 50
last_reason = ""
function onOpenChange(event)
    last_reason = event.reason
end
</script>
<style>
.shell {{ width: fit; height: fit; }}
.panel {{ width: 80px; height: 120px; }}
.inner {{ width: 40px; height: 20px; }}
.level {{ width: 20px; height: 80px; }}
</style>
"#
    )
}

fn repaint(component: &mut FrontendSurfaceComponent) {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(WIDTH, HEIGHT),
            &mut buffer,
            1.0,
        )
        .unwrap();
}

fn input(component: &mut FrontendSurfaceComponent, input: ComponentInput) -> Vec<CoreRequest> {
    let requests = component
        .handle_input(&default_theme(), WIDTH, HEIGHT, input)
        .unwrap();
    repaint(component);
    requests
}

fn popup_input(component: &mut FrontendSurfaceComponent, input: ComponentInput) {
    let key = popover_key(component);
    component
        .handle_child_surface_input(&key, &default_theme(), WIDTH, HEIGHT, (0.0, 0.0), input)
        .unwrap();
    repaint(component);
}

fn tree(component: &FrontendSurfaceComponent) -> &WidgetNode {
    component.last_tree.as_ref().expect("rendered tree")
}

fn popover_key(component: &FrontendSurfaceComponent) -> String {
    first_node_by_class(tree(component), "shell")
        .and_then(WidgetNode::mesh_key)
        .expect("popover key")
        .to_owned()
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

/// Popup-local center of a node inside the promoted popover subtree.
fn popup_center_of(component: &FrontendSurfaceComponent, class: &str) -> (f32, f32) {
    let popover = first_node_by_class(tree(component), "shell").expect("popover");
    let node = first_node_by_class(popover, class).expect("popup node");
    (
        node.layout.x - popover.layout.x + node.layout.width / 2.0,
        node.layout.y - popover.layout.y + node.layout.height / 2.0,
    )
}

fn hover(component: &mut FrontendSurfaceComponent, class: &str) -> Vec<CoreRequest> {
    let (x, y) = center_of(component, class);
    input(component, ComponentInput::PointerMove { x, y })
}

fn script_value(component: &FrontendSurfaceComponent, name: &str) -> Option<serde_json::Value> {
    component
        .runtimes
        .lock()
        .unwrap()
        .values()
        .find_map(|runtime| runtime.script_ctx.state().get(name))
}

fn is_open(component: &FrontendSurfaceComponent) -> bool {
    component.child_surface_requests().len() == 1
}

const RESIZABLE: &str = r#"
<template>
    <popover class="shell" anchor-ref="trigger" open-on="click" open={open}
        gravity="top" anchor="top" aria-label="Panel">
        <column class="panel" class:short={short}>
            <button class="inner" aria-label="Resize" onclick={flip} />
        </column>
    </popover>
</template>
<script lang="luau">
open = false
short = false
click_width = 0
function flip(event)
    click_width = event.current.bounds.width
    short = not short
end
</script>
<style>
.shell { width: fit; height: fit; transition: height 300ms linear; }
.panel { width: 80px; height: 120px; }
.short { height: 60px; }
.inner { width: 40px; height: 20px; }
</style>
"#;

fn keyboard_open(component: &mut FrontendSurfaceComponent) {
    component.focused_key = Some(class_key(component, "trigger"));
    input(
        component,
        ComponentInput::KeyPressed {
            key: "Enter".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    repaint(component);
    assert!(is_open(component));
}

fn click_inner(component: &mut FrontendSurfaceComponent) {
    let key = class_key(component, "inner");
    component
        .apply_keyed_element_action(&key, "click", serde_json::json!([]))
        .expect("popup button")
        .unwrap();
    repaint(component);
}

#[test]
fn upward_popup_height_stays_pinned_during_shrink_and_retarget() {
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = host(RESIZABLE);
    keyboard_open(&mut component);
    clock.advance(Duration::from_secs(1));
    repaint(&mut component);
    let pinned_height = |component: &FrontendSurfaceComponent, expected: f32| {
        let popup = first_node_by_class(tree(component), "shell").unwrap();
        let layout = popup.layout;
        let painted = popup.paint_layout();
        assert_eq!(layout.height, expected);
        assert!(
            (painted.y + painted.height - layout.y - layout.height).abs() < 1.0,
            "popup bottom must stay at the trigger: {painted:?}, {layout:?}"
        );
        painted.height
    };
    assert_eq!(pinned_height(&component, 120.0), 120.0);
    click_inner(&mut component);
    assert!(pinned_height(&component, 60.0) > 60.0);
    clock.advance(Duration::from_millis(80));
    repaint(&mut component);
    let mid = pinned_height(&component, 60.0);
    assert!(mid > 60.0 && mid < 120.0);
    click_inner(&mut component);
    assert!((pinned_height(&component, 120.0) - mid).abs() < 1.0);
    clock.advance(Duration::from_secs(1));
    repaint(&mut component);
    assert_eq!(pinned_height(&component, 120.0), 120.0);
}

#[test]
fn clipped_zero_size_owner_allows_popup_focus_and_script_click() {
    let mut component = component_with_embedded_popover(
        r#"
<template>
    <row class="bar">
        <button class="trigger" ref="trigger" aria-label="Trigger" />
        <box class="slot"><EdgePopover /></box>
    </row>
</template>
<script lang="luau">
local EdgePopover = require("@mesh/test-popover")
</script>
<style>
.bar { width: 200px; height: 30px; }
.trigger { width: 24px; height: 24px; }
.slot { width: 0px; height: 0px; overflow: hidden; }
</style>
"#,
        RESIZABLE,
    );
    keyboard_open(&mut component);
    let inner = class_key(&component, "inner");
    assert_eq!(component.focused_key.as_ref(), Some(&inner));
    click_inner(&mut component);
    assert_eq!(script_value(&component, "short"), Some(serde_json::json!(true)));
    assert_eq!(
        script_value(&component, "click_width").and_then(|width| width.as_f64()),
        Some(40.0)
    );
}

fn last_reason(component: &FrontendSurfaceComponent) -> String {
    script_value(component, "last_reason")
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn expire_hover_intent(component: &mut FrontendSurfaceComponent) {
    let tree = component.last_tree.take().expect("tree");
    let due = Instant::now() + HOVER_INTENT_CLOSE_DELAY + Duration::from_millis(1);
    let result = component.run_due_disclosures(&tree, due);
    component.last_tree = Some(tree);
    result.unwrap();
    repaint(component);
}

#[test]
fn hover_trigger_writes_open_binding_and_reports_the_reason() {
    let mut component = host(&disclosure_popover("hover"));
    assert!(!is_open(&component));

    hover(&mut component, "trigger");

    assert!(
        is_open(&component),
        "entering the trigger opens the popover"
    );
    assert_eq!(
        script_value(&component, "open"),
        Some(serde_json::json!(true))
    );
    assert_eq!(last_reason(&component), "hover");
}

#[test]
fn leaving_trigger_closes_only_after_hover_intent_expires() {
    let mut component = host(&disclosure_popover("hover"));
    hover(&mut component, "trigger");

    hover(&mut component, "spacer");
    assert!(is_open(&component), "the close waits for hover intent");
    let deadline = component
        .disclosures
        .next_deadline()
        .expect("close scheduled");
    assert!(deadline > Instant::now() + HOVER_INTENT_CLOSE_DELAY / 2);

    expire_hover_intent(&mut component);
    assert!(!is_open(&component));
    assert_eq!(last_reason(&component), "leave");
}

#[test]
fn crossing_into_the_popup_cancels_the_pending_close() {
    let mut component = host(&disclosure_popover("hover"));
    hover(&mut component, "trigger");
    input(&mut component, ComponentInput::PointerLeave);
    assert!(component.disclosures.next_deadline().is_some());

    let (x, y) = popup_center_of(&component, "panel");
    popup_input(&mut component, ComponentInput::PointerMove { x, y });

    assert_eq!(component.disclosures.next_deadline(), None);
    expire_hover_intent(&mut component);
    assert!(is_open(&component), "the pointer is over the popup");
}

#[test]
fn a_drag_started_in_the_popup_holds_it_open_until_release() {
    let mut component = host(&disclosure_popover("hover"));
    hover(&mut component, "trigger");
    input(&mut component, ComponentInput::PointerLeave);
    let (x, y) = popup_center_of(&component, "level");
    popup_input(&mut component, ComponentInput::PointerMove { x, y });
    popup_input(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );

    popup_input(&mut component, ComponentInput::PointerLeave);
    assert_eq!(
        component.disclosures.next_deadline(),
        None,
        "a captured drag keeps the popover open"
    );

    popup_input(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y: y + 200.0,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: false,
        },
    );
    assert!(component.disclosures.next_deadline().is_some());
    expire_hover_intent(&mut component);
    assert!(!is_open(&component));
}

#[test]
fn escape_inside_the_popup_closes_it_and_returns_focus_to_the_trigger() {
    let mut component = host(&disclosure_popover("hover"));
    hover(&mut component, "trigger");
    let inner = class_key(&component, "inner");
    component.focused_key = Some(inner);

    input(
        &mut component,
        ComponentInput::KeyPressed {
            key: "Escape".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    repaint(&mut component);

    assert!(!is_open(&component));
    assert_eq!(last_reason(&component), "escape");
    assert_eq!(
        component.focused_key.as_deref(),
        Some(class_key(&component, "trigger").as_str())
    );
}

/// Several hosts, because the disclosures live in a hash map whose order
/// differs between them.
#[test]
fn escape_closes_nested_popovers_from_the_inside_out() {
    const NESTED: &str = r#"
<template>
    <popover open={open} class="shell" anchor-ref="trigger" open-on="click" aria-label="Panel">
        <column class="panel">
            <button class="inner" ref="inner" aria-label="Inner">
                <popover open={more} class="nested" anchor-ref="inner" open-on="click" aria-label="More">
                    <button class="deep" aria-label="Deep" />
                </popover>
            </button>
        </column>
    </popover>
</template>
<script lang="luau">
open = false
more = false
</script>
<style>
.shell { width: fit; height: fit; }
.panel { width: 80px; height: 120px; }
.inner { width: 40px; height: 20px; }
.nested { width: fit; height: fit; }
.deep { width: 40px; height: 20px; }
</style>
"#;
    let press = |component: &mut FrontendSurfaceComponent, key: &str| {
        input(
            component,
            ComponentInput::KeyPressed {
                key: key.into(),
                modifiers: KeyModifiers::default(),
            },
        );
        repaint(component);
    };
    let open_popups =
        |component: &FrontendSurfaceComponent| component.child_surface_requests().len();
    for _ in 0..8 {
        let mut component = host(NESTED);
        component.focused_key = Some(class_key(&component, "trigger"));
        press(&mut component, "Enter");
        press(&mut component, "Enter");
        assert_eq!(open_popups(&component), 2);

        press(&mut component, "Escape");
        assert_eq!(open_popups(&component), 1);
        assert_eq!(
            component.focused_key.as_deref(),
            Some(class_key(&component, "inner").as_str())
        );

        press(&mut component, "Escape");
        assert_eq!(open_popups(&component), 0);
    }
}

/// Assistive technology and automation have no pointer to hover and no key to
/// press; the trigger itself still opens and closes its popover.
#[test]
fn element_actions_open_and_close_a_managed_popover() {
    for open_on in ["click", "hover"] {
        let mut component = host(&disclosure_popover(open_on));
        let act = |component: &mut FrontendSurfaceComponent, action: &str| {
            let trigger = class_key(component, "trigger");
            component
                .apply_keyed_element_action(&trigger, action, serde_json::json!([]))
                .expect("the trigger is in the tree")
                .unwrap();
            repaint(component);
        };

        act(&mut component, "click");
        assert!(is_open(&component), "{open_on}");
        act(&mut component, "click");
        assert!(!is_open(&component), "{open_on}");

        act(&mut component, "expand");
        assert!(is_open(&component), "{open_on}");
        act(&mut component, "collapse");
        assert!(!is_open(&component), "{open_on}");
    }
}

/// One keystroke opens the popup; its release must not press the control that
/// got the focus, which in a power menu may suspend the machine.
#[test]
fn releasing_the_key_that_opened_a_popup_does_not_press_its_first_button() {
    const MENU: &str = r#"
<template>
    <popover open={open} class="shell" anchor-ref="trigger" open-on="click" aria-label="Power">
        <column class="panel">
            <button class="suspend" class:pressed={presses > 0} onclick={onSuspend} aria-label="Suspend" />
        </column>
    </popover>
</template>
<script lang="luau">
open = false
presses = 0
function onSuspend() presses += 1 end
</script>
<style>
.shell { width: fit; height: fit; }
.panel { width: 80px; height: 40px; }
.suspend { width: 40px; height: 20px; }
</style>
"#;
    for key in ["Enter", "Space"] {
        let mut component = host(MENU);
        component.focused_key = Some(class_key(&component, "trigger"));
        let stroke = |component: &mut FrontendSurfaceComponent| {
            for input_event in [
                ComponentInput::KeyPressed {
                    key: key.into(),
                    modifiers: KeyModifiers::default(),
                },
                ComponentInput::KeyReleased {
                    key: key.into(),
                    modifiers: KeyModifiers::default(),
                },
            ] {
                input(component, input_event);
                repaint(component);
            }
        };
        stroke(&mut component);
        assert!(is_open(&component), "{key}");
        assert_eq!(
            component.focused_key.as_deref(),
            Some(class_key(&component, "suspend").as_str())
        );
        assert!(
            first_node_by_class(tree(&component), "pressed").is_none(),
            "{key}"
        );

        stroke(&mut component);
        assert!(
            first_node_by_class(tree(&component), "pressed").is_some(),
            "{key}"
        );
    }
}

#[test]
fn a_step_that_replaces_the_focused_button_keeps_the_keyboard_in_the_popup() {
    const STEPS: &str = r#"
<template>
    <popover open={open} class="shell" anchor-ref="trigger" open-on="click" aria-label="Power">
        <column class="panel">
            {#if asking}
                <button class="cancel" aria-label="Cancel" />
            {:else}
                <button class="ask" onclick={onAsk} aria-label="Restart" />
            {/if}
        </column>
    </popover>
</template>
<script lang="luau">
open = false
asking = false
function onAsk() asking = true end
</script>
<style>
.shell { width: fit; height: fit; }
.panel { width: 80px; height: 120px; }
.ask { width: 40px; height: 20px; }
.cancel { width: 40px; height: 20px; }
</style>
"#;
    let mut component = host(STEPS);
    component.focused_key = Some(class_key(&component, "trigger"));
    for _ in 0..2 {
        input(
            &mut component,
            ComponentInput::KeyPressed {
                key: "Enter".into(),
                modifiers: KeyModifiers::default(),
            },
        );
        repaint(&mut component);
    }

    let cancel = class_key(&component, "cancel");
    assert_eq!(component.focused_key.as_deref(), Some(cancel.as_str()));
    assert_eq!(
        component.focus_visible_key.as_deref(),
        Some(cancel.as_str())
    );
}

/// The label of a button that is focused as its popup opens follows the
/// button's `:focus-visible` colour, like a button focused later.
#[test]
fn a_button_focused_by_opening_passes_its_focus_color_to_its_label() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    const DIALOG: &str = r##"
<template>
    <popover open={open} class="shell" anchor-ref="trigger" open-on="click" aria-label="Quit">
        <column class="panel">
            <button class="first"><text class="label first-label">Suspend</text></button>
            <button class="second"><text class="label second-label">Cancel</text></button>
        </column>
    </popover>
</template>
<script lang="luau">
open = false
</script>
<style>
.shell { width: fit; height: fit; }
.panel { width: 120px; height: 120px; }
.first, .second { width: 100px; height: 20px; background: #00aaaa; color: #000000; transition: none; }
.label { color: inherit; transition: color 40ms linear; }
.first:focus-visible, .second:focus-visible { background: #000000; color: #ffffff; }
</style>
"##;
    let settle = |component: &mut FrontendSurfaceComponent| {
        for _ in 0..3 {
            mesh_core_scripting::clock::sleep(Duration::from_millis(30));
            component.tick().unwrap();
            repaint(component);
        }
    };
    // The entering frame can fall before, at or after the start of the
    // label's own colour transition.
    for frames_before_entering in 0..4 {
        let mut component = host(DIALOG);
        component.focused_key = Some(class_key(&component, "trigger"));
        let press = |component: &mut FrontendSurfaceComponent, key: &str| {
            component
                .handle_input(
                    &default_theme(),
                    WIDTH,
                    HEIGHT,
                    ComponentInput::KeyPressed {
                        key: key.into(),
                        modifiers: KeyModifiers::default(),
                    },
                )
                .unwrap();
        };
        let assert_focused = |component: &FrontendSurfaceComponent, class: &str| {
            let button = first_node_by_class(tree(component), class).unwrap();
            let ink = button.computed_style.color;
            assert_eq!((ink.r, ink.g, ink.b), (255, 255, 255), "{class}");
            assert_eq!(
                button.children[0].computed_style.color, ink,
                "{class}, entering after {frames_before_entering} frames"
            );
        };

        press(&mut component, "Enter");
        for _ in 0..frames_before_entering {
            repaint(&mut component);
        }
        let popup = popover_key(&component);
        component.set_entering_child_keys_from_slice(&[popup.as_str()]);
        repaint(&mut component);
        component.set_entering_child_keys_from_slice(&[]);
        settle(&mut component);
        assert_eq!(
            component.focused_key.as_deref(),
            Some(class_key(&component, "first").as_str())
        );
        assert_focused(&component, "first");

        press(&mut component, "Tab");
        settle(&mut component);
        assert_focused(&component, "second");
    }
}

#[test]
fn trigger_keyboard_activation_opens_and_focuses_the_popup() {
    let mut component = host(&disclosure_popover("hover"));
    let trigger = class_key(&component, "trigger");
    component.focused_key = Some(trigger);

    input(
        &mut component,
        ComponentInput::KeyPressed {
            key: "Enter".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    repaint(&mut component);

    assert!(is_open(&component));
    assert_eq!(last_reason(&component), "keyboard");
    assert_eq!(
        component.focused_key.as_deref(),
        Some(class_key(&component, "inner").as_str()),
        "focus moves to the first control in the popup"
    );
}

#[test]
fn click_mode_toggles_on_the_trigger_and_closes_on_an_outside_press() {
    let mut component = host(&disclosure_popover("click"));
    let press = |component: &mut FrontendSurfaceComponent, class: &str| {
        let (x, y) = center_of(component, class);
        input(component, ComponentInput::PointerMove { x, y });
        for pressed in [true, false] {
            input(
                component,
                ComponentInput::PointerButton {
                    x,
                    y,
                    button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                    pressed,
                },
            );
        }
    };

    hover(&mut component, "trigger");
    assert!(!is_open(&component), "click mode ignores hover");

    press(&mut component, "trigger");
    assert!(is_open(&component));
    assert_eq!(last_reason(&component), "trigger");

    press(&mut component, "away");
    assert!(!is_open(&component));
    assert_eq!(last_reason(&component), "outside");
}

fn press_escape(component: &mut FrontendSurfaceComponent) {
    input(
        component,
        ComponentInput::KeyPressed {
            key: "Escape".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    repaint(component);
}

#[test]
fn escape_from_a_clicked_popover_returns_focus_to_the_trigger_without_a_ring() {
    let mut component = host(&disclosure_popover("click"));
    hover(&mut component, "trigger");
    let trigger_center = center_of(&component, "trigger");
    click_at(&mut component, trigger_center);
    repaint(&mut component);
    assert!(is_open(&component));
    assert_eq!(
        component.focused_key.as_deref(),
        Some(class_key(&component, "inner").as_str())
    );

    press_escape(&mut component);

    assert!(!is_open(&component));
    let trigger = class_key(&component, "trigger");
    assert_eq!(component.focused_key.as_deref(), Some(trigger.as_str()));
    assert_eq!(
        component.focus_visible_key, None,
        "a popover the pointer opened returns focus without the ring"
    );
}

#[test]
fn escape_from_a_keyboard_opened_popover_restores_the_ring_on_the_trigger() {
    let mut component = host(&disclosure_popover("click"));
    let trigger = class_key(&component, "trigger");
    component.focused_key = Some(trigger.clone());
    input(
        &mut component,
        ComponentInput::KeyPressed {
            key: "Enter".into(),
            modifiers: KeyModifiers::default(),
        },
    );
    repaint(&mut component);
    assert!(is_open(&component));

    press_escape(&mut component);

    assert!(!is_open(&component));
    assert_eq!(component.focused_key.as_deref(), Some(trigger.as_str()));
    assert_eq!(
        component.focus_visible_key.as_deref(),
        Some(trigger.as_str())
    );
}

#[test]
fn a_press_on_another_surface_closes_an_open_popover_as_outside() {
    let mut component = host(&disclosure_popover("click"));
    hover(&mut component, "trigger");
    let trigger_center = center_of(&component, "trigger");
    click_at(&mut component, trigger_center);
    assert!(is_open(&component));

    component.pointer_pressed_on_other_surface().unwrap();
    repaint(&mut component);

    assert!(!is_open(&component));
    assert_eq!(last_reason(&component), "outside");
}

fn click_at(component: &mut FrontendSurfaceComponent, (x, y): (f32, f32)) {
    for pressed in [true, false] {
        input(
            component,
            ComponentInput::PointerButton {
                x,
                y,
                button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
                pressed,
            },
        );
    }
}

/// A compositor can deliver a press without a preceding motion, e.g. after a
/// popup grab ends with the pointer resting on the trigger.
#[test]
fn a_trigger_press_without_prior_motion_still_toggles() {
    let mut component = host(&disclosure_popover("click"));
    let trigger = center_of(&component, "trigger");
    hover(&mut component, "trigger");
    input(&mut component, ComponentInput::PointerLeave);

    click_at(&mut component, trigger);
    assert!(is_open(&component));
    assert_eq!(last_reason(&component), "trigger");
}

/// The popup and its parent share one hover path; a late leave from the
/// popup must not erase the hover the parent surface reported since.
#[test]
fn a_popup_leave_keeps_the_parent_hover_path() {
    let mut component = host(&disclosure_popover("click"));
    let trigger = center_of(&component, "trigger");
    hover(&mut component, "trigger");
    click_at(&mut component, trigger);
    assert!(is_open(&component));

    let inner = popup_center_of(&component, "inner");
    popup_input(
        &mut component,
        ComponentInput::PointerMove {
            x: inner.0,
            y: inner.1,
        },
    );
    hover(&mut component, "trigger");
    popup_input(&mut component, ComponentInput::PointerLeave);
    let trigger_key = class_key(&component, "trigger");
    assert!(
        component.hovered_event_path.contains(&trigger_key),
        "{:?}",
        component.hovered_event_path
    );
}

#[test]
fn a_compositor_dismissal_closes_the_disclosure() {
    let mut component = host(&disclosure_popover("click"));
    let trigger = center_of(&component, "trigger");
    hover(&mut component, "trigger");
    click_at(&mut component, trigger);
    let node_key = component.child_surface_requests()[0].node_key.clone();

    component.child_surface_dismissed(&node_key).unwrap();
    repaint(&mut component);
    assert!(!is_open(&component));
    assert_eq!(
        script_value(&component, "open"),
        Some(serde_json::json!(false))
    );
    assert_eq!(last_reason(&component), "dismiss");

    click_at(&mut component, trigger);
    assert!(is_open(&component), "the next trigger press reopens it");
}

#[test]
fn an_open_popover_expands_its_trigger_and_hides_its_tooltip() {
    let mut component = host(&disclosure_popover("hover"));
    let trigger = first_node_by_class(tree(&component), "trigger").expect("trigger");
    let closed_border = trigger.computed_style.border_width;
    let expanded = |component: &FrontendSurfaceComponent| {
        let tree = tree(component);
        let trigger = first_node_by_class(tree, "trigger").expect("trigger");
        mesh_core_elements::AccessibilityTree::publish(tree)
            .nodes
            .into_iter()
            .find(|node| node.id == trigger.id)
            .expect("trigger semantics")
            .info
            .state
            .expanded
    };
    assert_eq!(expanded(&component), Some(false));

    hover(&mut component, "trigger");

    let trigger = first_node_by_class(tree(&component), "trigger").expect("trigger");
    assert!(
        trigger.state.contains(NodeState::EXPANDED),
        "trigger matches :expanded"
    );
    assert_ne!(trigger.computed_style.border_width, closed_border);
    assert_eq!(
        component.hovered_tooltip, None,
        "the open popover hides the tip"
    );
    assert_eq!(expanded(&component), Some(true));

    hover(&mut component, "spacer");
    expire_hover_intent(&mut component);
    let trigger = first_node_by_class(tree(&component), "trigger").expect("trigger");
    assert!(!trigger.state.contains(NodeState::EXPANDED));
    assert_eq!(trigger.computed_style.border_width, closed_border);
    assert_eq!(expanded(&component), Some(false));
}

#[test]
fn a_script_write_to_open_is_observed_without_a_second_copy() {
    let mut component = host(&disclosure_popover("hover"));
    hover(&mut component, "trigger");
    assert!(is_open(&component));

    let popover_instance = component
        .runtimes
        .lock()
        .unwrap()
        .iter()
        .find(|(_, runtime)| runtime.script_ctx.state().get("last_reason").is_some())
        .map(|(key, _)| key.to_string())
        .expect("popover instance");
    component
        .run_script_call(Some(&popover_instance), "test", |script_ctx| {
            script_ctx
                .assign_global("open", &serde_json::json!(false))
                .map(|()| Vec::new())
        })
        .unwrap();
    repaint(&mut component);

    assert!(!is_open(&component));
    repaint(&mut component);
    assert!(
        !first_node_by_class(tree(&component), "trigger")
            .expect("trigger")
            .state
            .contains(NodeState::EXPANDED),
        "the trigger follows a script close"
    );
}

#[test]
fn an_inline_popover_leaves_the_flow_and_follows_its_open_binding() {
    let mut component = test_frontend_component(
        r#"
<template>
    <row class="bar">
        <button class="trigger" ref="trigger" aria-label="Trigger" onclick={toggle} />
        <popover open={open} class="shell" anchor-ref="trigger" aria-label="Panel">
            <column class="panel"><button class="inner" aria-label="Inner" /></column>
        </popover>
        <button class="after" aria-label="After" />
    </row>
</template>
<script lang="luau">
open = false
function toggle() open = not open end
</script>
<style>
.bar { width: 200px; height: 30px; gap: 4px; }
.trigger { width: 24px; height: 24px; flex-shrink: 0; }
.after { width: 24px; height: 24px; flex-shrink: 0; }
.panel { width: 80px; height: 120px; }
.inner { width: 40px; height: 20px; }
</style>
"#,
    );
    repaint(&mut component);
    let after_x = |component: &FrontendSurfaceComponent| {
        first_node_by_class(tree(component), "after")
            .expect("after")
            .layout
            .x
    };
    let flow_x = after_x(&component);
    assert_eq!(flow_x, 28.0, "the popover takes no space in the row");
    assert!(!is_open(&component));
    let popover = popover_key(&component);
    assert!(
        mesh_core_interaction::find_node_path_at(tree(&component), 60.0, 15.0)
            .is_none_or(|path| !path.contains(&popover)),
        "the popover is not a parent hit target"
    );

    let (x, y) = center_of(&component, "trigger");
    click_at(&mut component, (x, y));
    assert!(is_open(&component), "a script write opens the popup");
    assert_eq!(after_x(&component), flow_x, "opening does not relayout the row");
    let popup = &component.child_surface_requests()[0];
    assert_eq!(popup.content_size, (80, 120), "the popup keeps its content size");

    click_at(&mut component, (x, y));
    assert!(!is_open(&component), "a script write closes the popup");
}

#[test]
fn leaving_a_surface_clears_visible_and_pending_tooltips() {
    let mut bar = host(&disclosure_popover("click"));
    for visible in [false, true] {
        hover(&mut bar, "trigger");
        assert!(bar.hovered_tooltip.is_some());
        bar.tooltip_visible = visible;
        input(&mut bar, ComponentInput::PointerLeave);
        assert!(bar.hovered_key.is_none());
        assert!(bar.hovered_path.is_empty());
        assert!(!bar.tooltip_visible);
        assert!(bar.hovered_tooltip.is_none());
        assert!(bar.hover_start.is_none());
    }
}

#[test]
fn pressing_a_tooltip_owner_dismisses_its_tooltip() {
    let mut component = test_frontend_component(
        r#"
<template>
    <row class="bar">
        <button class="tipped" title="Open settings" aria-label="Settings" />
        <box class="spacer" />
    </row>
</template>
<style>
.bar { width: 200px; height: 30px; }
.tipped { width: 24px; height: 24px; flex-shrink: 0; }
.spacer { flex-grow: 1; }
</style>
"#,
    );
    component.visible = true;
    repaint(&mut component);
    hover(&mut component, "tipped");
    assert!(component.hovered_tooltip.is_some(), "hovering arms the tooltip");
    component.tooltip_visible = true;

    let (x, y) = center_of(&component, "tipped");
    input(
        &mut component,
        ComponentInput::PointerButton {
            x,
            y,
            button: mesh_core_wayland::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    assert!(!component.tooltip_visible, "a press hides the tooltip");
    assert_eq!(component.hovered_tooltip, None);
    assert_eq!(component.hover_start, None, "and does not re-arm it");

    input(&mut component, ComponentInput::PointerMove { x: x + 1.0, y });
    assert!(!component.tooltip_visible && component.hover_start.is_none());
}

/// A bar with a clock always has a script timer waiting; the tooltip is due
/// long before it.
#[test]
fn a_waiting_script_timer_does_not_delay_the_tooltip() {
    let mut component = test_frontend_component(
        r#"
<template>
    <row class="bar"><button class="tipped" title="Tip" aria-label="Tipped" /></row>
</template>
<script lang="luau">
task.delay(60000, function() end)
</script>
<style>
.bar { width: 200px; height: 30px; }
.tipped { width: 24px; height: 24px; }
</style>
"#,
    );
    component.visible = true;
    repaint(&mut component);
    let timer = component
        .next_tick_deadline()
        .expect("the script timer is waiting");
    hover(&mut component, "tipped");
    let due = component.hover_start.expect("hovering arms the tooltip")
        + std::time::Duration::from_millis(component.tooltip_settings.delay_ms);
    assert!(due < timer);
    assert_eq!(component.next_tick_deadline(), Some(due));
}

/// Paper's launcher opens from inside the margin drawer. Focus enters the
/// popover that just opened, not the first control of the one containing it.
#[test]
fn a_popover_opened_inside_another_takes_focus_itself() {
    let mut component = host(
        r#"
<template>
    <popover open={open} class="shell" anchor-ref="trigger" open-on="click" aria-label="Drawer">
        <column class="panel">
            <input class="outer-field" aria-label="Outer" />
            <button class="launch" ref="launch" aria-label="Launch" />
            <popover open={launcher} class="launcher" anchor-ref="launch" open-on="click" aria-label="Launcher">
                <column class="launcher-panel">
                    <button class="first" aria-label="First" />
                    <input class="search" aria-label="Search" />
                </column>
            </popover>
        </column>
    </popover>
</template>
<script lang="luau">
open = false
launcher = false
</script>
<style>
.shell, .launcher { width: fit; height: fit; }
.panel, .launcher-panel { width: 80px; height: fit; }
.outer-field, .search { width: 60px; height: 20px; }
.launch, .first { width: 20px; height: 20px; }
</style>
"#,
    );
    let enter = |component: &mut FrontendSurfaceComponent| {
        input(
            component,
            ComponentInput::KeyPressed {
                key: "Enter".into(),
                modifiers: KeyModifiers::default(),
            },
        );
        repaint(component);
        repaint(component);
    };
    component.focused_key = Some(class_key(&component, "trigger"));
    enter(&mut component);
    assert_eq!(
        component.focused_key.as_deref(),
        Some(class_key(&component, "outer-field").as_str())
    );

    component.focused_key = Some(class_key(&component, "launch"));
    enter(&mut component);
    assert_eq!(component.child_surface_requests().len(), 2, "both popovers are open");
    assert_eq!(
        component.focused_key.as_deref(),
        Some(class_key(&component, "search").as_str()),
        "focus enters the launcher's search field"
    );
}

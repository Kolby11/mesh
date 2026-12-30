use super::*;
use mesh_core_animation::AnimationLifecycle;
use mesh_core_scripting::clock::ManualClock;

/// One `.panel` surface painted on a held clock.
struct Panel {
    component: FrontendSurfaceComponent,
    clock: ManualClock,
    theme: Theme,
    buffer: PixelBuffer,
}

impl Panel {
    fn open(style: &str) -> Self {
        Self::open_with_motion(style, false)
    }

    fn open_with_motion(style: &str, reduced: bool) -> Self {
        let clock = ManualClock::hold();
        let mut panel = Self {
            component: test_frontend_component(&format!(
                "<template><box class=\"panel\" onclick={{press}} /></template>\n\
                 <script lang=\"luau\">\nfunction press() end\n</script>\n<style>\n\
                 .panel {{ width: 100px; height: 40px; }}\n{style}\n</style>"
            )),
            clock,
            theme: default_theme(),
            buffer: PixelBuffer::new(120, 40),
        };
        if reduced {
            super::super::common::reduce_motion(&mut panel.component);
        }
        panel.frame(0);
        panel.frame(0);
        panel
    }

    /// Paint the frame `elapsed_ms` after the previous one.
    fn frame(&mut self, elapsed_ms: u64) -> f32 {
        self.clock.advance(Duration::from_millis(elapsed_ms));
        self.component
            .paint_raster(
                &self.theme,
                SurfaceExtent::unpadded(120, 40),
                &mut self.buffer,
                1.0,
            )
            .unwrap();
        self.node().computed_style.opacity
    }

    fn node(&self) -> &WidgetNode {
        fn find(node: &WidgetNode) -> Option<&WidgetNode> {
            if node.class_tokens().iter().any(|class| class == "panel") {
                return Some(node);
            }
            node.children.iter().find_map(find)
        }
        find(self.component.last_tree.as_ref().expect("painted tree")).expect("panel node")
    }

    fn hover(&mut self, hovered: bool) {
        let input = if hovered {
            ComponentInput::PointerMove { x: 20.0, y: 20.0 }
        } else {
            ComponentInput::PointerLeave
        };
        self.component
            .handle_input(&self.theme, 120, 40, input)
            .unwrap();
    }

    fn set_visible(&mut self, visible: bool) {
        // The shell ends an exit, or starts a show, before it reports either.
        self.component.set_surface_exiting(false);
        let surface_id = self.component.surface_id().to_string();
        self.component
            .handle_core_event(&CoreEvent::SurfaceVisibilityChanged {
                surface_id,
                visible,
            })
            .unwrap();
    }

    fn keyframe_lifecycle(&self) -> Option<AnimationLifecycle> {
        self.component
            .keyframe_animation_lifecycles
            .values()
            .next()
            .copied()
    }
}

fn assert_shown(actual: f32, expected: f32, moment: &str) {
    assert!(
        (actual - expected).abs() < 0.02,
        "{moment}: {actual}, expected {expected}"
    );
}

const FADING_SURFACE: &str = ".panel { opacity: 1; transition: opacity 200ms linear; }\n\
     .panel.mesh-surface-exiting { opacity: 0; }";

#[test]
fn showing_a_surface_during_its_exit_reverses_from_the_shown_value() {
    let mut panel = Panel::open(FADING_SURFACE);
    panel.component.set_surface_exiting(true);
    assert_shown(panel.frame(0), 1.0, "exit starts at the resting value");
    assert_shown(panel.frame(100), 0.5, "half of the exit");

    panel.component.set_surface_exiting(false);
    assert_shown(
        panel.frame(0),
        0.5,
        "the show starts where the exit stopped",
    );
    assert_shown(panel.frame(50), 0.75, "the way back is as fast as the exit");
    assert_eq!(panel.frame(50), 1.0);
    assert!(panel.component.transitions.is_empty());
    assert!(!panel.component.exit_settled());
}

#[test]
fn rapid_hide_and_show_never_jumps_and_still_settles() {
    let mut panel = Panel::open(FADING_SURFACE);
    let mut shown = 1.0;
    for toggle in 0..9 {
        panel.component.set_surface_exiting(toggle % 2 == 0);
        for _ in 0..3 {
            let next = panel.frame(10);
            assert!(
                (next - shown).abs() <= 0.06,
                "toggle {toggle}: {shown} jumped to {next}"
            );
            shown = next;
        }
        assert!(!panel.component.exit_settled(), "toggle {toggle}");
    }
    while panel.component.wants_render() {
        shown = panel.frame(10);
    }
    assert_eq!(shown, 0.0);
    assert!(panel.component.exit_settled());
}

#[test]
fn a_surface_hidden_completely_opens_at_rest() {
    let mut panel = Panel::open(FADING_SURFACE);
    for finish_exit in [true, false] {
        panel.component.set_surface_exiting(true);
        panel.frame(0);
        assert_eq!(panel.frame(100) == 0.0, false);
        if finish_exit {
            assert_eq!(panel.frame(150), 0.0);
        }
        panel.set_visible(false);
        assert!(panel.component.transitions.is_empty());
        panel.set_visible(true);
        assert_eq!(panel.frame(0), 1.0, "finished exit: {finish_exit}");
        assert!(panel.component.transitions.is_empty());
    }
}

#[test]
fn hiding_and_showing_replays_entrance_keyframes_but_interrupting_the_exit_does_not() {
    let mut panel = Panel::open(
        ".panel { opacity: 1; animation: enter 100ms linear; transition: background-color 200ms linear; background-color: #ffffff; }\n\
         .panel.mesh-surface-exiting { background-color: #000000; }\n\
         @keyframes enter { 0% { opacity: 0; } }",
    );
    assert_eq!(panel.frame(150), 1.0);
    panel.component.set_surface_exiting(true);
    panel.frame(0);
    panel.frame(100);
    panel.component.set_surface_exiting(false);
    assert_eq!(panel.frame(0), 1.0, "a finished entrance stays finished");
    assert_eq!(
        panel.keyframe_lifecycle(),
        Some(AnimationLifecycle::Completed)
    );

    panel.component.set_surface_exiting(true);
    panel.frame(0);
    panel.set_visible(false);
    panel.set_visible(true);
    assert_eq!(panel.frame(0), 0.0, "a real show plays the entrance");
    assert_eq!(
        panel.keyframe_lifecycle(),
        Some(AnimationLifecycle::Started)
    );
    assert_shown(panel.frame(50), 0.5, "half of the entrance");
}

#[test]
fn hide_time_covers_the_delay_of_the_exit_transition() {
    let panel =
        Panel::open(".panel { transition: background-color 900ms, opacity 200ms linear 80ms; }");
    assert_eq!(panel.component.hide_transition_ms(), 280);
}

#[test]
fn a_transition_reverted_during_its_delay_never_moves() {
    let mut panel = Panel::open(
        ".panel { opacity: 1; transition: opacity 100ms linear 100ms; }\n\
         .panel:hover { opacity: 0; }",
    );
    panel.hover(true);
    assert_eq!(panel.frame(0), 1.0);
    assert_eq!(panel.frame(60), 1.0, "still delayed");
    panel.hover(false);
    assert_eq!(panel.frame(0), 1.0);
    assert!(
        panel.component.transitions.is_empty(),
        "nothing is left to run"
    );
    assert_eq!(panel.frame(100), 1.0);
}

#[test]
fn a_finished_keyframe_animation_gives_its_properties_back_to_transitions() {
    let mut panel = Panel::open(
        ".panel { opacity: 0.8; animation: enter 100ms linear; transition: opacity 100ms linear; }\n\
         .panel:hover { opacity: 0.2; }\n\
         @keyframes enter { 0% { opacity: 0; } 100% { opacity: 0.4; } }",
    );
    assert_shown(panel.frame(50), 0.2, "half of the entrance");
    assert_eq!(panel.frame(60), 0.8, "the end drops to the authored value");
    assert!(
        panel.component.transitions.is_empty(),
        "completion starts no transition"
    );

    panel.hover(true);
    assert_shown(
        panel.frame(0),
        0.8,
        "the hover starts from the authored value",
    );
    assert_shown(panel.frame(50), 0.5, "half of the hover");
    panel.hover(false);
    assert_shown(
        panel.frame(0),
        0.5,
        "the hover reverses from the shown value",
    );
    assert_eq!(panel.frame(60), 0.8);
}

#[test]
fn a_filling_keyframe_animation_keeps_overriding_transitions() {
    let mut panel = Panel::open(
        ".panel { opacity: 0.8; animation: enter 100ms linear forwards; transition: opacity 100ms linear; }\n\
         .panel:hover { opacity: 0.2; }\n\
         @keyframes enter { 0% { opacity: 0; } 100% { opacity: 0.4; } }",
    );
    assert_shown(panel.frame(150), 0.4, "forwards holds the last stop");
    panel.hover(true);
    panel.frame(0);
    assert_shown(panel.frame(50), 0.4, "the fill still wins");
    assert!(panel.component.transitions.is_empty());
}

#[test]
fn a_delayed_keyframe_animation_leaves_transitions_alone_until_it_starts() {
    let mut panel = Panel::open(
        ".panel { opacity: 1; animation: pulse 100ms linear 300ms; transition: opacity 100ms linear; }\n\
         .panel:hover { opacity: 0; }\n\
         @keyframes pulse { 0% { opacity: 0.6; } 100% { opacity: 0.6; } }",
    );
    panel.hover(true);
    assert_shown(panel.frame(0), 1.0, "the transition starts");
    assert_shown(panel.frame(50), 0.5, "and runs during the delay");
    assert_shown(panel.frame(270), 0.6, "the animation then takes over");
    assert_eq!(panel.frame(100), 0.0);
}

#[test]
fn cancelled_keyframes_hand_the_shown_value_to_a_transition() {
    let mut panel = Panel::open(
        ".panel { opacity: 1; transition: opacity 100ms linear; }\n\
         .panel:hover { animation: dim 100ms linear infinite; }\n\
         @keyframes dim { 0% { opacity: 1; } 100% { opacity: 0; } }",
    );
    panel.hover(true);
    panel.frame(0);
    assert_shown(panel.frame(50), 0.5, "half of the animation");
    panel.hover(false);
    assert_shown(panel.frame(0), 0.5, "cancelling does not jump");
    assert_eq!(
        panel.keyframe_lifecycle(),
        Some(AnimationLifecycle::Cancelled)
    );
    assert_shown(panel.frame(50), 0.75, "the transition carries it home");
    assert_eq!(panel.frame(60), 1.0);
    assert!(panel.component.keyframe_animations.is_empty());
}

#[test]
fn a_property_that_changes_while_another_transition_runs_gets_its_own_timeline() {
    let mut panel = Panel::open(
        ".panel { opacity: 1; border-radius: 0px;\n\
           transition: opacity 100ms linear, border-radius 100ms linear; }\n\
         .panel:hover { opacity: 0; }\n\
         .panel:active { border-radius: 10px; }",
    );
    panel.hover(true);
    panel.frame(0);
    assert_shown(panel.frame(50), 0.5, "halfway through the fade");
    let pressed = ComponentInput::PointerButton {
        x: 20.0,
        y: 20.0,
        button: 0x110,
        pressed: true,
    };
    panel
        .component
        .handle_input(&panel.theme, 120, 40, pressed)
        .unwrap();
    assert_shown(panel.frame(0), 0.5, "the press does not disturb the fade");
    assert_shown(panel.frame(25), 0.25, "the fade goes on");
    let radius = panel.node().computed_style.border_radius.top_left;
    assert!(
        (radius - 2.5).abs() < 0.2,
        "a quarter through its own transition, not {radius}"
    );
    assert_shown(panel.frame(25), 0.0, "the fade ends on time");
    panel.frame(50);
    assert_eq!(panel.node().computed_style.border_radius.top_left, 10.0);
}

#[test]
fn a_running_animation_leaves_the_properties_it_does_not_animate_to_transitions() {
    for style in [
        "animation: enter 1000ms linear;",
        "animation: enter 1000ms linear infinite;",
        "animation: enter 1000ms linear both;",
    ] {
        let mut panel = Panel::open(&format!(
            "@keyframes enter {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}\n\
             .panel {{ {style} transition: transform 200ms linear; }}\n\
             .panel:hover {{ transform: translateX(10px); }}"
        ));
        panel.frame(400);
        panel.hover(true);
        assert_shown(panel.frame(0), 0.4, style);
        assert_shown(panel.node().computed_style.transform.translate_x, 0.0, style);
        assert_shown(panel.frame(100), 0.5, style);
        assert_shown(panel.node().computed_style.transform.translate_x, 5.0, style);
        assert_shown(panel.frame(100), 0.6, style);
        assert_shown(panel.node().computed_style.transform.translate_x, 10.0, style);
    }
}

const BLINK: &str = "@keyframes blink { 0% { opacity: 1; } 50% { opacity: 0; } 100% { opacity: 0; } }";

#[test]
fn an_infinite_animation_without_a_duration_shows_the_authored_style_and_rests() {
    let mut panel = Panel::open(&format!(
        ".panel {{ opacity: 0.8; animation: blink infinite; }}\n{BLINK}"
    ));
    assert_eq!(panel.frame(16), 0.8);
    assert_eq!(panel.frame(16), 0.8);
    assert!(
        !panel.component.wants_render(),
        "an animation that takes no time asks for no frames"
    );
    assert_eq!(
        panel.keyframe_lifecycle(),
        Some(AnimationLifecycle::Completed)
    );
}

#[test]
fn reduced_motion_leaves_a_looping_animation_at_the_authored_style() {
    let mut panel = Panel::open_with_motion(
        &format!(".panel {{ opacity: 1; animation: blink 1000ms step-end infinite; }}\n{BLINK}"),
        true,
    );
    assert!(panel.component.motion_policy.reduced_motion);
    assert_eq!(
        panel.frame(16),
        1.0,
        "a loop that cannot run must not stop on its last stop"
    );
    assert_eq!(panel.frame(600), 1.0);
    assert!(!panel.component.wants_render());
}

#[test]
fn reduced_motion_still_jumps_a_filling_entrance_to_its_end() {
    let mut panel = Panel::open_with_motion(
        ".panel { opacity: 0.2; animation: enter 300ms linear 100ms both; }\n\
         @keyframes enter { 0% { opacity: 0; } 100% { opacity: 1; } }",
        true,
    );
    assert_eq!(panel.frame(0), 1.0);
    assert!(!panel.component.wants_render());
}

#[test]
fn a_looping_animation_that_holds_the_authored_values_asks_for_no_frames() {
    let mut panel = Panel::open(
        ".panel { opacity: 1; animation: hold 1000ms linear infinite; }\n\
         .panel:hover { opacity: 0.5; }\n\
         @keyframes hold { 0% { opacity: 1; } 100% { opacity: 1; } }",
    );
    assert_eq!(panel.frame(16), 1.0);
    assert_eq!(panel.frame(16), 1.0);
    assert!(
        !panel.component.wants_render(),
        "every sample equals the style already painted"
    );

    panel.hover(true);
    assert_eq!(panel.frame(0), 1.0, "the animation still owns its property");
    assert_eq!(panel.frame(16), 1.0);
    panel.hover(false);
    assert_eq!(panel.frame(16), 1.0);
    assert_eq!(panel.frame(16), 1.0);
    assert!(!panel.component.wants_render());
}

#[test]
fn finished_and_filling_animations_ask_for_no_frames() {
    for fill in ["none", "forwards", "both"] {
        let mut panel = Panel::open(&format!(
            ".panel {{ opacity: 0.8; animation: enter 100ms linear 2 alternate {fill}; }}\n\
             @keyframes enter {{ 0% {{ opacity: 0; }} 100% {{ opacity: 0.4; }} }}"
        ));
        assert!(panel.component.wants_render(), "{fill}: running");
        panel.frame(260);
        panel.frame(16);
        assert!(!panel.component.wants_render(), "{fill}: finished");
        let rest = if fill == "none" { 0.8 } else { 0.0 };
        assert_eq!(panel.node().computed_style.opacity, rest, "{fill}");
    }
}

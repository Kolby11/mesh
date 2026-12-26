use super::*;
use mesh_core_presentation::WindowEvent;

const FRAME: Duration = Duration::from_millis(16);

/// Opens and closes a popover whose window is a 1.2 s opacity transition, and
/// returns how long its surface stayed mapped after the closing click.
fn mapped_after_close(exit_rule: &str) -> Duration {
    let source = r#"<template>
    <box class="bar">
        <button class="trigger" ref="trigger" onclick={toggle}>Menu</button>
        <popover class="menu" open={open} anchor-ref="trigger">
            <text>Item</text>
        </popover>
    </box>
</template>
<script lang="luau">
open = false
function toggle() open = not open end
</script>
<style>
    .bar { width: 200px; height: 40px; }
    .trigger { width: 80px; height: 40px; }
    .menu { width: 120px; height: 60px; background-color: #204060; transition: opacity 1200ms linear; }
    EXIT
</style>"#
        .replace("EXIT", exit_rule);
    let component = test_frontend_component(&source);
    let id = component.surface_id().to_owned();
    let mut shell = crate::shell::Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.presentation_engine.testing_report_configured_sizes();
    shell.register_component(Box::new(component));
    shell.enqueue_effects(std::iter::once(CoreRequest::ShowSurface {
        surface_id: id.clone(),
    }));
    let frames = |shell: &mut crate::shell::Shell, count: usize| {
        for _ in 0..count {
            turn(shell);
            std::thread::sleep(FRAME);
        }
    };
    frames(&mut shell, 5);
    click(&mut shell, &id);
    frames(&mut shell, 5);
    assert_eq!(shell.components[0].children.len(), 1, "the popover opened");
    let popover = |shell: &crate::shell::Shell| {
        fn find(node: &WidgetNode) -> Option<mesh_core_elements::OpenMotion> {
            node.open_motion().or_else(|| node.children.iter().find_map(find))
        }
        find(shell.components[0].component.last_widget_tree().unwrap())
    };
    let opening = popover(&shell).expect("the popover grows out of its trigger");
    assert!(opening.scale() < 1.0);
    assert_eq!(opening.origin().0, 60.0, "the middle of the trigger");

    click(&mut shell, &id);
    let closed = Instant::now();
    while !shell.components[0].children.is_empty() {
        assert!(closed.elapsed() < Duration::from_secs(10), "never unmapped");
        turn(&mut shell);
        std::thread::sleep(FRAME);
    }
    closed.elapsed()
}

/// One turn of `Shell::run`'s loop, without the wait.
pub(super) fn turn(shell: &mut crate::shell::Shell) {
    shell.dispatch_wayland_inner().unwrap();
    let mut pending = shell.tick_components().unwrap();
    pending.extend(shell.complete_due_surface_transitions().unwrap());
    shell.enqueue_effects(pending);
    shell.process_effects();
    shell.render_components_inner().unwrap();
    shell.presentation_engine.finish_frame().unwrap();
}

pub(super) fn click(shell: &mut crate::shell::Shell, surface: &str) {
    for pressed in [true, false] {
        shell
            .pending_wayland_events
            .push_back(WindowEvent::PointerButton {
                surface_id: surface.into(),
                x: 20.0,
                y: 20.0,
                button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
                pressed,
            });
    }
}

#[test]
fn a_closing_popover_with_nothing_to_animate_unmaps_at_once() {
    let mapped = mapped_after_close("");
    assert!(mapped < Duration::from_millis(1000), "mapped for {mapped:?}");
}

#[test]
fn a_closing_popover_stays_mapped_while_its_exit_plays() {
    let mapped = mapped_after_close(".menu.mesh-surface-exiting { opacity: 0; }");
    assert!(mapped > Duration::from_millis(1000), "mapped for {mapped:?}");
}

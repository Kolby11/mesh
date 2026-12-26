use super::*;

const OPENING_POPUP: &str = r#"<template>
    <box class="bar">
        <button ref="trigger" class="trigger" />
        <popover class="panel" anchor-ref="trigger" open={true}>
            <box class="content" />
        </popover>
    </box>
</template>
<style>
    .bar { width: 400px; height: 40px; }
    .trigger { width: 40px; height: 40px; }
    .panel {
        background: #ff0000;
        transform: scale(1);
        transform-origin: 50% 0%;
        open-origin: none;
        transition: transform 200ms linear;
    }
    .content { width: 100px; height: 60px; }
    .panel.mesh-surface-entering { transform: scale(0.5); }
</style>"#;

fn render(shell: &mut crate::shell::Shell, frames: usize) {
    for _ in 0..frames {
        shell.render_components().unwrap();
    }
}

/// The first and last painted row of the popup's middle column.
fn painted_rows(shell: &crate::shell::Shell) -> (u32, u32) {
    let child = &shell.components[0].children[0];
    let buffer = child
        .target
        .paint_buffer
        .as_ref()
        .and_then(mesh_core_render::SurfaceCanvas::as_raster)
        .expect("a CPU popup canvas");
    let painted: Vec<u32> = (0..buffer.height())
        .filter(|&y| buffer_pixel(buffer, child.content_padding.0 + 50, y)[3] > 128)
        .map(|y| y - child.content_padding.1)
        .collect();
    (painted[0], painted[painted.len() - 1])
}

/// Opens the popup up to the frame painted while its first configure is in
/// flight, and returns the shell and the popup's surface id.
fn opening_popup() -> (crate::shell::Shell, String) {
    let component = test_frontend_component(OPENING_POPUP);
    let id = component.surface_id().to_owned();
    let mut shell = crate::shell::Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.register_component(Box::new(component));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface { surface_id: id })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    for _ in 0..8 {
        let request = shell.components[0]
            .component
            .child_surface_requests()
            .into_iter()
            .next();
        if let Some(request) = request {
            let encoded: String = request
                .node_key
                .bytes()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let id = format!("{}::child::{encoded}", shell.components[0].surface_id);
            shell
                .presentation_engine
                .testing_set_surface_configured(&id, false);
        }
        if !shell.components[0].children.is_empty() {
            break;
        }
        shell.render_components().unwrap();
    }
    let child = &shell.components[0].children[0];
    assert!(child.present_deferred, "the first configure is in flight");
    let id = child.target.surface_id.to_string();
    (shell, id)
}

fn configure(shell: &mut crate::shell::Shell, popup: &str, moved: (i32, i32)) {
    let requested = shell.presentation_engine.placed_popup(popup).unwrap();
    shell.presentation_engine.testing_set_popup_position(
        popup,
        (
            requested.position.0 + moved.0,
            requested.position.1 + moved.1,
        ),
    );
    shell
        .presentation_engine
        .testing_set_surface_configured(popup, true);
}

#[test]
fn a_popup_flipped_by_the_compositor_grows_from_its_trigger_on_its_first_frame() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let (mut shell, popup) = opening_popup();
    assert_eq!(painted_rows(&shell), (0, 29), "grows down from the trigger");

    // Above the 40px trigger instead of below it.
    configure(&mut shell, &popup, (0, -100));
    render(&mut shell, 1);
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .contains(&popup),
        "the placement costs the popup no frame"
    );
    assert_eq!(painted_rows(&shell), (30, 59), "grows up from the trigger");
}

#[test]
fn a_popup_placed_where_it_asked_presents_the_frame_it_already_painted() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let (mut shell, popup) = opening_popup();
    // The entrance's own frame would paint the popup again.
    render(&mut shell, 2);
    let generation = shell.components[0].children[0].last_paint_generation;
    let node_key = shell.components[0].children[0].node_key.clone();
    configure(&mut shell, &popup, (0, 0));
    let placed = shell.presentation_engine.placed_popup(&popup).unwrap();
    assert!(
        !shell.components[0].component.set_child_popup_placement(
            &node_key,
            Some(mesh_core_elements::PlacedPopup {
                position: placed.position,
                displacement: placed.displacement,
            }),
        ),
        "the painted frame stays valid"
    );
    render(&mut shell, 1);
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .contains(&popup)
    );
    assert_eq!(
        shell.components[0].children[0].last_paint_generation,
        generation
    );
    assert_eq!(painted_rows(&shell), (0, 29));
}

#[test]
fn a_reopened_popup_forgets_the_placement_of_the_closed_one() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let (mut shell, popup) = opening_popup();
    configure(&mut shell, &popup, (0, -100));
    render(&mut shell, 2);
    let node_key = shell.components[0].children[0].node_key.clone();
    let placed = |shell: &crate::shell::Shell| {
        let tree = shell.components[0].component.last_widget_tree().unwrap();
        node_by_mesh_key(tree, &node_key).placed_popup()
    };
    assert_eq!(placed(&shell).unwrap().displacement, (0, -100));

    shell.destroy_child_surface_at(0, 0);
    shell.components[0].component.request_paint();
    shell.render_components().unwrap();
    assert_eq!(placed(&shell), None);
}

use super::*;

/// A full-output layer root (`height: 100%`, every child absolutely placed)
/// measures one pixel tall before the compositor has sized its surface. After
/// a profile switch the compositor can answer the first configure before the
/// same frame resolves the surface size. The component must still be told
/// that size, or it lays out against its pre-configure measurement for good
/// and paints a 1px strip at the top of the output.
#[test]
fn full_output_layer_takes_a_configure_answered_within_its_first_frame() {
    const OUTPUT: (u32, u32) = (1920, 1080);
    let component = test_frontend_component(
        r#"<template>
    <box class="backdrop">
        <box class="fill" />
    </box>
</template>
<style>
    .backdrop { position: relative; width: 100%; height: 100%; exclusive-zone: ignore; }
    .fill { position: absolute; left: 0; top: 0; width: 100%; height: 100%; }
</style>"#,
    );
    let id = component.surface_id().to_owned();
    let mut shell = crate::shell::Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell
        .presentation_engine
        .testing_answer_configures_with(&id, OUTPUT);
    shell.register_component(Box::new(component));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: id.clone(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    for _ in 0..4 {
        shell.render_components().unwrap();
    }

    let tree = shell.components[0].component.last_widget_tree().unwrap();
    let backdrop = first_node_with_class_token(tree, "backdrop").expect("backdrop root");
    assert_eq!(
        (backdrop.layout.width, backdrop.layout.height),
        (OUTPUT.0 as f32, OUTPUT.1 as f32),
        "the root fills the configured output"
    );
}

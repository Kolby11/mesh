use super::popover_exit::{click, turn};
use super::*;
use mesh_core_elements::{LayoutRect, OpenMotion};

const BAR: &str = "@test/bar";
const PANEL: &str = "@test/panel";
const OUTPUT: (u32, u32) = (1000, 700);

fn component(id: &str, source: &str) -> FrontendSurfaceComponent {
    let mut manifest = minimal_test_manifest(id);
    manifest.capabilities.required = vec!["shell.surface".into()];
    test_frontend_component_with_manifest(source, manifest)
}

fn frames(shell: &mut crate::shell::Shell, count: usize) {
    for _ in 0..count {
        turn(shell);
        for surface in [BAR, PANEL] {
            shell.presentation_engine.testing_set_surface_output(surface, 1, true);
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// A bar whose first 80 px open a panel that fills the output.
fn bar_and_panel(panel_style: &str) -> crate::shell::Shell {
    named_bar_and_panel(panel_style, "")
}

fn named_bar_and_panel(panel_style: &str, key: &str) -> crate::shell::Shell {
    let bar = component(
        BAR,
        &r#"<template><box class="bar"><button class="trigger" data-motion-key="KEY" onclick={open}>Open</button></box></template>
<script lang="luau">function open() mesh.shell.toggle_surface("@test/panel") end</script>
<style>.bar { width: 1000px; height: 40px; } .trigger { width: 80px; height: 40px; }</style>"#.replace("KEY", key),
    );
    let panel = component(
        PANEL,
        &r#"<template><box class="overlay"><button class="scrim" /><box class="card" data-motion-key="KEY" /></box></template>
<style>
    .overlay { position: relative; width: 100%; height: 100%; exclusive-zone: ignore; PANEL }
    .scrim { position: absolute; top: 0; left: 0; width: 100%; height: 100%; }
    .card { position: absolute; top: 100px; left: 200px; width: 400px; height: 300px; background: #204060; }
</style>"#
            .replace("PANEL", panel_style).replace("KEY", key),
    );
    let mut shell = crate::shell::Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.presentation_engine.testing_report_configured_sizes();
    shell.presentation_engine.testing_set_output_logical_size(1, OUTPUT);
    shell.presentation_engine.testing_answer_configures_with(PANEL, OUTPUT);
    shell.register_component(Box::new(bar));
    shell.register_component(Box::new(panel));
    shell.enqueue_effects([
        CoreRequest::ShowSurface { surface_id: BAR.into() },
        CoreRequest::HideSurface { surface_id: PANEL.into() },
    ]);
    frames(&mut shell, 40);
    shell
}

fn card(shell: &crate::shell::Shell) -> (Option<OpenMotion>, LayoutRect) {
    fn find(node: &WidgetNode) -> Option<&WidgetNode> {
        if node.attributes.get(Prop::Class).is_some_and(|class| class.contains("card")) {
            return Some(node);
        }
        node.children.iter().find_map(find)
    }
    let tree = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == PANEL)
        .and_then(|runtime| runtime.component.last_widget_tree())
        .expect("a painted panel");
    let node = find(tree).expect("the card");
    (node.open_motion(), node.layout)
}

fn visible(shell: &crate::shell::Shell) -> bool {
    shell.core.surfaces.get(PANEL).is_some_and(|state| state.visible)
}

#[test]
fn a_surface_grows_out_of_the_clicked_element_and_shrinks_back_into_it() {
    let mut shell = bar_and_panel("");
    click(&mut shell, BAR);
    frames(&mut shell, 3);

    let (motion, layout) = card(&shell);
    let motion = motion.expect("the card is opening");
    assert!(motion.scale() < 1.0, "{motion:?}");
    let (x, y) = motion.origin();
    assert!((layout.x + x - 40.0).abs() < 1.0, "{motion:?} in {layout:?}");
    assert!((layout.y + y - 20.0).abs() < 1.0, "{motion:?} in {layout:?}");
    assert_eq!((layout.width, layout.height), (400.0, 300.0));

    frames(&mut shell, 80);
    assert_eq!(card(&shell).0, None, "the panel rests in its place");

    shell.enqueue_effects([CoreRequest::HideSurface { surface_id: PANEL.into() }]);
    frames(&mut shell, 4);
    let closing = card(&shell).0.expect("the card is closing");
    assert!(closing.scale() < 1.0);
    assert_eq!(closing.origin(), motion.origin());
    frames(&mut shell, 80);
    assert!(!visible(&shell));
}

#[test]
fn a_surface_nobody_clicked_open_has_no_opening_motion() {
    let mut shell = bar_and_panel("");
    shell.enqueue_effects([CoreRequest::ShowSurface { surface_id: PANEL.into() }]);
    frames(&mut shell, 3);
    assert_eq!(card(&shell).0, None);
}

#[test]
fn open_origin_none_leaves_the_motion_to_the_module() {
    let mut shell = bar_and_panel("open-origin: none;");
    click(&mut shell, BAR);
    frames(&mut shell, 3);
    assert!(visible(&shell));
    assert_eq!(card(&shell).0, None);
}

#[test]
fn matching_trigger_maps_the_card_from_the_source_rectangle() {
    let mut shell = named_bar_and_panel("", "cover");
    click(&mut shell, BAR);
    frames(&mut shell, 2);
    let (pose, layout) = card(&shell);
    let pose = pose.unwrap();
    let (x, y) = pose.offset();
    assert!(x < 0.0 && y < 0.0, "{pose:?}");
    assert!(pose.scale() > pose.scale_y(), "{pose:?}");
    assert_eq!((layout.x, layout.y), (200.0, 100.0));
    frames(&mut shell, 60);
    assert!(card(&shell).0.is_none());
}

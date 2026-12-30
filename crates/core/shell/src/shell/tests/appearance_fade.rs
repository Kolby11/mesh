use super::common::*;
use super::*;
use mesh_core_elements::style::Color;
use std::time::Duration;

const SURFACE: &str = "@test/appearance";

/// Fills its surface with the theme's `color.surface` and repaints only when
/// asked, like a component with a retained tree.
struct SurfaceColorComponent {
    dirty: bool,
}

impl types::ShellComponent for SurfaceColorComponent {
    fn id(&self) -> &str {
        SURFACE
    }

    fn surface_id(&self) -> &str {
        SURFACE
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(true)
    }

    fn mount(
        &mut self,
        _ctx: types::ComponentContext,
    ) -> Result<Vec<types::CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_core_event(
        &mut self,
        _event: &types::CoreEvent,
    ) -> Result<Vec<types::CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn handle_service_event(
        &mut self,
        _event: &ServiceEvent,
    ) -> Result<Vec<types::CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn tick(&mut self) -> Result<Vec<types::CoreRequest>, types::ComponentError> {
        Ok(Vec::new())
    }

    fn wants_render(&self) -> bool {
        self.dirty
    }

    fn wants_immediate_rerender(&self) -> bool {
        false
    }

    fn request_paint(&mut self) {
        self.dirty = true;
    }

    fn render(
        &mut self,
        surface: &mut dyn mesh_core_wayland::ShellSurface,
    ) -> Result<(), types::ComponentError> {
        surface.set_size(16, 8);
        Ok(())
    }

    fn paint(
        &mut self,
        theme: &mesh_core_theme::Theme,
        _extent: crate::shell::types::SurfaceExtent,
        buffer: &mut mesh_core_render::SurfaceCanvas,
        _scale: f32,
    ) -> Result<(), types::ComponentError> {
        let color = theme
            .resolve_token_value("color.surface")
            .ok()
            .flatten()
            .and_then(|value| Color::from_hex(&value.to_string()))
            .unwrap_or(Color::TRANSPARENT);
        buffer
            .as_raster_mut()
            .expect("test canvases are CPU buffers")
            .clear(color);
        self.dirty = false;
        Ok(())
    }

    fn theme_changed(&mut self) -> Result<(), types::ComponentError> {
        self.dirty = true;
        Ok(())
    }
}

fn mode_theme_shell(dir: &Path) -> Shell {
    fs::write(dir.join("dark.css"), ":root { --color-surface: #101010; }").unwrap();
    fs::write(
        dir.join("light.css"),
        ":root { --color-surface: #f0f0f0; --animation-duration-appearance: 200; }",
    )
    .unwrap();
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.installed_module_graph = Some(graph_with_theme_modes(
        dir,
        "mode-theme",
        [
            ("dark", "dark.css", "dark", "normal"),
            ("light", "light.css", "light", "normal"),
        ],
        "dark",
    ));
    shell
        .apply_set_theme("@mesh/test-theme:mode-theme", None)
        .unwrap();
    shell.register_component(Box::new(SurfaceColorComponent { dirty: true }));
    shell.render_components().unwrap();
    assert_eq!(pixel(&shell), 0x10, "the dark frame is on screen");
    shell
}

fn runtime(shell: &mut Shell) -> &mut types::ComponentRuntime {
    shell
        .components
        .iter_mut()
        .find(|runtime| runtime.surface_id == SURFACE)
        .unwrap()
}

fn pixel(shell: &Shell) -> u8 {
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == SURFACE)
        .unwrap();
    let buffer = runtime
        .parent
        .paint_buffer
        .as_ref()
        .and_then(mesh_core_render::SurfaceCanvas::as_raster)
        .unwrap();
    let color = buffer.get_pixel(3, 3);
    assert_eq!(color.a, 255);
    assert!(color.r == color.g && color.g == color.b, "{color:?}");
    color.r
}

#[test]
fn mode_switch_crossfades_from_the_old_frame_and_ends_on_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mode_theme_shell(dir.path());

    shell.apply_set_theme_mode("light").unwrap();
    assert_eq!(shell.theme.active_snapshot().mode, "light");
    assert!(runtime(&mut shell).component.wants_render());
    let canvas = runtime(&mut shell).parent.paint_buffer.as_ref().unwrap();
    let canvas_bytes = (canvas.width() * canvas.height() * 4) as usize;
    assert_eq!(
        shell.appearance_fade_bytes(),
        canvas_bytes,
        "one pixel copy per visible CPU surface"
    );

    shell.render_components().unwrap();
    assert_eq!(
        pixel(&shell),
        0x10,
        "the first faded frame still shows the old one"
    );

    runtime(&mut shell)
        .parent
        .appearance_fade
        .as_mut()
        .unwrap()
        .rewind(Duration::from_millis(100));
    shell.render_components().unwrap();
    let mid = pixel(&shell);
    assert!(mid > 0x10 + 8 && mid < 0xf0 - 8, "mid-fade pixel {mid:#x}");

    runtime(&mut shell)
        .parent
        .appearance_fade
        .as_mut()
        .unwrap()
        .rewind(Duration::from_millis(100));
    shell.render_components().unwrap();
    assert_eq!(
        pixel(&shell),
        0xf0,
        "the fade ends exactly on the new frame"
    );
    assert!(runtime(&mut shell).parent.appearance_fade.is_none());
    assert_eq!(
        shell.appearance_fade_bytes(),
        0,
        "the old frame is released"
    );
    assert!(
        !runtime(&mut shell).component.wants_render(),
        "an ended fade stops repainting"
    );
}

fn rewind(shell: &mut Shell, by: Duration) {
    runtime(shell)
        .parent
        .appearance_fade
        .as_mut()
        .unwrap()
        .rewind(by);
}

#[test]
fn the_fade_waits_for_the_resources_of_the_new_frame() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mode_theme_shell(dir.path());

    shell.apply_set_theme_mode("light").unwrap();
    let icon_job = runtime(&mut shell).parent.resource_paints.hold_pending_request();
    shell.render_components().unwrap();
    rewind(&mut shell, Duration::from_millis(100));
    shell.render_components().unwrap();
    assert_eq!(
        pixel(&shell),
        0x10,
        "the old frame stays up while the new one lacks a resource"
    );
    assert!(runtime(&mut shell).component.wants_render());

    drop(icon_job);
    shell.render_components().unwrap();
    assert_eq!(pixel(&shell), 0x10, "the fade starts from the old frame");
    rewind(&mut shell, Duration::from_millis(100));
    shell.render_components().unwrap();
    let mid = pixel(&shell);
    assert!(mid > 0x10 + 8 && mid < 0xf0 - 8, "mid-fade pixel {mid:#x}");
    rewind(&mut shell, Duration::from_millis(100));
    shell.render_components().unwrap();
    assert_eq!(pixel(&shell), 0xf0);
    assert!(runtime(&mut shell).parent.appearance_fade.is_none());
}

#[test]
fn a_resource_that_never_arrives_delays_the_fade_by_a_bounded_time() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mode_theme_shell(dir.path());

    shell.apply_set_theme_mode("light").unwrap();
    let _icon_job = runtime(&mut shell).parent.resource_paints.hold_pending_request();
    shell.render_components().unwrap();
    rewind(&mut shell, Duration::from_millis(150));
    shell.render_components().unwrap();
    assert!(!runtime(&mut shell).parent.appearance_fade.as_ref().unwrap().started());
    rewind(&mut shell, Duration::from_millis(100));
    shell.render_components().unwrap();
    assert!(runtime(&mut shell).parent.appearance_fade.as_ref().unwrap().started());
    assert_eq!(pixel(&shell), 0x10);
    rewind(&mut shell, Duration::from_millis(200));
    shell.render_components().unwrap();
    assert_eq!(pixel(&shell), 0xf0);
    assert!(!runtime(&mut shell).component.wants_render());
}

#[test]
fn reduced_motion_swaps_appearance_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    fs::write(
        dir.path().join("settings.json"),
        r#"{ "shell": { "motion": { "reduced": true } } }"#,
    )
    .unwrap();
    let mut shell = mode_theme_shell(dir.path());

    shell.apply_set_theme_mode("light").unwrap();
    assert_eq!(shell.appearance_fade_bytes(), 0);
    shell.render_components().unwrap();
    assert_eq!(pixel(&shell), 0xf0);
}

#[test]
fn the_reduced_motion_request_writes_the_setting_and_takes_effect() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let written = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(dir.path().join("settings.json")).unwrap())
            .unwrap()
    };
    let mut shell = mode_theme_shell(dir.path());

    shell.apply_reduced_motion(Some(true), None).unwrap();
    assert_eq!(written()["shell"]["motion"]["reduced"], true);
    shell.apply_set_theme_mode("light").unwrap();
    assert_eq!(shell.appearance_fade_bytes(), 0);

    shell.apply_reduced_motion(None, None).unwrap();
    assert_eq!(
        written().pointer("/shell/motion/reduced"),
        None,
        "null leaves the decision to the layer below"
    );
    assert!(
        shell
            .apply_reduced_motion(Some(true), Some("module"))
            .is_err()
    );
}

#[test]
fn zero_duration_token_disables_the_fade() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mode_theme_shell(dir.path());
    fs::write(
        dir.path().join("light.css"),
        ":root { --color-surface: #f0f0f0; --animation-duration-appearance: 0; }",
    )
    .unwrap();

    shell.apply_set_theme_mode("light").unwrap();
    shell.render_components().unwrap();
    assert_eq!(pixel(&shell), 0xf0);
    assert_eq!(shell.appearance_fade_bytes(), 0);
}

#[test]
fn an_open_popup_fades_even_when_resized_and_its_paint_generation_stays_constant() {
    if mesh_core_frontend_runtime::component::testing::isolate_frame_test(
        "shell::tests::appearance_fade::an_open_popup_fades_even_when_resized_and_its_paint_generation_stays_constant",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mode_theme_shell(dir.path());
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(7),
        ..Default::default()
    }));
    let index = shell.components.len();
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));
    shell.render_components().unwrap();
    shell.render_components().unwrap();
    let child = &mut shell.components[index].children[0];
    let child_id = child.target.surface_id.clone();
    child
        .target
        .paint_buffer
        .as_mut()
        .unwrap()
        .as_raster_mut()
        .unwrap()
        .clear(Color {
            r: 210,
            g: 42,
            b: 42,
            a: 255,
        });
    let red = |shell: &Shell| {
        shell.components[index].children[0]
            .target
            .paint_buffer
            .as_ref()
            .unwrap()
            .as_raster()
            .unwrap()
            .get_pixel(5, 5)
            .r
    };
    assert_eq!(red(&shell), 210);
    shell.apply_set_theme_mode("light").unwrap();
    assert!(
        shell.components[index].children[0]
            .target
            .appearance_fade
            .is_some()
    );
    state.lock().unwrap().content_size = (76, 35);
    shell.render_components().unwrap();
    assert_eq!(
        red(&shell),
        210,
        "the resized first frame still shows the old popup"
    );
    let paints = state.lock().unwrap().painted_nodes.len();
    shell
        .presentation_engine
        .testing_set_surface_frame_pending(&child_id, true);
    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().painted_nodes.len(), paints);
    assert!(shell.components[index].children[0].paint_deferred);
    shell
        .presentation_engine
        .testing_set_surface_frame_pending(&child_id, false);
    shell.components[index].children[0]
        .target
        .appearance_fade
        .as_mut()
        .unwrap()
        .rewind(Duration::from_millis(70));
    shell.render_components().unwrap();
    assert!((25..210).contains(&red(&shell)));
    shell.components[index].children[0]
        .target
        .appearance_fade
        .as_mut()
        .unwrap()
        .rewind(Duration::from_secs(1));
    shell.render_components().unwrap();
    let child = &shell.components[index].children[0];
    assert_eq!(red(&shell), 24);
    assert!(!child.paint_deferred && child.target.appearance_fade.is_none());
    assert_eq!(child.last_paint_generation, Some(7));
    let paints = state.lock().unwrap().painted_nodes.len();
    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().painted_nodes.len(), paints);
}

#[test]
fn unpresented_and_closing_popups_do_not_capture_frames() {
    let dir = tempfile::tempdir().unwrap();
    let _settings = isolated_settings_file(dir.path());
    let mut shell = mode_theme_shell(dir.path());
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        nested_node_key: Some("nested".into()),
        ..Default::default()
    }));
    let index = shell.components.len();
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));
    for _ in 0..3 {
        shell.render_components().unwrap();
    }
    let children = &mut shell.components[index].children;
    assert_eq!(children.len(), 2);
    children[0].present_deferred = true;
    children[1].closing_until = Some(std::time::Instant::now() + Duration::from_secs(1));
    shell.apply_set_theme_mode("light").unwrap();
    assert!(
        shell.components[index]
            .children
            .iter()
            .all(|c| c.target.appearance_fade.is_none())
    );
}

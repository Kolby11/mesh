use super::common::*;
use super::*;

#[test]
fn window_close_request_hides_the_surface_and_keeps_the_component() {
    // xdg-shell's close is a request, not a destruction. Closing a window
    // surface must hide it — leaving the component, its services, and its Lua
    // state alive so reopening is the same cheap show as reopening a panel.
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(FocusRecordingState::default()));
    shell.register_component(Box::new(FocusRecordingComponent::rendering_window(
        "@mesh/settings",
        state,
    )));
    shell.surfaces.get_mut("@mesh/settings").unwrap().role = mesh_core_wayland::SurfaceRole::Window;

    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@mesh/settings".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();
    let initial_configures = shell
        .presentation_engine
        .testing_surface_config_history()
        .len();
    assert!(
        shell
            .core
            .surfaces
            .get("@mesh/settings")
            .is_some_and(|state| state.visible)
    );

    shell
        .presentation_engine
        .testing_push_close_request("@mesh/settings");
    shell.render_components().unwrap();

    assert!(
        shell
            .core
            .surfaces
            .get("@mesh/settings")
            .is_some_and(|state| !state.visible),
        "a close request must hide the window surface"
    );
    assert!(
        shell
            .components
            .iter()
            .any(|runtime| runtime.surface_id == "@mesh/settings"),
        "closing a window must not tear down its component"
    );
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        ["@mesh/settings"],
        "hiding a window must destroy the compositor object"
    );
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
        .expect("settings component after close");
    assert!(
        runtime.parent.last_surface_config.is_none(),
        "the cached config describes the destroyed window and must be invalidated"
    );

    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@mesh/settings".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();

    assert!(
        shell
            .presentation_engine
            .testing_surface_config_history()
            .len()
            > initial_configures,
        "re-showing a destroyed window must configure a replacement object"
    );
    assert_eq!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .last()
            .map(String::as_str),
        Some("@mesh/settings"),
        "the replacement window must be presented"
    );
}

#[test]
fn hidden_promotable_layers_wait_for_first_use() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let id = "@test/promotable";
    shell.register_component(Box::new(FocusRecordingComponent::promotable(
        id,
        Arc::new(Mutex::new(FocusRecordingState::default())),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::HideSurface { surface_id: id.into() })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    assert!(!shell.surface_is_effectively_visible(id));
    assert!(!shell.prewarm_hidden_surface().unwrap());
}

/// Register a shown, promotable surface and give it one configured frame, so a
/// role change afterwards is exercised against real cached shell state rather
/// than against a surface that was never configured.
fn promotable_surface_shell(surface_id: &str) -> (Shell, Arc<Mutex<FocusRecordingState>>) {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(FocusRecordingState::default()));
    shell.register_component(Box::new(FocusRecordingComponent::promotable(
        surface_id,
        Arc::clone(&state),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: surface_id.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    if let Some(runtime) = shell
        .components
        .iter_mut()
        .find(|runtime| runtime.surface_id == surface_id)
    {
        runtime.parent.known_surface_size = Some((920, 700));
        runtime.parent.last_surface_config = Some(mesh_core_presentation::SurfaceConfig::default());
    }
    (shell, state)
}

#[test]
fn promoting_a_surface_keeps_its_component_and_invalidates_the_cached_config() {
    // Runtime promotion is a presentation-layer swap: the component runtime is
    // the whole point of it surviving. What the shell must drop is the state
    // that describes the destroyed compositor object, or the render loop
    // compares against it and never sends the configure that creates the
    // replacement.
    let (mut shell, state) = promotable_surface_shell("@mesh/settings");

    shell
        .apply_request(CoreRequest::SetSurfaceRole {
            surface_id: "@mesh/settings".into(),
            role: mesh_core_wayland::SurfaceRole::Window,
        })
        .unwrap();

    assert_eq!(
        state.lock().unwrap().applied_roles,
        vec![mesh_core_wayland::SurfaceRole::Window]
    );
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
        .expect("promotion must not tear down the component");
    assert!(
        runtime.parent.last_surface_config.is_none(),
        "the cached config describes the surface that was just destroyed"
    );
    assert!(
        runtime.parent.known_surface_size.is_none(),
        "sizing inverts with the role, so the new surface must be measured afresh"
    );
    assert!(runtime.parent.force_full_present);
    // The old compositor object must be gone *before* the next render frame
    // reads any size from it. Leaving it for `configure` to swap lazily —
    // partway through that frame, after the loop has already read
    // `window_configured_size` — makes the surface lay out against the size the
    // other role was given, which strands a demoted surface at the 1x1 its
    // unmeasured 0x0 request gets clamped to. Found against a live compositor.
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        ["@mesh/settings"]
    );
}

#[test]
fn settings_role_reload_uses_the_same_transition_supervisor_as_promotion() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(FocusRecordingState::default()));
    shell.register_component(Box::new(
        FocusRecordingComponent::promotable("@mesh/settings", Arc::clone(&state))
            .with_settings_role_change(mesh_core_wayland::SurfaceRole::Window),
    ));
    if let Some(runtime) = shell
        .components
        .iter_mut()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
    {
        runtime.parent.known_surface_size = Some((920, 700));
        runtime.parent.last_surface_config = Some(mesh_core_presentation::SurfaceConfig::default());
    }

    shell.apply_settings_to_components().unwrap();

    assert_eq!(
        state.lock().unwrap().applied_roles,
        vec![mesh_core_wayland::SurfaceRole::Window]
    );
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == "@mesh/settings")
        .expect("settings reload must keep the component runtime");
    assert!(runtime.parent.last_surface_config.is_none());
    assert!(runtime.parent.known_surface_size.is_none());
    assert!(runtime.parent.force_full_present);
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        ["@mesh/settings"]
    );
}

#[test]
fn toggling_a_surface_role_alternates_between_chrome_and_window() {
    let (mut shell, state) = promotable_surface_shell("@mesh/settings");

    for _ in 0..2 {
        shell
            .apply_request(CoreRequest::ToggleSurfaceRole {
                surface_id: "@mesh/settings".into(),
            })
            .unwrap();
    }

    assert_eq!(
        state.lock().unwrap().applied_roles,
        vec![
            mesh_core_wayland::SurfaceRole::Window,
            mesh_core_wayland::SurfaceRole::Layer
        ],
        "docking back must return the surface to chrome, not leave it a window"
    );
}

#[test]
fn role_requests_by_module_id_reach_its_profile_root_surface() {
    use mesh_core_wayland::SurfaceRole::{Layer, Window};

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(FocusRecordingState::default()));
    let mut component =
        FocusRecordingComponent::promotable("@mesh/settings#default", Arc::clone(&state));
    component.module_id = "@mesh/settings".into();
    shell.register_component(Box::new(component));

    for request in [
        CoreRequest::SetSurfaceRole {
            surface_id: "@mesh/settings".into(),
            role: Window,
        },
        CoreRequest::SetSurfaceRole {
            surface_id: "@mesh/settings".into(),
            role: Layer,
        },
        CoreRequest::ToggleSurfaceRole {
            surface_id: "@mesh/settings".into(),
        },
        CoreRequest::ToggleSurfaceRole {
            surface_id: "@mesh/settings".into(),
        },
    ] {
        shell.apply_request(request).unwrap();
    }

    assert_eq!(
        state.lock().unwrap().applied_roles,
        [Window, Layer, Window, Layer]
    );
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        ["@mesh/settings#default"]
    );
    assert!(!shell.core.surfaces.contains_key("@mesh/settings"));
    assert_eq!(shell.components.len(), 1);
}

#[test]
fn role_requests_require_an_instance_id_for_multiple_profile_roots() {
    use mesh_core_wayland::SurfaceRole::{Layer, Window};

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let states: Vec<_> = ["@mesh/settings#first", "@mesh/settings#second"]
        .into_iter()
        .map(|surface_id| {
            let state = Arc::new(Mutex::new(FocusRecordingState::default()));
            let mut component = FocusRecordingComponent::promotable(surface_id, Arc::clone(&state));
            component.module_id = "@mesh/settings".into();
            shell.register_component(Box::new(component));
            state
        })
        .collect();

    for request in [
        CoreRequest::SetSurfaceRole {
            surface_id: "@mesh/settings".into(),
            role: Window,
        },
        CoreRequest::ToggleSurfaceRole {
            surface_id: "@mesh/settings".into(),
        },
    ] {
        shell.apply_request(request).unwrap();
    }
    assert!(
        shell
            .presentation_engine
            .testing_destroyed_surfaces()
            .is_empty()
    );

    shell
        .apply_request(CoreRequest::SetSurfaceRole {
            surface_id: "@mesh/settings#second".into(),
            role: Window,
        })
        .unwrap();
    shell
        .apply_request(CoreRequest::ToggleSurfaceRole {
            surface_id: "@mesh/settings#second".into(),
        })
        .unwrap();

    assert!(states[0].lock().unwrap().applied_roles.is_empty());
    assert_eq!(states[1].lock().unwrap().applied_roles, [Window, Layer]);
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        ["@mesh/settings#second"]
    );
}

#[test]
fn setting_the_role_a_surface_already_has_is_not_a_change() {
    let (mut shell, state) = promotable_surface_shell("@mesh/settings");

    shell
        .apply_request(CoreRequest::SetSurfaceRole {
            surface_id: "@mesh/settings".into(),
            role: mesh_core_wayland::SurfaceRole::Layer,
        })
        .unwrap();

    assert!(
        state.lock().unwrap().applied_roles.is_empty(),
        "a no-op role request must not destroy and recreate the compositor object"
    );
    assert!(
        shell
            .components
            .iter()
            .find(|runtime| runtime.surface_id == "@mesh/settings")
            .is_some_and(|runtime| runtime.parent.last_surface_config.is_some()),
        "a no-op must leave the cached config in place"
    );
}

#[test]
fn an_ipc_role_change_for_a_surface_that_is_not_promotable_is_refused() {
    // The opt-in is the point: a component laid out for one role is not
    // automatically usable in the other, so the author declares that both were
    // designed for.
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(FocusRecordingState::default()));
    shell.register_component(Box::new(FocusRecordingComponent::new(
        "@mesh/navigation-bar",
        Arc::clone(&state),
    )));

    let request =
        crate::shell::ipc::parse_ipc_command("shell:promote_surface:@mesh/navigation-bar")
            .expect("promote IPC command");
    shell.apply_request(request).unwrap();

    assert!(state.lock().unwrap().applied_roles.is_empty());
}

#[test]
fn a_role_change_for_an_unknown_surface_is_ignored() {
    let mut shell = Shell::new();
    shell
        .apply_request(CoreRequest::ToggleSurfaceRole {
            surface_id: "@mesh/not-installed".into(),
        })
        .unwrap();
}

#[test]
fn compositor_window_states_reach_the_component_each_render() {
    // Fullscreen, maximize, and tiling are compositor decisions that arrive on
    // the toplevel configure. The render loop must hand them to the component
    // before it resolves a size, so the surface can restyle (and re-measure)
    // for the size it was given rather than the one it asked for.
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(FocusRecordingState::default()));
    shell.register_component(Box::new(FocusRecordingComponent::new(
        "@mesh/settings",
        Arc::clone(&state),
    )));

    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@mesh/settings".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    // A real frontend sets its role from `mesh.surface.role` on its first
    // render; the recording component paints nothing, so declare it here.
    shell
        .surfaces
        .get_mut("@mesh/settings")
        .expect("surface registered")
        .role = mesh_core_wayland::SurfaceRole::Window;
    shell.render_components().unwrap();
    assert_eq!(
        state.lock().unwrap().window_states,
        vec![mesh_core_wayland::WindowStates::default()],
        "a window with no configure yet is neither fullscreen nor activated"
    );

    let fullscreen = mesh_core_wayland::WindowStates {
        fullscreen: true,
        activated: true,
        ..mesh_core_wayland::WindowStates::default()
    };
    shell
        .presentation_engine
        .testing_set_window_states("@mesh/settings", fullscreen);
    shell.render_components().unwrap();
    shell.render_components().unwrap();

    assert_eq!(
        state.lock().unwrap().window_states,
        vec![mesh_core_wayland::WindowStates::default(), fullscreen],
        "states must be delivered once per change, not once per frame"
    );
}

#[test]
fn window_close_request_for_an_unknown_surface_is_ignored() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);

    shell
        .presentation_engine
        .testing_push_close_request("@mesh/never-registered");

    shell.render_components().unwrap();
    assert!(
        shell.core.surfaces.get("@mesh/never-registered").is_none(),
        "a close request for an unknown surface must not invent surface state"
    );
}

#[test]
fn debug_inspector_manifest_declares_window_role_and_toggles_in_shell() {
    let _lock = settings_env_lock();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let manifest = mesh_core_module::package::ModuleManifest::from_path(
        &root.join("modules/frontend/debug-inspector/module.json"),
    )
    .unwrap();
    let surface = manifest
        .mesh
        .surface_layout
        .as_ref()
        .expect("surface declaration");
    assert_eq!(surface.role.as_deref(), Some("window"));
    assert!(matches!(
        &surface.title,
        Some(mesh_core_module::LocalizedText::Literal(t)) if t == "MESH Debug Inspector"
    ));
    assert_eq!(surface.app_id.as_deref(), Some("mesh.debug-inspector"));
    assert_eq!(surface.resizable, Some(true));
    assert_eq!(surface.visible_on_start, Some(false));

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.discover_modules();
    shell.resolve_modules().unwrap();
    shell.load_frontend_components().unwrap();

    let inspector_root = shell
        .components
        .iter()
        .find(|runtime| runtime.component.id() == "@mesh/debug-inspector")
        .expect("@mesh/debug-inspector must be loaded in the shell");
    let surface_id = inspector_root.surface_id.clone();
    assert_eq!(
        shell.surfaces.get(&surface_id).map(|s| s.role),
        Some(mesh_core_wayland::SurfaceRole::Window)
    );
    assert!(
        shell
            .core
            .surfaces
            .get(&surface_id)
            .is_some_and(|state| !state.visible),
        "debug inspector window starts hidden"
    );

    shell
        .apply_request(CoreRequest::ToggleDebugOverlay)
        .unwrap();
    assert!(
        shell
            .core
            .surfaces
            .get(&surface_id)
            .is_some_and(|state| state.visible),
        "toggling debug overlay opens the debug inspector window"
    );

    shell
        .apply_request(CoreRequest::ToggleDebugOverlay)
        .unwrap();
    assert!(
        shell
            .core
            .surfaces
            .get(&surface_id)
            .is_some_and(|state| !state.visible),
        "toggling debug overlay again closes the debug inspector window"
    );
}

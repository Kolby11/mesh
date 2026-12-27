use super::common::*;
use super::types::TargetRef;
use super::*;

#[test]
fn content_size_is_the_root_laid_out_box() {
    // Sizing is fully CSS-driven now: the surface root's own laid-out box is
    // the measured size. The layout engine resolved the root's CSS width/height
    // (here `fit-content` shrank it to 336x332) with its clamps already
    // applied, so measurement just reads that box — no manifest inputs.
    let mut root = node("root", 0.0, 0.0, 336.0, 332.0);
    root.children.push(node("column", 12.0, 12.0, 312.0, 308.0));

    assert_eq!(measure_content_size(&root, 640, 360), (336, 332));
}

#[test]
fn content_size_falls_back_when_root_has_no_extent() {
    // A degenerate first frame (root not laid out yet) falls back to the
    // available size passed by the caller.
    let root = node("root", 0.0, 0.0, 0.0, 0.0);

    assert_eq!(measure_content_size(&root, 1920, 32), (1920, 32));
}

#[test]
fn synthetic_surface_content_size_uses_only_the_component_root_box() {
    let mut surface = node("surface", 0.0, 0.0, 1.0, 1.0);
    surface.children.push(node("box", 0.0, 0.0, 320.0, 40.0));
    surface
        .children
        .push(node("tooltip", 0.0, 0.0, 1920.0, 1080.0));

    assert_eq!(measure_content_size(&surface, 1, 1), (320, 40));
}

#[test]
fn frontend_settings_override_surface_placement_without_geometry_fields() {
    let manifest = minimal_manifest("@mesh/base-surface");
    let mut store = mesh_core_config::SettingsStore::default();
    store.set_namespace(
        &manifest.package.id,
        serde_json::json!({
            "surface": {
                "anchor": "left",
                "layer": "overlay",
                "keyboard_mode": "exclusive",
                "visible_on_start": true
            }
        }),
    );

    let settings = resolve_frontend_module_settings(
        &manifest.package.id,
        store.namespace(&manifest.package.id),
        &manifest,
    );

    assert_eq!(settings.layout.edge, mesh_core_wayland::Edge::Left);
    assert_eq!(settings.layout.layer, mesh_core_wayland::Layer::Overlay);
    assert_eq!(settings.layout.exclusive_zone, 0);
    assert_eq!(
        settings.layout.keyboard_mode,
        mesh_core_wayland::KeyboardMode::Exclusive
    );
    assert!(settings.layout.visible_on_start);
}

#[test]
fn unmap_receipt_belongs_to_one_hidden_presentation() {
    const ID: &str = "@test/receipt";
    let state = Arc::new(Mutex::new(TransitionRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(TransitionRecordingComponent::new(
        ID,
        0,
        Arc::clone(&state),
    )));
    shell.set_surface_visibility_now(ID.into(), false).unwrap();
    state.lock().unwrap().unmaps.clear();
    shell.components[0].parent.unmap_ticket = Some(41);

    shell.set_surface_visibility_now(ID.into(), true).unwrap();
    assert_eq!(shell.components[0].parent.unmap_ticket, None);
    shell.presentation_engine.testing_push_unmap_receipt(ID, 41);
    shell.drain_surface_lifecycle_events().unwrap();
    assert!(state.lock().unwrap().unmaps.is_empty());

    shell.set_surface_visibility_now(ID.into(), false).unwrap();
    state.lock().unwrap().unmaps.clear();
    shell.components[0].parent.unmap_ticket = Some(42);
    shell.presentation_engine.testing_push_unmap_receipt(ID, 41);
    shell.drain_surface_lifecycle_events().unwrap();
    assert_eq!(shell.components[0].parent.unmap_ticket, Some(42));
    assert!(state.lock().unwrap().unmaps.is_empty());
    for _ in 0..2 {
        shell.presentation_engine.testing_push_unmap_receipt(ID, 42);
    }
    shell.drain_surface_lifecycle_events().unwrap();
    assert_eq!(shell.components[0].parent.unmap_ticket, None);
    assert_eq!(state.lock().unwrap().unmaps, [false]);
}

#[test]
fn hide_surface_uses_configured_exit_transition_before_unmapping() {
    let state = Arc::new(Mutex::new(TransitionRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(TransitionRecordingComponent::new(
        "@test/transition",
        120,
        Arc::clone(&state),
    )));

    let emitted = shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/transition".into(),
        })
        .unwrap();
    assert!(
        emitted.is_empty(),
        "hide transition should not broadcast hidden until the timer elapses"
    );
    let surface = shell.core.surfaces.get("@test/transition").unwrap();
    assert!(surface.visible);
    assert!(surface.closing_until.is_some());
    assert_eq!(state.lock().unwrap().exiting, vec![true]);

    shell
        .core
        .surfaces
        .get_mut("@test/transition")
        .unwrap()
        .closing_until = Some(std::time::Instant::now() - std::time::Duration::from_millis(1));
    let emitted = shell.complete_due_surface_transitions().unwrap();
    assert!(emitted.is_empty());
    let surface = shell.core.surfaces.get("@test/transition").unwrap();
    assert!(!surface.visible);
    assert!(surface.closing_until.is_none());
    assert_eq!(state.lock().unwrap().exiting, vec![true, false]);
}

#[test]
fn hide_surface_unmaps_once_the_exit_settles_before_its_deadline() {
    let state = Arc::new(Mutex::new(TransitionRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(TransitionRecordingComponent::new(
        "@test/settles",
        60_000,
        Arc::clone(&state),
    )));
    shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/settles".into(),
        })
        .unwrap();

    assert!(shell.complete_due_surface_transitions().unwrap().is_empty());
    assert!(shell.core.surfaces["@test/settles"].visible);
    let later = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    shell.next_frontend_reload_check = later;
    shell.next_theme_reload_check = later;
    shell.next_shell_settings_reload_check = later;
    shell.next_watch_reconcile = later;
    assert!(shell.next_runtime_sleep(false) > std::time::Duration::ZERO);

    state.lock().unwrap().exit_settled = true;
    assert_eq!(shell.next_runtime_sleep(false), std::time::Duration::ZERO);
    shell.complete_due_surface_transitions().unwrap();
    let surface = &shell.core.surfaces["@test/settles"];
    assert!(!surface.visible);
    assert!(surface.closing_until.is_none());
    assert_eq!(state.lock().unwrap().exiting, vec![true, false]);
}

#[test]
fn hide_surface_without_transition_unmaps_immediately() {
    let state = Arc::new(Mutex::new(TransitionRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(TransitionRecordingComponent::new(
        "@test/immediate",
        0,
        Arc::clone(&state),
    )));

    let emitted = shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/immediate".into(),
        })
        .unwrap();
    assert!(emitted.is_empty());
    let surface = shell.core.surfaces.get("@test/immediate").unwrap();
    assert!(!surface.visible);
    assert!(surface.closing_until.is_none());
    assert_eq!(state.lock().unwrap().exiting, vec![false]);
}

#[test]
fn visibility_requests_by_module_id_reach_its_profile_root_surface() {
    let state = Arc::new(Mutex::new(TransitionRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(TransitionRecordingComponent::instance(
        "@test/overlay",
        "@test/overlay#default",
        Arc::clone(&state),
    )));

    shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/overlay".into(),
        })
        .unwrap();
    assert!(!shell.core.surfaces["@test/overlay#default"].visible);
    shell
        .apply_request(CoreRequest::ToggleSurface {
            surface_id: "@test/overlay".into(),
        })
        .unwrap();
    assert!(shell.core.surfaces["@test/overlay#default"].visible);
    assert!(
        !shell.core.surfaces.contains_key("@test/overlay"),
        "a module id must not create a phantom surface state"
    );
}

#[test]
fn repeated_visibility_requests_do_not_restart_or_short_circuit_surface_lifecycle() {
    let state = Arc::new(Mutex::new(TransitionRecordingState::default()));
    let mut shell = Shell::new();
    shell.register_component(Box::new(TransitionRecordingComponent::new(
        "@test/idempotent-visibility",
        120,
        Arc::clone(&state),
    )));

    shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/idempotent-visibility".into(),
        })
        .unwrap();
    assert!(
        state.lock().unwrap().exiting.is_empty(),
        "a redundant show must not restart the entrance lifecycle"
    );

    shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/idempotent-visibility".into(),
        })
        .unwrap();
    shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: "@test/idempotent-visibility".into(),
        })
        .unwrap();
    assert_eq!(
        state.lock().unwrap().exiting.as_slice(),
        [true],
        "a redundant hide must leave the existing exit transition running"
    );
    assert!(
        shell
            .core
            .surfaces
            .get("@test/idempotent-visibility")
            .is_some_and(|surface| surface.visible && surface.closing_until.is_some()),
        "the surface must remain visible until its close transition expires"
    );

    shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/idempotent-visibility".into(),
        })
        .unwrap();
    assert_eq!(
        state.lock().unwrap().exiting.as_slice(),
        [true, false],
        "showing a leaving surface interrupts its exit"
    );
    assert!(
        shell.core.surfaces["@test/idempotent-visibility"]
            .closing_until
            .is_none()
    );
}

/// Reopening a surface has to survive the unmap that hiding it performs.
///
/// Hiding a layer surface attaches a null buffer, which returns it to the
/// unconfigured state: the backend clears `configured` and the hidden frame
/// drops `last_surface_config`. If the render loop then waits for the
/// compositor to be ready before it will send a configure, it waits for a
/// configure event that only that request can provoke — and the surface never
/// maps again, which is a `ShowSurface` that silently does nothing.
#[test]
fn hidden_surface_reconfigures_and_presents_when_shown_again() {
    const CONTENT: (u32, u32) = (920, 700);
    const SURFACE: &str = "@test/reopened";

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(SurfaceConfigLifecycleComponent::new(
        SURFACE, CONTENT,
    )));

    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces(),
        [SURFACE],
        "the first show must present"
    );

    let mut emitted = shell
        .apply_request(CoreRequest::HideSurface {
            surface_id: SURFACE.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();
    // What the Wayland backend does on the hiding present: the null-buffer
    // attach unmaps the surface and it must be configured again before it can
    // take another buffer.
    shell
        .presentation_engine
        .testing_set_surface_configured(SURFACE, false);

    let configures_before = shell
        .presentation_engine
        .testing_surface_config_history()
        .len();
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();

    let configures = shell
        .presentation_engine
        .testing_surface_config_history()
        .iter()
        .skip(configures_before)
        .filter(|(id, _)| id == SURFACE)
        .map(|(_, cfg)| cfg.surface_size())
        .collect::<Vec<_>>();
    assert_eq!(
        configures,
        [(CONTENT.0, CONTENT.1 + 200)],
        "re-showing an unmapped surface must send exactly one configure, at its \
         measured size"
    );

    // The configure above is what makes the compositor answer; the surface can
    // take a buffer from the frame after it does.
    shell
        .presentation_engine
        .testing_set_surface_configured(SURFACE, true);
    shell.render_components().unwrap();
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces(),
        [SURFACE, SURFACE],
        "a re-shown surface must map again"
    );
}

#[test]
fn failed_surface_configure_is_not_cached_and_can_be_retried() {
    const SURFACE: &str = "@test/configure-retry";

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(SurfaceConfigLifecycleComponent::new(
        SURFACE,
        (920, 700),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell
        .presentation_engine
        .testing_fail_next_configure("synthetic configure failure");

    let error = shell
        .render_components()
        .expect_err("a failed configure must reach the shell runtime");
    assert!(matches!(
        error,
        crate::ShellRunError::Presentation(mesh_core_presentation::PresentationError::SurfaceCreate(
            message
        )) if message == "synthetic configure failure"
    ));
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == SURFACE)
        .expect("registered surface runtime");
    assert!(
        runtime.parent.last_surface_config.is_none(),
        "a rejected configure must not be recorded as the accepted surface generation"
    );
    assert!(
        shell
            .presentation_engine
            .testing_surface_config_history()
            .is_empty()
    );

    shell
        .render_components()
        .expect("the next frame should retry the rejected configure");
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == SURFACE)
        .expect("registered surface runtime after retry");
    assert!(runtime.parent.last_surface_config.is_some());
    assert_eq!(
        shell
            .presentation_engine
            .testing_surface_config_history()
            .iter()
            .filter(|(surface_id, _)| surface_id == SURFACE)
            .count(),
        1
    );
}

#[test]
fn compositor_closed_surface_invalidates_state_and_recreates_on_next_frame() {
    const SURFACE: &str = "@test/compositor-closed";

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(SurfaceConfigLifecycleComponent::new(
        SURFACE,
        (920, 700),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces(),
        [SURFACE]
    );

    shell
        .presentation_engine
        .testing_push_surface_closed(SURFACE);
    assert!(
        shell
            .presentation_engine
            .testing_surface_configs()
            .is_empty()
    );
    shell
        .render_components()
        .expect("a compositor close should schedule a replacement");

    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == SURFACE)
        .expect("closed surface component remains mounted");
    assert!(runtime.parent.last_surface_config.is_some());
    assert_eq!(
        shell
            .presentation_engine
            .testing_surface_config_history()
            .iter()
            .filter(|(surface_id, _)| surface_id == SURFACE)
            .count(),
        2,
        "the closed object must be replaced with one accepted configure"
    );
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces(),
        [SURFACE, SURFACE]
    );
}

#[test]
fn connection_loss_invalidates_surface_state_before_reporting_typed_failure() {
    const SURFACE: &str = "@test/connection-lost";

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(SurfaceConfigLifecycleComponent::new(
        SURFACE,
        (920, 700),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();

    shell
        .presentation_engine
        .testing_push_connection_lost("compositor exited");
    let error = shell
        .dispatch_wayland()
        .expect_err("connection loss must reach the shell as a typed failure");
    assert!(matches!(
        error,
        crate::ShellRunError::Presentation(
            mesh_core_presentation::PresentationError::ConnectionLost(reason)
        ) if reason == "compositor exited"
    ));
    let runtime = shell
        .components
        .iter()
        .find(|runtime| runtime.surface_id == SURFACE)
        .expect("connection loss must not unmount the component");
    assert!(runtime.parent.last_surface_config.is_none());
}

/// The invariant: a layer-surface configure never carries a size the protocol
/// layer would have to invent.
///
/// Zero is layer-shell for "span the output", not for "not measured yet", so a
/// zero the anchor does not back forces `layer_protocol_size` to substitute one
/// — the exclusive zone, or a 1x1 clamp for a floating surface rather than an
/// invisible output-spanning input sink. Either substitution is visible
/// geometry: the surface collapses into a sliver at its anchor corner and the
/// next measured configure pops it back, which is the flicker this guards.
#[test]
fn layer_configures_never_carry_an_unbacked_zero_dimension() {
    const SURFACE: &str = "@test/no-zero-configure";

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(SurfaceConfigLifecycleComponent::new(
        SURFACE,
        (920, 700),
    )));

    // Show, hide, and show again: every one of those transitions passes through
    // a frame whose measurement has been dropped and not yet retaken.
    for request in [
        CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        },
        CoreRequest::HideSurface {
            surface_id: SURFACE.into(),
        },
        CoreRequest::ShowSurface {
            surface_id: SURFACE.into(),
        },
    ] {
        let mut emitted = shell.apply_request(request).unwrap();
        shell.drain_requests(&mut emitted).unwrap();
        shell.render_components().unwrap();
        shell.render_components().unwrap();
    }

    let zero_configures = shell
        .presentation_engine
        .testing_surface_config_history()
        .iter()
        .filter(|(id, cfg)| {
            let (width, height) = cfg.surface_size();
            id == SURFACE && (width == 0 || height == 0)
        })
        .map(|(_, cfg)| cfg.surface_size())
        .collect::<Vec<_>>();
    assert!(
        zero_configures.is_empty(),
        "a floating layer surface anchors neither axis to both edges, so every \
         zero here is an absent measurement the compositor would clamp: \
         {zero_configures:?}"
    );
}

#[test]
fn wayland_parent_input_uses_content_size_not_tooltip_inflated_surface_size() {
    let state = Arc::new(Mutex::new(InputSizeRecordingState::default()));
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(InputSizeRecordingComponent::new(
        Arc::clone(&state),
        (100, 50),
    )));
    let surface = shell
        .surfaces
        .get_mut("@test/input-size")
        .expect("registered test surface");
    surface.width = 100;
    surface.height = 350;

    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerMove {
            surface_id: "@test/input-size".into(),
            x: 20.0,
            y: 25.0,
        },
    );
    shell.dispatch_wayland().unwrap();

    assert_eq!(
        state.lock().unwrap().sizes,
        vec![(100, 50)],
        "parent input must rebuild/hit-test against the real content size, not the tooltip-padded buffer"
    );
}

#[test]
fn wayland_parent_click_does_not_cache_padded_size_for_spanning_surface() {
    let state = Arc::new(Mutex::new(InputSizeRecordingState::default()));
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(InputSizeRecordingComponent::new(
        Arc::clone(&state),
        (1920, 56),
    )));
    let surface = shell
        .surfaces
        .get_mut("@test/input-size")
        .expect("registered test surface");
    // A top/bottom spanning layer surface keeps width 0 in the shell record;
    // the paint buffer is wider/taller because it includes tooltip reserve.
    surface.width = 0;
    surface.height = 56;
    shell.components[0].parent.paint_buffer =
        Some(mesh_core_render::PixelBuffer::new(1920, 256).into());

    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerButton {
            surface_id: "@test/input-size".into(),
            x: 1840.0,
            y: 28.0,
            button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    shell.dispatch_wayland().unwrap();

    assert_eq!(state.lock().unwrap().sizes, vec![(1920, 56)]);
    assert_eq!(
        shell.components[0].parent.known_surface_size,
        Some((1920, 56)),
        "parent input must preserve content geometry instead of caching the padded spanning buffer"
    );
}

#[test]
fn padded_parent_surface_size_is_converted_to_content_geometry() {
    let mut shell = Shell::new();
    shell.register_component(Box::new(InputSizeRecordingComponent::new(
        Arc::new(Mutex::new(InputSizeRecordingState::default())),
        (1920, 56),
    )));
    let extent = mesh_core_presentation::SurfaceExtent::from_surface_and_padding(
        mesh_core_presentation::ContentExtent::from_size((1920, 256)).unwrap(),
        mesh_core_presentation::SurfacePadding::trailing(0, 200),
    )
    .unwrap();
    shell.components[0].parent.last_surface_config = Some(mesh_core_presentation::SurfaceConfig {
        extent,
        wire_size: mesh_core_presentation::LayerWireSize::fixed(1920, 256).unwrap(),
        ..Default::default()
    });

    assert_eq!(
        shell.content_size_for_target(0, TargetRef::Parent, (1920, 256)),
        (1920, 56),
        "component geometry must exclude the tooltip reserve"
    );
}

#[test]
fn unconfigured_surface_keeps_pending_frame_until_configure_retry() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/configure-retry",
        (80, 40),
        (80, 40),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/configure-retry".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    // Wait for the answer to a configure the shell has actually sent. A surface
    // whose configure is still owed is the *other* state, and it must not wait:
    // nothing but that request can make the compositor answer, so waiting there
    // is what left a re-shown surface unmapped forever.
    shell.render_components().unwrap();

    let pending = mesh_core_render::DamageRect {
        x: 3,
        y: 4,
        width: 10,
        height: 8,
    };
    shell.components[0].parent.pending_present_damage = vec![pending];
    shell
        .presentation_engine
        .testing_set_surface_configured("@test/configure-retry", false);
    let presents_before = shell.presentation_engine.testing_presented_surfaces().len();

    shell.render_components().unwrap();

    assert_eq!(
        shell.components[0].parent.pending_present_damage,
        [pending],
        "an unconfigured surface must retain its already-painted frame"
    );
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces().len(),
        presents_before,
        "a surface awaiting its configure must not present"
    );
    assert!(
        !shell.components_have_ready_render_work(),
        "pending configure work must wait for the Wayland fd instead of spinning"
    );

    shell
        .presentation_engine
        .testing_set_surface_configured("@test/configure-retry", true);
    assert!(shell.components_have_ready_render_work());
    shell.render_components().unwrap();

    assert!(shell.components[0].parent.pending_present_damage.is_empty());
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces().len(),
        presents_before + 1,
        "the answered configure releases the retained frame"
    );
}

#[test]
fn buffer_backpressure_keeps_pending_frame_until_release() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/buffer-retry",
        (80, 40),
        (80, 40),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/buffer-retry".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();

    let pending = mesh_core_render::DamageRect {
        x: 3,
        y: 4,
        width: 10,
        height: 8,
    };
    shell.components[0].parent.pending_present_damage = vec![pending];
    let presents_before = shell.presentation_engine.testing_presented_surfaces().len();
    shell
        .presentation_engine
        .testing_set_surface_buffer_backpressured("@test/buffer-retry", true);

    shell.render_components().unwrap();

    assert_eq!(
        shell.components[0].parent.pending_present_damage,
        [pending],
        "a buffer-starved surface must retain its already-painted frame"
    );
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces().len(),
        presents_before,
        "buffer backpressure must not acknowledge a frame"
    );
    assert!(
        !shell.components_have_ready_render_work(),
        "buffer backpressure must wait for a release instead of spinning"
    );

    shell
        .presentation_engine
        .testing_set_surface_buffer_backpressured("@test/buffer-retry", false);
    assert!(shell.components_have_ready_render_work());
    shell.render_components().unwrap();

    assert!(shell.components[0].parent.pending_present_damage.is_empty());
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces().len(),
        presents_before + 1,
        "the released buffer must make the retained frame eligible again"
    );
}

#[test]
fn blur_settings_clamp_into_painter_quality() {
    let defaults = blur_quality_from_settings(&mesh_core_config::BlurSettings::default());
    assert_eq!(defaults.passes, 1);
    assert_eq!(defaults.max_radius, 96.0);

    // A hand-edited settings file is the point of the store, so out-of-range
    // values clamp to what the painter supports rather than disabling blur.
    let extreme = blur_quality_from_settings(&mesh_core_config::BlurSettings {
        passes: 9,
        max_radius: -4.0,
    });
    assert_eq!(extreme.passes, mesh_core_render::MAX_BLUR_PASSES);
    assert_eq!(extreme.max_radius, 0.0);
}

// ---------------------------------------------------------------------------
// Input-region / dead-zone regression tests
//
// MESH asks the compositor for surfaces that are *larger* than their content:
// a bar reserves 200 logical pixels below itself so tooltips can paint outside
// its content box, and a popover reserves a ring for shadow/filter overshoot.
// Those pixels are transparent. If the surface's input region does not exclude
// them, the compositor routes every click over them to MESH and the windows
// underneath get a dead zone — "the shell blocks a strip under the navigation
// bar", which has been reintroduced roughly twenty times.
//
// The reserve and the input padding now come from one function
// (`surface_geometry_with_overlay_reserve`) and travel together inside
// `SurfaceConfig`/`PopupConfig`, and the backend re-derives the region from
// that padding on every commit. The tests below pin both halves: that the
// reserve is declared, and that the resulting region is content-sized.
// ---------------------------------------------------------------------------

/// The whole bug, stated once: an inflated bar surface must not take input over
/// the strip it reserved for tooltips.
#[test]
fn layer_surface_input_region_excludes_the_tooltip_overlay_reserve() {
    const CONTENT: (u32, u32) = (1920, 56);

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/bar",
        CONTENT,
        CONTENT,
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/bar".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();

    let cfg = configured_surface(&shell, "@test/bar");
    assert!(
        cfg.surface_size().1 > CONTENT.1,
        "the bar surface is expected to be inflated by the tooltip overlay reserve; \
         if that reserve is gone this test is measuring nothing: {cfg:?}"
    );

    let region = shell
        .presentation_engine
        .input_region("@test/bar")
        .expect("an inflated surface must confine its input region");
    assert_eq!(
        (region.x, region.y, region.width, region.height),
        (0, 0, CONTENT.0, CONTENT.1),
        "pointer input must stop at the content rect; every logical pixel of \
         {}x{} beyond it is a dead zone over the windows below the bar",
        cfg.surface_size().0,
        cfg.surface_size().1
    );
}

#[test]
fn first_dynamic_layer_configure_uses_measured_content_not_one_pixel_fallback() {
    const CONTENT: (u32, u32) = (1920, 56);

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/kde-navigation",
        CONTENT,
        (CONTENT.0, 1),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/kde-navigation".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();

    shell.render_components().unwrap();

    let configured_sizes = shell
        .presentation_engine
        .testing_surface_config_history()
        .iter()
        .filter(|(id, _)| id == "@test/kde-navigation")
        .map(|(_, cfg)| cfg.surface_size())
        .collect::<Vec<_>>();
    assert_eq!(
        configured_sizes,
        [(CONTENT.0, CONTENT.1 + 200)],
        "the compositor must never see the transient 1px content + 200px reserve geometry"
    );
}

/// The invariant behind the fix, checked over whatever the shell actually
/// configured rather than over one hand-built case: a surface may only be
/// inflated if it declares that same inflation as input padding.
///
/// This is the test to keep. Any future code that grows a surface — a new
/// overlay reserve, a drop-shadow margin, a resize grip — trips it unless the
/// growth is declared, which is exactly the mistake that keeps coming back.
#[test]
fn every_configured_surface_declares_its_inflation_as_input_padding() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/bar",
        (1920, 56),
        (1920, 56),
    )));
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/popover",
        (280, 164),
        (280, 164),
    )));
    for surface_id in ["@test/bar", "@test/popover"] {
        let mut emitted = shell
            .apply_request(CoreRequest::ShowSurface {
                surface_id: surface_id.into(),
            })
            .unwrap();
        shell.drain_requests(&mut emitted).unwrap();
    }
    shell.render_components().unwrap();

    let configs = shell.presentation_engine.testing_surface_configs();
    assert!(
        !configs.is_empty(),
        "no surface was configured; the assertions below would be vacuous"
    );
    for (surface_id, cfg) in configs {
        let content = shell
            .surfaces
            .get(&surface_id)
            .map(|surface| (surface.width, surface.height))
            .unwrap_or_else(|| panic!("configured surface {surface_id} has no shell record"));
        assert_eq!(
            cfg.extent.content_size(),
            content,
            "{surface_id} was configured at {}x{} for {content:?} of content, so \
             {:?} of that must be declared input padding — otherwise the \
             difference silently becomes a click dead zone",
            cfg.surface_size().0,
            cfg.surface_size().1,
            cfg.padding()
        );
    }
}

/// A toplevel's size *is* its content size, so it is never inflated and takes
/// input over its whole area. Guards the other direction: a change that starts
/// padding windows would make them unclickable at the edges.
#[test]
fn window_surface_is_not_inflated_and_takes_input_over_its_whole_area() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/window",
        (640, 480),
        (640, 480),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/window".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell
        .surfaces
        .get_mut("@test/window")
        .expect("surface registered")
        .role = mesh_core_wayland::SurfaceRole::Window;
    shell.render_components().unwrap();

    let cfg = configured_surface(&shell, "@test/window");
    assert_eq!(
        cfg.surface_size(),
        (640, 480),
        "a window is sized by its content, never inflated by an overlay reserve"
    );
    assert!(
        cfg.padding().is_zero(),
        "an uninflated surface declares no padding: {:?}",
        cfg.padding()
    );
    assert!(
        shell
            .presentation_engine
            .input_region("@test/window")
            .is_none(),
        "with nothing reserved the whole window takes input"
    );
}

fn configured_surface(shell: &Shell, surface_id: &str) -> mesh_core_presentation::SurfaceConfig {
    shell
        .presentation_engine
        .testing_surface_configs()
        .into_iter()
        .find(|(id, _)| id == surface_id)
        .unwrap_or_else(|| panic!("{surface_id} was never configured"))
        .1
}

/// A component that keeps asking to render while the last loop iteration
/// presented nothing must not keep the loop at a zero wait.
#[test]
fn ready_render_work_without_progress_backs_off_instead_of_spinning() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(MeasuredLayerGeometryComponent::new(
        "@test/no-progress",
        (80, 40),
        (80, 40),
    )));
    let mut emitted = shell
        .apply_request(CoreRequest::ShowSurface {
            surface_id: "@test/no-progress".into(),
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    shell.render_components().unwrap();
    shell
        .presentation_engine
        .testing_set_surface_configured("@test/no-progress", false);
    shell.render_components().unwrap();
    shell
        .presentation_engine
        .testing_set_surface_configured("@test/no-progress", true);
    assert!(shell.components_have_ready_render_work());
    let later = std::time::Instant::now() + Duration::from_secs(60);
    shell.next_frontend_reload_check = later;
    shell.next_theme_reload_check = later;
    shell.next_shell_settings_reload_check = later;
    shell.next_watch_reconcile = later;
    shell.next_watch_reconcile = later;

    shell.render_stalled = false;
    assert_eq!(shell.next_runtime_sleep(false), Duration::ZERO);

    shell.render_stalled = true;
    let wait = shell.next_runtime_sleep(false);
    assert!(wait > Duration::ZERO, "no progress must not spin");
    assert!(
        wait <= Duration::from_millis(16),
        "render work is retried within a frame"
    );
}

/// After a profile switch the outgoing dock's exclusive zone retires, and the
/// compositor reconfigures the new side rail taller on its own. An idle rail
/// has to take that size, or it stays short of the screen edge.
#[test]
fn idle_spanning_layer_follows_a_compositor_reconfigure() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    shell.render_components().unwrap();
    let surface_id = shell.components[0].surface_id.clone();
    shell.surfaces.get_mut(&surface_id).unwrap().height = 0;
    shell.components[0].parent.known_surface_size = Some((120, 812));
    state.lock().unwrap().surface_sizes.clear();

    shell
        .presentation_engine
        .testing_set_compositor_size(&surface_id, (120, 900));
    shell.observe_spanning_layer_configure(0);
    shell.observe_spanning_layer_configure(0);

    assert_eq!(state.lock().unwrap().surface_sizes, vec![(120, 900)]);
    assert_eq!(shell.components[0].parent.known_surface_size, Some((120, 900)));
}

#[test]
fn hiding_a_surface_releases_its_pointer_hover_and_tooltip() {
    let state = Arc::new(Mutex::new(InputSizeRecordingState::default()));
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
    shell.register_component(Box::new(InputSizeRecordingComponent::new(
        Arc::clone(&state),
        (100, 50),
    )));
    let mut shown = shell
        .set_surface_visibility_now("@test/input-size".to_string(), true)
        .unwrap();
    shell.drain_requests(&mut shown).unwrap();
    assert_eq!(state.lock().unwrap().leaves, 0);

    let mut hidden = shell
        .set_surface_visibility("@test/input-size".to_string(), false)
        .unwrap();
    shell.drain_requests(&mut hidden).unwrap();
    assert_eq!(
        state.lock().unwrap().leaves,
        1,
        "the hidden surface gets the pointer leave the compositor will not send"
    );
}

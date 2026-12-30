use super::common::*;
use super::*;

#[test]
fn component_runtime_resolves_parent_and_child_surface_targets() {
    // Proves the one-VM → parent + N child-surface plumbing: a single
    // ComponentRuntime owns a parent surface plus a synthetically injected
    // child popup surface, and the shell resolves *both* surface ids back to
    // the same component while distinguishing which target each names.
    let mut shell = Shell::new();
    let seen_events = Arc::new(Mutex::new(Vec::new()));
    shell
        .components
        .push(super::types::ComponentRuntime::new(Box::new(
            RecordingComponent::new(seen_events),
        )));

    let parent_id = "@test/recording".to_string();
    let child_id = "@test/recording#popover:0".to_string();

    // The parent target alone resolves before any child exists.
    assert_eq!(
        shell.component_target_for_surface(&parent_id),
        Some((0, super::types::TargetRef::Parent))
    );
    assert_eq!(shell.component_target_for_surface(&child_id), None);

    // Inject an auto-derived child surface (what the popover reconcile builds).
    shell.components[0]
        .children
        .push(super::types::ChildSurface {
            target: super::types::SurfaceTarget::new(
                child_id.clone(),
                mesh_core_presentation::LayerSurfaceSizePolicy::Flexible,
            ),
            kind: super::types::ChildSurfaceKind::Popover,
            node_key: "root/0/popover".to_string(),
            popover_relationship: None,
            anchor_rect: (12, 0, 40, 56),
            content_padding: (0, 0, 0, 0),
            closing_until: None,
            last_paint_generation: None,
            last_paint_exiting: None,
            last_paint_scale_bits: None,
            last_paint_content_offset: None,
            pending_present_damage: Vec::new(),
            present_deferred: false,
            paint_deferred: false,
        });

    // Both surface ids now map to the same component, each tagged with its
    // target; targets() enumerates parent first, then the child.
    assert_eq!(
        shell.component_target_for_surface(&parent_id),
        Some((0, super::types::TargetRef::Parent))
    );
    assert_eq!(
        shell.component_target_for_surface(&child_id),
        Some((0, super::types::TargetRef::Child(0)))
    );
    let target_ids: Vec<&str> = shell.components[0]
        .targets()
        .map(|target| target.surface_id.as_str())
        .collect();
    assert_eq!(target_ids, vec![parent_id.as_str(), child_id.as_str()]);

    // The child carries the originating node key + anchor rect used by the
    // popup reconcile/positioner.
    assert_eq!(shell.components[0].children[0].node_key, "root/0/popover");
    assert_eq!(shell.components[0].children[0].anchor_rect, (12, 0, 40, 56));

    // The child target is independently addressable for per-surface state.
    shell.components[0]
        .target_mut(super::types::TargetRef::Child(0))
        .force_full_present = true;
    assert!(
        shell.components[0].children[0].target.force_full_present,
        "target_mut(Child) must address the child's own render state"
    );
}

fn render_components_until_child_popup(shell: &mut Shell) {
    // Child popups stage one parent repaint with `mesh-surface-entering`
    // before the xdg_popup is created and painted.
    shell.render_components().unwrap();
    shell.render_components().unwrap();
}

#[cfg(feature = "allocation-profiling")]
#[test]
fn allocation_profiler_records_a_completed_surface_render_pass() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));
    shell
        .apply_request(CoreRequest::ToggleDebugProfiling)
        .unwrap();

    shell.render_components().unwrap();

    let snapshot = shell.build_debug_snapshot();
    let profiling = snapshot.profiling.expect("profiling enabled");
    assert!(profiling.allocation_profiling_available);
    let surface = profiling
        .surfaces
        .iter()
        .find(|surface| surface.surface_id == "@test/popover-host")
        .expect("rendered parent surface");
    let allocations = surface
        .allocations
        .as_ref()
        .expect("allocation sample for completed render pass");
    assert_eq!(allocations.sample_count, 1);
    assert!(allocations.allocation_count > 0);
    assert!(allocations.allocated_bytes > 0);
    assert_eq!(allocations.recent_samples.len(), 1);
}

#[test]
fn child_surface_reconcile_creates_popup_and_paints_subtree() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        popover_trigger: Some(super::types::PopoverTriggerReference {
            reference: "volume-button".into(),
        }),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);

    assert_eq!(shell.components[0].children.len(), 1);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let relationship = super::types::PopoverSurfaceRelationship {
        trigger_surface_id: "@test/popover-host".into(),
        trigger_reference: super::types::PopoverTriggerReference {
            reference: "volume-button".into(),
        },
        popup_surface_id: child_id.clone(),
        popup_node_key: "root/popover".into(),
    };
    assert_eq!(
        shell.components[0].children[0].popover_relationship,
        Some(relationship.clone())
    );
    assert_eq!(
        shell.components[0].children[0].target.popover_relationship,
        Some(relationship.clone())
    );
    assert_eq!(shell.popover_surface_relationships(), vec![relationship]);
    let config = shell
        .presentation_engine
        .testing_popup_config(&child_id)
        .expect("child popover should configure an xdg_popup");
    assert_eq!(config.parent_surface_id, "@test/popover-host");
    assert_eq!(config.placement.anchor_rect, (8, 10, 40, 16));
    assert_eq!(config.placement.size, (72, 32));
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .any(|surface| surface == &child_id),
        "child popup subtree should be presented separately"
    );
    assert_eq!(
        state.lock().unwrap().painted_nodes.as_slice(),
        ["root/popover"]
    );
}

#[test]
fn overflow_child_surface_uses_geometry_placement_without_popover_ownership() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        kind: super::types::ChildSurfaceKind::Overflow,
        content_padding: (4, 6, 8, 10),
        popover_trigger: Some(super::types::PopoverTriggerReference {
            reference: "should-not-own-overflow".into(),
        }),
        placement: mesh_core_elements::PopoverPlacement {
            anchor: mesh_core_elements::PopoverAnchor::Bottom,
            gravity: mesh_core_elements::PopoverGravity::Right,
            offset_x: 17,
            offset_y: 19,
            constraint_adjustment: Default::default(),
            grab: mesh_core_elements::PopoverGrab::Click,
            open_on: mesh_core_elements::PopoverOpenOn::Click,
        },
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));

    render_components_until_child_popup(&mut shell);

    let child = &shell.components[0].children[0];
    let child_id = child.target.surface_id.clone();
    assert_eq!(child.kind, super::types::ChildSurfaceKind::Overflow);
    assert!(child.popover_relationship.is_none());
    assert!(child.target.popover_relationship.is_none());

    let config = shell
        .presentation_engine
        .testing_popup_config(&child_id)
        .expect("overflow child should be configured as a popup");
    assert_eq!(
        config.placement.anchor,
        mesh_core_presentation::PopupAnchor::TopLeft
    );
    // xdg gravity is the direction the popup grows from the anchor point:
    // `top_left` drew the copy one node size up and left of the node.
    assert_eq!(
        config.placement.gravity,
        mesh_core_presentation::PopupGravity::BottomRight,
        "the copy must start at the node's top-left corner"
    );
    assert_eq!(
        config.placement.constraint,
        mesh_core_presentation::PopupConstraint {
            flip_x: false,
            flip_y: false,
            slide_x: false,
            slide_y: false,
            resize_x: false,
            resize_y: false,
        },
        "a flipped or slid copy lands beside the node it duplicates"
    );
    assert_eq!(
        config.placement.offset,
        (0, 0),
        "paint padding must not offset content geometry"
    );
    assert!(!config.grab);
    assert!(config.grab_identity.is_none());
}

/// Paper's launcher opens from a press inside the margin drawer's popup, not
/// on the bar: that press is still the click credential for the launcher's
/// grab.
#[test]
fn a_press_on_a_child_popup_authorizes_the_popover_nested_in_it() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        placement: mesh_core_elements::PopoverPlacement {
            grab: mesh_core_elements::PopoverGrab::Click,
            ..Default::default()
        },
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let drawer = shell.components[0].children[0].target.surface_id.clone();

    let identity = mesh_core_presentation::PointerButtonIdentity {
        seat_id: 1,
        serial: 42,
    };
    shell
        .presentation_engine
        .testing_push_event(mesh_core_presentation::WindowEvent::PointerButtonWithIdentity {
            surface_id: drawer.as_str().into(),
            x: 4.0,
            y: 4.0,
            button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
            pressed: true,
            identity,
        });
    shell.dispatch_wayland().unwrap();
    state.lock().unwrap().nested_node_key = Some("root/popover/launcher".into());
    render_components_until_child_popup(&mut shell);

    let launcher = shell.components[0]
        .children
        .iter()
        .find(|child| child.node_key == "root/popover/launcher")
        .expect("nested popover is created")
        .target
        .surface_id
        .clone();
    let config = shell
        .presentation_engine
        .testing_popup_config(&launcher)
        .expect("nested popover is configured");
    assert!(config.grab);
    assert_eq!(config.grab_identity, Some(identity));
}

#[test]
fn overflow_child_surface_has_no_popover_hover_bridge_or_focus_owner() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        kind: super::types::ChildSurfaceKind::Overflow,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerLeave {
            surface_id: "@test/popover-host".into(),
        },
    );
    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerLeave {
            surface_id: child_id.clone().into(),
        },
    );
    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerButton {
            surface_id: child_id.clone().into(),
            x: 10.0,
            y: 12.0,
            button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    shell.dispatch_wayland().unwrap();

    assert!(shell.pending_popover_hides.is_empty());
    assert_eq!(
        shell.keyboard_focus_surface.as_deref(),
        Some("@test/popover-host"),
        "overflow input keeps focus ownership on the parent surface"
    );
    assert!(state.lock().unwrap().child_inputs.iter().any(|(_, input)| {
        matches!(input, ComponentInput::PointerButton { pressed: true, .. })
    }));
}

#[test]
fn overflow_child_surface_tears_down_without_popover_exit_transition() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        kind: super::types::ChildSurfaceKind::Overflow,
        hide_transition_ms: 120,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    state.lock().unwrap().open = false;
    shell.render_components().unwrap();

    assert!(shell.components[0].children.is_empty());
    assert!(
        shell
            .presentation_engine
            .testing_destroyed_popups()
            .contains(&child_id)
    );
    assert!(
        state
            .lock()
            .unwrap()
            .exiting_paints
            .iter()
            .all(|exiting| !exiting),
        "geometry-owned overflow must not retain a detached exit surface"
    );
}

#[test]
fn an_overflow_child_torn_down_under_the_pointer_still_leaves_its_node() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        kind: super::types::ChildSurfaceKind::Overflow,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let node_key = shell.components[0].children[0].node_key.clone();
    state.lock().unwrap().open = false;
    shell.render_components().unwrap();
    assert!(shell.components[0].children.is_empty());
    state.lock().unwrap().child_inputs.clear();

    for surface_id in [child_id, "@test/popover-host::child::zz".into()] {
        shell.presentation_engine.testing_push_event(
            mesh_core_presentation::WindowEvent::PointerLeave {
                surface_id: surface_id.into(),
            },
        );
    }
    shell.dispatch_wayland().unwrap();

    let state = state.lock().unwrap();
    assert_eq!(state.child_inputs.len(), 1, "{:?}", state.child_inputs);
    assert_eq!(state.child_inputs[0].0, node_key);
    assert!(matches!(state.child_inputs[0].1, ComponentInput::PointerLeave));
}

/// Children paint after every parent has, so the last parent's font aliases
/// must not carry over to another component's popup.
#[test]
fn a_popup_paints_with_the_font_aliases_of_its_own_component() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let ids = ["@test/board", "@test/bar"];
    let states = ids.map(|surface_id| {
        let state = Arc::new(Mutex::new(PopoverHarnessState {
            open: true,
            ..PopoverHarnessState::default()
        }));
        let mut component = PopoverHarnessComponent::new(state.clone());
        component.surface_id = surface_id.into();
        shell.register_component(Box::new(component));
        state
    });
    shell
        .font_registry
        .set_frontend_bindings(vec![(
            ids[0].into(),
            mesh_core_resources::FontFrontendBindings {
                user_overrides: std::collections::BTreeMap::from([(
                    "brand".into(),
                    "Inter".into(),
                )]),
                ..Default::default()
            },
        )])
        .unwrap();
    render_components_until_child_popup(&mut shell);

    let revisions = [0, 1].map(|index| {
        shell.use_component_font_aliases(index);
        mesh_core_elements::TextMeasurer::revisions(&mesh_core_render::SharedTextMeasurer)
    });
    assert_ne!(revisions[0], revisions[1]);
    for (state, revision) in states.iter().zip(revisions) {
        let state = state.lock().unwrap();
        assert!(!state.child_text_revisions.is_empty());
        assert!(
            state
                .child_text_revisions
                .iter()
                .all(|seen| *seen == revision)
        );
    }
}

#[test]
fn an_overflow_copy_yields_to_a_popup_another_surface_opens() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let mut host = |surface_id: &str, open, kind| {
        let state = Arc::new(Mutex::new(PopoverHarnessState {
            open,
            kind,
            hide_transition_ms: 120,
            ..PopoverHarnessState::default()
        }));
        let mut component = PopoverHarnessComponent::new(state.clone());
        component.surface_id = surface_id.into();
        shell.register_component(Box::new(component));
        state
    };
    let _board = host("@test/board", true, super::types::ChildSurfaceKind::Overflow);
    let bar = host("@test/bar", false, super::types::ChildSurfaceKind::Popover);
    let children = |shell: &Shell| [0, 1].map(|index| shell.components[index].children.len());
    render_components_until_child_popup(&mut shell);
    assert_eq!(children(&shell), [1, 0]);

    bar.lock().unwrap().open = true;
    render_components_until_child_popup(&mut shell);
    assert_eq!(children(&shell), [0, 1], "the copy goes as the menu maps");
    render_components_until_child_popup(&mut shell);
    assert_eq!(children(&shell), [0, 1], "no copy maps over an open menu");

    bar.lock().unwrap().open = false;
    shell.render_components().unwrap();
    assert!(shell.components[1].children[0].closing_until.is_some());
    assert_eq!(children(&shell), [0, 1], "the menu's exit stays uncovered");
    shell.components[1].children[0].closing_until = Some(Instant::now());
    for _ in 0..3 {
        shell.render_components().unwrap();
    }
    assert_eq!(children(&shell), [1, 0], "the copy returns");

    for (surface_id, output) in [("@test/board", 1), ("@test/bar", 2)] {
        shell
            .presentation_engine
            .testing_set_surface_output(surface_id, output, true);
    }
    bar.lock().unwrap().open = true;
    render_components_until_child_popup(&mut shell);
    assert_eq!(
        children(&shell),
        [1, 1],
        "a menu on another output cannot be covered"
    );
}

#[test]
fn dismissed_overflow_child_is_retried_while_geometry_still_escapes() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        kind: super::types::ChildSurfaceKind::Overflow,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));

    render_components_until_child_popup(&mut shell);
    let first_child_id = shell.components[0].children[0].target.surface_id.clone();
    shell
        .presentation_engine
        .testing_push_dismissed_popup(first_child_id.clone());
    shell.render_components().unwrap();
    assert!(shell.components[0].children.is_empty());

    shell.render_components().unwrap();
    assert_eq!(shell.components[0].children.len(), 1);
    assert_eq!(
        shell.components[0].children[0].target.surface_id, first_child_id,
        "overflow keeps the parent/node owner identity when the popup is retried"
    );
}

#[test]
fn dismissed_focused_popover_restores_focus_to_its_trigger() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        popover_trigger: Some(super::types::PopoverTriggerReference {
            reference: "trigger-button".into(),
        }),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    shell.keyboard_focus_surface = Some(child_id.clone());
    shell
        .presentation_engine
        .testing_push_dismissed_popup(child_id);
    shell.render_components().unwrap();

    assert_eq!(
        shell.keyboard_focus_surface.as_deref(),
        Some("@test/popover-host"),
        "popover dismissal returns focus to the relationship's parent surface"
    );
}

#[test]
fn child_popup_recreates_after_presentation_reports_missing_surface() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    // Simulate a compositor-side popup disappearance without a separate
    // lifecycle event. The next present must invalidate the cached size so a
    // following reconcile can issue a fresh configure_popup call.
    shell
        .presentation_engine
        .testing_set_surface_missing(&child_id, true);
    state.lock().unwrap().paint_generation = Some(2);
    shell.render_components().unwrap();
    assert_eq!(
        shell.components[0].children[0].target.last_popup_size, None,
        "a missing popup must not leave the creation gate warm"
    );

    shell.render_components().unwrap();
    assert_eq!(
        shell.components[0].children[0].target.last_popup_size,
        Some((72, 32))
    );
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .filter(|surface| *surface == &child_id)
            .count()
            >= 2,
        "the popup should be presented again after recreation"
    );
}

#[test]
fn child_popup_recreates_after_parent_role_replacement() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let presents_before = shell
        .presentation_engine
        .testing_presented_surfaces()
        .iter()
        .filter(|surface| *surface == &child_id)
        .count();

    // Replacing the parent compositor role destroys its popup descendants in
    // the presentation backend. The retained child request must still cause
    // a fresh popup object and a full retained-subtree present.
    shell
        .surfaces
        .get_mut("@test/popover-host")
        .expect("popover host surface should be registered")
        .role = mesh_core_wayland::SurfaceRole::Window;
    shell.render_components().unwrap();

    assert!(
        shell
            .presentation_engine
            .testing_popup_config(&child_id)
            .is_some(),
        "parent role replacement must not leave the child popup absent"
    );
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .filter(|surface| *surface == &child_id)
            .count()
            > presents_before,
        "the recreated popup must receive a retained-subtree present"
    );
}

#[test]
fn child_popup_retries_after_rejected_reposition() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let presents_before = shell
        .presentation_engine
        .testing_presented_surfaces()
        .iter()
        .filter(|surface| *surface == &child_id)
        .count();

    // A real v1/v2 compositor rejects xdg_popup.reposition. Model that
    // rejection after the popup has already been created; the shell must drop
    // the stale role and retry the requested placement as a fresh popup.
    shell
        .presentation_engine
        .testing_fail_next_popup_configure("reposition rejected by compositor");
    state.lock().unwrap().anchor_rect = (24, 18, 40, 16);
    shell.render_components().unwrap();
    assert!(
        shell.components[0].children.is_empty(),
        "a rejected reposition must remove the unusable popup role"
    );

    // Child creation preserves the normal entrance transition: the first
    // retry schedules the subtree, and the following pass maps it.
    shell.render_components().unwrap();
    shell.render_components().unwrap();
    assert!(
        shell
            .presentation_engine
            .testing_popup_config(&child_id)
            .is_some(),
        "the next scheduled render must recreate the popup"
    );
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .filter(|surface| *surface == &child_id)
            .count()
            > presents_before,
        "the recreated popup must be presented"
    );
}

#[test]
fn promoting_an_embedded_child_replaces_its_popup_with_a_toplevel() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let paints_before = state.lock().unwrap().painted_nodes.len();

    shell
        .apply_request(CoreRequest::SetChildSurfaceRole {
            surface_id: "@test/popover-host".into(),
            node_key: "root/popover".into(),
            role: mesh_core_wayland::SurfaceRole::Window,
        })
        .unwrap();

    assert_eq!(
        state.lock().unwrap().kind,
        super::types::ChildSurfaceKind::Window
    );
    assert_eq!(
        shell.presentation_engine.testing_destroyed_popups(),
        [child_id.clone()]
    );

    render_components_until_child_popup(&mut shell);

    assert_eq!(shell.components[0].children.len(), 1);
    let child = &shell.components[0].children[0];
    assert_eq!(child.target.surface_id, child_id);
    assert_eq!(child.kind, super::types::ChildSurfaceKind::Window);
    assert!(child.target.popup_parent_surface.is_none());
    assert!(
        shell
            .presentation_engine
            .testing_popup_config(&child_id)
            .is_none()
    );
    let (_, config) = shell
        .presentation_engine
        .testing_surface_configs()
        .into_iter()
        .find(|(surface_id, _)| surface_id == &child_id)
        .expect("promoted child should configure an xdg_toplevel");
    assert_eq!(config.role, mesh_core_wayland::SurfaceRole::Window);
    assert_eq!(config.surface_size(), (72, 32));
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .any(|surface| surface == &child_id)
    );
    assert!(state.lock().unwrap().painted_nodes.len() > paints_before);
}

#[test]
fn closing_a_promoted_child_demotes_it_without_tearing_down_the_component() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let mut emitted = shell
        .apply_request(CoreRequest::SetChildSurfaceRole {
            surface_id: "@test/popover-host".into(),
            node_key: "root/popover".into(),
            role: mesh_core_wayland::SurfaceRole::Window,
        })
        .unwrap();
    shell.drain_requests(&mut emitted).unwrap();
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    shell
        .presentation_engine
        .testing_push_close_request(child_id.clone());
    shell.render_components().unwrap();

    assert_eq!(
        state.lock().unwrap().kind,
        super::types::ChildSurfaceKind::Popover
    );
    assert!(shell.components.iter().any(|runtime| {
        runtime.surface_id == "@test/popover-host" && runtime.children.is_empty()
    }));
    assert_eq!(
        shell.presentation_engine.testing_destroyed_surfaces(),
        [child_id.clone()]
    );

    render_components_until_child_popup(&mut shell);
    assert_eq!(shell.components[0].children[0].target.surface_id, child_id);
    assert_eq!(
        shell.components[0].children[0].kind,
        super::types::ChildSurfaceKind::Popover
    );
    assert!(
        shell
            .presentation_engine
            .testing_popup_config(&child_id)
            .is_some()
    );
}

#[test]
fn child_surface_presents_full_damage_every_frame() {
    // `paint_child_surface` clears and fully repaints the child buffer each
    // frame, so every child present must report full-surface damage —
    // anything narrower leaves stale pixels in the compositor and freezes
    // popover enter/exit transitions.
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    shell.render_components().unwrap();

    let child_damage = shell
        .presentation_engine
        .testing_presented_damage()
        .iter()
        .filter(|(surface, _)| surface == &child_id)
        .map(|(_, damage)| damage.as_slice())
        .collect::<Vec<_>>();
    assert!(!child_damage.is_empty(), "child popup should be presented");
    assert!(
        child_damage
            .iter()
            .all(|damage| damage.len() == 1 && damage[0].x == 0 && damage[0].y == 0),
        "every child popup present should carry full-surface damage, got {child_damage:?}"
    );
}

#[test]
fn child_surface_forwards_retained_local_damage_to_presentation() {
    let sparse_damage = mesh_core_render::DamageRect {
        x: 11,
        y: 7,
        width: 9,
        height: 5,
    };
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(1),
        present_damage: Some(vec![sparse_damage]),
        ..Default::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    state.lock().unwrap().paint_generation = Some(2);
    shell.render_components().unwrap();

    let (_, damage) = shell
        .presentation_engine
        .testing_presented_damage()
        .iter()
        .rev()
        .find(|(surface, _)| surface == &child_id)
        .expect("changed child popup should be presented");
    assert_eq!(damage, &[sparse_damage]);
}

#[test]
fn child_surface_reuses_buffer_for_unchanged_authoritative_generation() {
    if mesh_core_frontend_runtime::component::testing::isolate_frame_test(
        "shell::tests::child_surface::child_surface_reuses_buffer_for_unchanged_authoritative_generation",
    ) {
        return;
    }
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(7),
        ..Default::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(Arc::clone(&state))));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let paints_before = state.lock().unwrap().painted_nodes.len();
    let presents_before = shell
        .presentation_engine
        .testing_presented_surfaces()
        .iter()
        .filter(|surface| *surface == &child_id)
        .count();

    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().painted_nodes.len(), paints_before);
    assert_eq!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .filter(|surface| *surface == &child_id)
            .count(),
        presents_before
    );

    state.lock().unwrap().paint_generation = Some(8);
    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().painted_nodes.len(), paints_before + 1);
    assert_eq!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .iter()
            .filter(|surface| *surface == &child_id)
            .count(),
        presents_before + 1
    );
}

#[test]
fn child_surface_reconcile_removes_closed_popover() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    state.lock().unwrap().open = false;
    shell.render_components().unwrap();

    assert!(shell.components[0].children.is_empty());
    assert!(
        shell
            .presentation_engine
            .testing_destroyed_popups()
            .contains(&child_id)
    );
    assert!(!shell.core.surfaces.contains_key(&child_id));
    assert!(shell.component_target_for_surface(&child_id).is_none());
}

#[test]
fn hiding_parent_surface_destroys_child_popups_and_clears_child_keyboard_focus() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    shell.keyboard_focus_surface = Some(child_id.clone());

    shell
        .set_surface_visibility_now("@test/popover-host".to_string(), false)
        .unwrap();

    assert!(shell.components[0].children.is_empty());
    assert!(
        shell
            .presentation_engine
            .testing_destroyed_popups()
            .contains(&child_id)
    );
    assert!(!shell.core.surfaces.contains_key(&child_id));
    assert!(!shell.surfaces.contains_key(&child_id));
    assert!(shell.component_target_for_surface(&child_id).is_none());
    assert_eq!(shell.keyboard_focus_surface, None);
}

#[test]
fn child_surface_reconcile_plays_exit_transition_before_teardown() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        hide_transition_ms: 120,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    state.lock().unwrap().open = false;
    shell.render_components().unwrap();

    // The child popup should still be alive and repainted with the exiting
    // class so its own CSS exit transition (opacity/transform) can animate,
    // instead of being torn down the instant `open` flips false.
    assert_eq!(
        shell.components[0].children.len(),
        1,
        "closing popover should stay mounted for its exit transition"
    );
    assert!(shell.components[0].children[0].closing_until.is_some());
    assert!(
        !shell
            .presentation_engine
            .testing_destroyed_popups()
            .contains(&child_id)
    );
    assert_eq!(
        state.lock().unwrap().exiting_paints.last(),
        Some(&true),
        "the closing repaint pass should mark the popover subtree as exiting"
    );

    // Simulate the exit-transition deadline having elapsed.
    shell.components[0].children[0].closing_until = Some(Instant::now() - Duration::from_millis(1));
    shell.render_components().unwrap();

    assert!(shell.components[0].children.is_empty());
    assert!(
        shell
            .presentation_engine
            .testing_destroyed_popups()
            .contains(&child_id)
    );
}

#[test]
fn a_popover_destroyed_mid_exit_leaves_the_other_closing_popover_painting() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        hide_transition_ms: 120,
        nested_node_key: Some("root/popover/submenu".into()),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    assert_eq!(shell.components[0].children.len(), 2);

    {
        let mut state = state.lock().unwrap();
        state.open = false;
        state.missing_nodes = vec!["root/popover".into()];
        state.painted_nodes.clear();
    }
    shell.render_components().unwrap();

    let remaining: Vec<&str> = shell.components[0]
        .children
        .iter()
        .map(|child| child.node_key.as_str())
        .collect();
    assert_eq!(remaining, ["root/popover/submenu"]);
    assert_eq!(state.lock().unwrap().painted_nodes, ["root/popover/submenu"]);
}

fn shell_with_popover_and_sibling(state: &Arc<Mutex<PopoverHarnessState>>) -> Shell {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    shell.register_component(Box::new(PopoverHarnessComponent {
        surface_id: "@test/sibling".into(),
        state: Arc::new(Mutex::new(PopoverHarnessState {
            open: false,
            ..PopoverHarnessState::default()
        })),
    }));
    shell
}

fn has_runtime_issue(shell: &Shell, module_id: &str, text: &str) -> bool {
    shell
        .diagnostics
        .snapshot()
        .iter()
        .flat_map(|module| module.instances.iter())
        .flat_map(|instance| instance.issues.iter())
        .any(|issue| issue.module_id == module_id && issue.message.contains(text))
}

#[test]
fn an_oversized_popover_fails_its_component_and_keeps_the_shell_running() {
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        content_size: (20_000, 20_000),
        ..PopoverHarnessState::default()
    }));
    let mut shell = shell_with_popover_and_sibling(&state);

    for _ in 0..4 {
        shell.render_components().expect("one popover must not end the shell");
    }

    assert!(shell.components[0].quarantined);
    assert_eq!(shell.components[1].failure_count, 0);
    assert!(has_runtime_issue(&shell, "@test/popover-host", "buffer allocation rejected"));
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .contains(&"@test/sibling".to_string())
    );
}

#[test]
fn an_oversized_surface_fails_its_component_and_keeps_the_shell_running() {
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        open: false,
        surface_size: (20_000, 20_000),
        ..PopoverHarnessState::default()
    }));
    let mut shell = shell_with_popover_and_sibling(&state);

    shell.render_components().expect("one surface must not end the shell");

    assert_eq!(shell.components[0].failure_count, 1);
    assert!(has_runtime_issue(&shell, "@test/popover-host", "buffer allocation rejected"));
    assert!(
        shell
            .presentation_engine
            .testing_presented_surfaces()
            .contains(&"@test/sibling".to_string())
    );
}

#[test]
fn a_present_without_buffer_budget_fails_its_component_and_keeps_the_shell_running() {
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        open: false,
        ..PopoverHarnessState::default()
    }));
    let mut shell = shell_with_popover_and_sibling(&state);
    shell
        .presentation_engine
        .testing_fail_next_present_allocation("SHM pool budget exceeded");

    shell.render_components().expect("one present must not end the shell");

    assert_eq!(shell.components[0].failure_count, 1);
    assert!(has_runtime_issue(&shell, "@test/popover-host", "SHM pool budget exceeded"));
    assert_eq!(
        shell.presentation_engine.testing_presented_surfaces(),
        ["@test/sibling"]
    );
}

#[test]
fn compositor_dismissal_mid_exit_clears_the_closing_key() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        hide_transition_ms: 120,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    state.lock().unwrap().open = false;
    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().closing_keys, ["root/popover"]);

    shell
        .presentation_engine
        .testing_push_dismissed_popup(child_id);
    shell.render_components().unwrap();
    shell.render_components().unwrap();

    assert!(shell.components[0].children.is_empty());
    assert!(
        state.lock().unwrap().closing_keys.is_empty(),
        "a popover destroyed mid-exit must not keep its subtree exiting"
    );
}

#[test]
fn child_surface_reopen_cancels_pending_exit_transition() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        hide_transition_ms: 120,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    state.lock().unwrap().open = false;
    shell.render_components().unwrap();
    assert!(shell.components[0].children[0].closing_until.is_some());

    // Reopening before the grace period elapses should cancel the exit and
    // resume normal (non-exiting) repaints.
    state.lock().unwrap().open = true;
    shell.render_components().unwrap();

    assert_eq!(shell.components[0].children.len(), 1);
    assert!(shell.components[0].children[0].closing_until.is_none());
    assert_eq!(state.lock().unwrap().exiting_paints.last(), Some(&false));
}

#[test]
fn deferring_and_cancelling_a_child_hide_preserves_parent_animations() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    state.lock().unwrap().surface_exits.clear();

    shell.hide_popover(child_id.clone(), true).unwrap();
    assert!(shell.pending_popover_hides.contains_key(&child_id));
    assert!(state.lock().unwrap().surface_exits.is_empty());
    assert!(shell.cancel_pending_popover_hide(&child_id));
    assert!(state.lock().unwrap().surface_exits.is_empty());
}

#[test]
fn deferring_and_cancelling_a_top_level_popover_hide_clears_its_exit() {
    let mut shell = Shell::new();
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    shell.components[0].parent.popup_parent_surface = Some("@test/anchor".into());
    let id = shell.components[0].parent.surface_id.clone();
    state.lock().unwrap().surface_exits.clear();

    let leave = |shell: &mut Shell| {
        shell.core.surfaces.get_mut(&id).unwrap().closing_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
    };
    leave(&mut shell);
    shell.hide_popover(id.clone(), true).unwrap();
    assert_eq!(state.lock().unwrap().surface_exits, [false]);
    leave(&mut shell);
    assert!(shell.cancel_pending_popover_hide(&id));
    assert_eq!(state.lock().unwrap().surface_exits, [false, false]);

    // One that is not leaving is not told again, which would replay its entrance.
    shell.hide_popover(id.clone(), true).unwrap();
    assert!(shell.cancel_pending_popover_hide(&id));
    assert_eq!(state.lock().unwrap().surface_exits, [false, false]);
}

#[test]
fn parent_pointer_leave_defers_child_popover_close() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerLeave {
            surface_id: "@test/popover-host".into(),
        },
    );
    shell.dispatch_wayland().unwrap();

    assert!(
        shell.pending_popover_hides.contains_key(&child_id),
        "leaving the parent trigger surface should arm a bridge hide for its child popup"
    );

    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerMove {
            surface_id: child_id.clone().into(),
            x: 4.0,
            y: 4.0,
        },
    );
    shell.dispatch_wayland().unwrap();

    assert!(
        !shell.pending_popover_hides.contains_key(&child_id),
        "entering the promoted child popup should cancel the bridge hide"
    );
}

#[test]
fn parent_to_child_pointer_crossing_keeps_parent_surface_size() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    state.lock().unwrap().surface_sizes.clear();
    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerLeave {
            surface_id: "@test/popover-host".into(),
        },
    );
    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerMove {
            surface_id: child_id.clone().into(),
            x: 4.0,
            y: 4.0,
        },
    );

    shell.dispatch_wayland().unwrap();

    let state = state.lock().unwrap();
    assert!(
        state
            .child_inputs
            .iter()
            .any(|(_, input)| matches!(input, ComponentInput::PointerMove { .. }))
    );
    assert_eq!(
        state.surface_sizes,
        vec![(120, 36)],
        "child popup input must not resize the parent component to the child surface"
    );
    assert!(!shell.pending_popover_hides.contains_key(&child_id));
}

#[test]
fn child_popover_hover_bridge_deadline_synthesizes_pointer_leave() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerLeave {
            surface_id: "@test/popover-host".into(),
        },
    );
    shell.dispatch_wayland().unwrap();
    shell
        .pending_popover_hides
        .insert(child_id.clone(), Instant::now() - Duration::from_millis(1));

    shell.complete_due_surface_transitions().unwrap();

    let inputs = &state.lock().unwrap().child_inputs;
    assert!(
        inputs.iter().any(|(node_key, input)| {
            node_key == "root/popover" && matches!(input, ComponentInput::PointerLeave)
        }),
        "bridge deadline should route PointerLeave into the child popup component"
    );
    assert!(
        !shell.pending_popover_hides.contains_key(&child_id),
        "bridge deadline should drain the pending hide"
    );
}

#[test]
fn dismissed_popup_drain_removes_child_surface() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));

    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    shell
        .presentation_engine
        .testing_push_dismissed_popup(child_id.clone());
    shell.render_components().unwrap();

    assert!(shell.components[0].children.is_empty());
    assert!(!shell.core.surfaces.contains_key(&child_id));
    assert!(shell.component_target_for_surface(&child_id).is_none());

    {
        let mut state = state.lock().unwrap();
        state.open = false;
    }
    shell.render_components().unwrap();
    {
        let mut state = state.lock().unwrap();
        state.open = true;
    }
    render_components_until_child_popup(&mut shell);
    assert_eq!(
        shell.components[0].children.len(),
        1,
        "a later close/open cycle should create a fresh popup"
    );
}

#[test]
fn child_surface_input_routes_to_local_child_handler_and_profiles() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    shell
        .apply_request(CoreRequest::ToggleDebugProfiling)
        .unwrap();
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();

    shell
        .presentation_engine
        .testing_push_event(mesh_core_presentation::WindowEvent::Scroll {
            surface_id: child_id.clone().into(),
            x: 6.0,
            y: 7.0,
            dx: 0.0,
            dy: -1.0,
        });
    shell.presentation_engine.testing_push_event(
        mesh_core_presentation::WindowEvent::PointerButton {
            surface_id: child_id.clone().into(),
            x: 10.0,
            y: 12.0,
            button: mesh_core_presentation::PRIMARY_POINTER_BUTTON,
            pressed: true,
        },
    );
    shell.dispatch_wayland().unwrap();

    let inputs = &state.lock().unwrap().child_inputs;
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].0, "root/popover");
    assert!(matches!(
        inputs[0].1,
        ComponentInput::Scroll {
            x: 6.0,
            y: 7.0,
            dx: 0.0,
            dy: -1.0
        }
    ));
    assert_eq!(inputs[1].0, "root/popover");
    assert!(matches!(
        inputs[1].1,
        ComponentInput::PointerButton {
            button: 0x110,
            x: 10.0,
            y: 12.0,
            pressed: true
        }
    ));
    let snapshot = shell.build_debug_snapshot();
    let child_surface = snapshot
        .profiling
        .expect("profiling should be enabled")
        .surfaces
        .into_iter()
        .find(|surface| surface.surface_id == child_id)
        .expect("child input should be profiled against the popup surface");
    assert!(child_surface.stages.iter().any(|stage| {
        stage.stage == mesh_core_debug::ProfilingStage::InputHandling && stage.sample_count >= 2
    }));
}

/// The same rule one level down: a popover's `xdg_popup` buffer is padded for
/// descendant shadow/filter overshoot, and clicks over that transparent ring
/// must reach whatever is behind the popover rather than being swallowed by it.
#[test]
fn child_popup_input_region_excludes_the_shadow_overshoot_ring() {
    const CONTENT: (u32, u32) = (72, 32);
    const PADDING: (u32, u32, u32, u32) = (24, 8, 24, 40);

    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        content_padding: PADDING,
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state)));

    render_components_until_child_popup(&mut shell);

    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let config = shell
        .presentation_engine
        .testing_popup_config(&child_id)
        .expect("child popover configures an xdg_popup");
    assert_eq!(
        config.placement.size,
        (
            CONTENT.0 + PADDING.0 + PADDING.2,
            CONTENT.1 + PADDING.1 + PADDING.3
        ),
        "the popup buffer is the content plus its overshoot ring"
    );

    let region = shell
        .presentation_engine
        .input_region(&child_id)
        .expect("a padded popup must confine its input region");
    assert_eq!(
        (region.x, region.y, region.width, region.height),
        (PADDING.0, PADDING.1, CONTENT.0, CONTENT.1),
        "input stops at the visible popover content, not at the padded buffer"
    );
}

#[test]
fn popup_frame_painted_before_its_configure_presents_without_repainting() {
    check_preconfigured_popup(false);
}

#[test]
fn a_resource_change_before_configure_replaces_the_popup_frame_before_submission() {
    check_preconfigured_popup(true);
}

fn check_preconfigured_popup(resources_replaced: bool) {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(1),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    let parent_id = shell.components[0].surface_id.clone();
    let child_id = format!(
        "{parent_id}::child::{}",
        "root/popover"
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    shell
        .presentation_engine
        .testing_set_surface_configured(&child_id, false);
    render_components_until_child_popup(&mut shell);
    assert_eq!(shell.components[0].children.len(), 1);
    assert_eq!(state.lock().unwrap().painted_nodes.len(), 1);
    assert!(shell.components[0].children[0].present_deferred);
    assert!(
        !shell
            .presentation_engine
            .testing_presented_surfaces()
            .contains(&child_id)
    );

    let child = &mut shell.components[0].children[0];
    if resources_replaced {
        child.target.last_paint_resource_revision = Some(0);
    }
    let cached = child.target.last_paint_resource_revision.unwrap();
    let paints = state.lock().unwrap().painted_nodes.len();
    shell
        .presentation_engine
        .testing_set_surface_configured(&child_id, true);
    shell.render_components().unwrap();
    let submissions = shell
        .presentation_engine
        .testing_presented_surfaces()
        .iter()
        .filter(|id| **id == child_id)
        .count();
    assert_eq!(
        submissions, 1,
        "only a frame with current resources should reach the compositor"
    );
    let child = &shell.components[0].children[0];
    assert!(!child.present_deferred);
    let submitted = child.target.last_paint_resource_revision.unwrap();
    assert_ne!(submitted, 0);
    assert_eq!(
        state.lock().unwrap().painted_nodes.len(),
        paints + usize::from(cached != submitted),
        "reuse the popup unless the resource registry changed"
    );
}

// Other shells can publish an icon registry while this test runs. A new
// revision legitimately wakes any unblocked target still using the old one.
fn assert_no_paint_due_except_registry_changes(shell: &Shell) {
    let expected = |revision| {
        shell.components[0].targets().any(|target| {
            let id = target.surface_id.as_str();
            target.last_paint_resource_revision.is_some_and(|painted| painted != revision)
                && !shell.presentation_engine.surface_waiting_for_frame_callback(id)
                && !shell.presentation_engine.surface_waiting_for_buffer_release(id)
        })
    };
    let before = mesh_core_resources::resource_revision();
    let ready = shell.components_have_ready_render_work();
    let after = mesh_core_resources::resource_revision();
    assert!(
        ready == expected(before) || ready == expected(after),
        "unexpected render readiness {ready} at resource revisions {before}..={after}"
    );
}

#[test]
fn a_change_made_while_a_popup_waits_for_its_frame_is_painted_afterwards() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(1),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let paints = || state.lock().unwrap().painted_nodes.len();

    for (generation, buffer_blocked) in [(2, false), (3, true)] {
        let engine = &mut shell.presentation_engine;
        engine.testing_set_surface_frame_pending(&child_id, !buffer_blocked);
        engine.testing_set_surface_buffer_backpressured(&child_id, buffer_blocked);
        let before = paints();
        {
            // One keystroke: a single parent render, then nothing to do.
            let mut state = state.lock().unwrap();
            state.paint_generation = Some(generation);
            state.clean = false;
        }
        shell.render_components().unwrap();
        state.lock().unwrap().clean = true;
        let renders = state.lock().unwrap().render_calls;
        shell.render_components().unwrap();
        assert_eq!(paints(), before, "the popup still owns its last frame");
        assert_no_paint_due_except_registry_changes(&shell);

        let engine = &mut shell.presentation_engine;
        engine.testing_set_surface_frame_pending(&child_id, false);
        engine.testing_set_surface_buffer_backpressured(&child_id, false);
        assert!(shell.components_have_ready_render_work());
        shell.render_components().unwrap();
        assert_eq!(paints(), before + 1, "no further input is needed");
        assert_eq!(state.lock().unwrap().render_calls, renders);
        assert_no_paint_due_except_registry_changes(&shell);
    }
}

#[test]
fn ready_child_keeps_painting_while_parent_waits_for_compositor() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let parent_id = shell.components[0].surface_id.clone();
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    for buffer_blocked in [false, true] {
        shell
            .presentation_engine
            .testing_set_surface_frame_pending(&parent_id, !buffer_blocked);
        shell
            .presentation_engine
            .testing_set_surface_buffer_backpressured(&parent_id, buffer_blocked);
        for _ in 0..4 {
            let before = state.lock().unwrap().painted_nodes.len();
            assert!(shell.components_have_ready_render_work());
            shell.render_components().unwrap();
            assert_eq!(state.lock().unwrap().painted_nodes.len(), before + 1);
            assert!(
                shell
                    .presentation_engine
                    .testing_presented_surfaces()
                    .iter()
                    .any(|id| id == &child_id)
            );
        }
    }
}

/// The parent can render, and clear the component's dirty state, while the
/// compositor still holds the popup's last frame.
#[test]
fn popup_skipped_while_stale_repaints_once_the_compositor_releases_it() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(1),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    let painted = state.lock().unwrap().painted_nodes.len();

    shell
        .presentation_engine
        .testing_set_surface_frame_pending(&child_id, true);
    state.lock().unwrap().paint_generation = Some(2);
    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().painted_nodes.len(), painted);

    state.lock().unwrap().clean = true;
    assert_no_paint_due_except_registry_changes(&shell);
    let renders = state.lock().unwrap().render_calls;
    shell
        .presentation_engine
        .testing_set_surface_frame_pending(&child_id, false);
    assert!(shell.components_have_ready_render_work());
    shell.render_components().unwrap();
    assert_eq!(state.lock().unwrap().painted_nodes.len(), painted + 1);
    assert_eq!(
        state.lock().unwrap().render_calls,
        renders,
        "the parent is not rendered again"
    );
    assert_no_paint_due_except_registry_changes(&shell);
}

#[test]
fn a_resource_change_waits_for_the_popup_owning_the_stale_frame() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState {
        paint_generation: Some(1),
        ..PopoverHarnessState::default()
    }));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    for buffer_blocked in [false, true] {
        let engine = &mut shell.presentation_engine;
        engine.testing_set_surface_frame_pending(&child_id, !buffer_blocked);
        engine.testing_set_surface_buffer_backpressured(&child_id, buffer_blocked);
        let paints = state.lock().unwrap().painted_nodes.len();
        state.lock().unwrap().clean = true;
        // A registry replacement invalidates the last frames of both targets.
        // The parent can refresh immediately, while the child is still busy.
        shell.components[0].parent.last_paint_resource_revision = Some(0);
        shell.components[0].children[0].target.last_paint_resource_revision = Some(0);
        assert!(shell.components_have_ready_render_work());
        state.lock().unwrap().clean = false;
        shell.render_components().unwrap();
        state.lock().unwrap().animation_child_only = true;
        assert_no_paint_due_except_registry_changes(&shell);
        state.lock().unwrap().animation_child_only = false;
        state.lock().unwrap().clean = true;
        assert_eq!(state.lock().unwrap().painted_nodes.len(), paints);
        assert_no_paint_due_except_registry_changes(&shell);

        let engine = &mut shell.presentation_engine;
        engine.testing_set_surface_frame_pending(&child_id, false);
        engine.testing_set_surface_buffer_backpressured(&child_id, false);
        assert!(shell.components_have_ready_render_work());
        state.lock().unwrap().clean = false;
        shell.render_components().unwrap();
        assert_eq!(state.lock().unwrap().painted_nodes.len(), paints + 1);
    }
}

#[test]
fn popup_animation_waits_for_its_target_even_when_parent_is_ready() {
    let mut shell = Shell::new();
    shell.presentation_engine =
        mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
    let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
    shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
    render_components_until_child_popup(&mut shell);
    let child_id = shell.components[0].children[0].target.surface_id.clone();
    for buffer_blocked in [false, true] {
        shell
            .presentation_engine
            .testing_set_surface_frame_pending(&child_id, !buffer_blocked);
        shell
            .presentation_engine
            .testing_set_surface_buffer_backpressured(&child_id, buffer_blocked);
        state.lock().unwrap().animation_child_only = true;
        let before = state.lock().unwrap().render_calls;
        for _ in 0..4 {
            assert_no_paint_due_except_registry_changes(&shell);
            shell.render_components().unwrap();
        }
        assert_eq!(state.lock().unwrap().render_calls, before);
        // New input/script dirt must still prepare the tree and reconcile children.
        state.lock().unwrap().animation_child_only = false;
        assert!(shell.components_have_ready_render_work());
        shell.render_components().unwrap();
        assert!(state.lock().unwrap().render_calls > before);
        state.lock().unwrap().animation_child_only = true;
        shell
            .presentation_engine
            .testing_set_surface_frame_pending(&child_id, false);
        shell
            .presentation_engine
            .testing_set_surface_buffer_backpressured(&child_id, false);
        assert!(shell.components_have_ready_render_work());
        let painted = state.lock().unwrap().painted_nodes.len();
        shell.render_components().unwrap();
        assert_eq!(state.lock().unwrap().painted_nodes.len(), painted + 1);
    }
}

#[test]
#[ignore = "release-only blocked popup preparation benchmark"]
fn blocked_popup_animation_preparation_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    for run in 0..3 {
        for gated in [false, true] {
            let mut shell = Shell::new();
            shell.presentation_engine =
                mesh_core_presentation::PresentationEngine::testing_with_popup_support(true);
            let state = Arc::new(Mutex::new(PopoverHarnessState::default()));
            shell.register_component(Box::new(PopoverHarnessComponent::new(state.clone())));
            render_components_until_child_popup(&mut shell);
            let child_id = shell.components[0].children[0].target.surface_id.clone();
            shell
                .presentation_engine
                .testing_set_surface_frame_pending(&child_id, true);
            state.lock().unwrap().animation_child_only = gated;
            let before = state.lock().unwrap().render_calls;
            let started = Instant::now();
            for _ in 0..100 {
                shell.render_components().unwrap();
            }
            let elapsed = started.elapsed();
            let calls = state.lock().unwrap().render_calls - before;
            assert_eq!(calls, if gated { 0 } else { 100 });
            eprintln!(
                "blocked popup: run={run} gated={gated} 100 frames {elapsed:?} preparations={calls}"
            );
        }
    }
}

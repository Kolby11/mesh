use super::*;

fn transition_test_tree(property: mesh_core_elements::TransitionProperties) -> WidgetNode {
    let mut node = event_node("box", "root/0", 0.0, 0.0, 100.0, 20.0, &[]);
    std::sync::Arc::make_mut(&mut node.computed_style.transitions)[0] = mesh_core_elements::TransitionStyle {
        duration_ms: 100,
        properties: property,
        ..mesh_core_elements::TransitionStyle::default()
    };
    root_with(vec![node])
}

#[test]
fn navigation_volume_slider_handler_error_records_diagnostic_and_keeps_last_tree() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
function onVolumeChange(value)
    error("slider handler error")
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "slider",
        "root/0",
        0.0,
        0.0,
        100.0,
        20.0,
        &[("change", "onVolumeChange")],
    )]));
    component.dirty = false;

    let theme = default_theme();
    let requests = component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 50.0,
                y: 10.0,
                pressed: true,
            },
        )
        .unwrap();

    assert!(requests.is_empty());
    assert!(
        component.last_tree.is_some(),
        "last successfully rendered tree should remain available after slider handler error"
    );
    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert_eq!(diagnostics.error_count(), 1);
}

#[test]
fn completed_transition_keeps_final_sample_in_retained_dirty_roots() {
    use mesh_core_animation::transition::AnimatableStyle;
    let mut component = test_frontend_component("<template><box /></template>");
    let mut tree = transition_test_tree(mesh_core_elements::TransitionProperties {
        opacity: true,
        ..mesh_core_elements::TransitionProperties::none()
    });
    let child = &mut tree.children[0];
    child.computed_style.opacity = 0.1;
    let previous = AnimatableStyle::from_node(child);
    child.computed_style.opacity = 0.9;
    let id = child.id;
    assert!(component.transitions.step_node(
        id,
        child,
        previous,
        std::time::Instant::now() - std::time::Duration::from_secs(1)
    ));
    component.retained_tree.update(&tree);
    let before = component.retained_tree.generation();
    let dirty = component.apply_style_animations_with_previous(
        &mut tree,
        &HashMap::new(),
        &component.surface_css_props(),
    );
    assert!(!component.transitions.has_active(std::time::Instant::now()));
    assert_eq!(tree.children[0].computed_style.opacity, 0.9);
    assert!(
        dirty.contains(&id),
        "the completed animation still changed its last sample"
    );
    component
        .retained_tree
        .update_for_dirty_roots(&tree, &dirty);
    assert!(component.retained_tree.generation() > before);
    assert_eq!(component.retained_tree.render_dirty().opacity, 1);
}

#[test]
fn animation_transition_dirty_uses_visual_repaint_for_paint_only_changes() {
    let mut component = test_frontend_component("<template><box /></template>");
    let mut previous = transition_test_tree(mesh_core_elements::TransitionProperties {
        opacity: true,
        ..mesh_core_elements::TransitionProperties::none()
    });
    previous.children[0].computed_style.opacity = 0.1;

    let mut next = previous.clone();
    next.children[0].computed_style.opacity = 0.9;

    component.last_tree = Some(previous);
    component.dirty = false;
    component.style_only_dirty = false;
    component.dirty_types = ComponentDirtyFlags::empty();
    component.apply_style_animations(&mut next);

    let (requires_tree_rebuild, can_use_retained_path, flags, _) = component.take_dirty_for_paint();
    assert!(!requires_tree_rebuild);
    assert!(can_use_retained_path);
    assert!(flags.contains(ComponentDirtyFlags::STYLE));
    assert!(flags.contains(ComponentDirtyFlags::PAINT));
    assert!(!flags.contains(ComponentDirtyFlags::LAYOUT));
}

#[test]
fn hover_transitions_an_inherited_icon_axis_in_the_retained_frame() {
    let mut component = test_frontend_component(
        r#"
<template>
  <row><button class="target" aria-label="Volume"><icon name="audio-volume-high" /></button></row>
</template>
<style>
row { width: 120px; height: 80px; }
.target { width: 60px; height: 40px; background: #48a; --icon-fill: 0; }
.target:hover { --icon-fill: 1; }
icon { width: 20px; height: 20px; transition: --icon-fill 2s linear; }
</style>
"#,
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 80);
    let mut buffer = PixelBuffer::new(120, 80);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let icon = first_node_by_tag(component.last_tree.as_ref().unwrap(), "icon").unwrap();
    assert_eq!(icon.computed_style.icon_fill, Some(0.0));
    assert!(icon.computed_style.transitions[0].properties.animates_icon_fill());

    let button = first_node_by_class(component.last_tree.as_ref().unwrap(), "target").unwrap();
    let x = button.layout.x + button.layout.width / 2.0;
    let y = button.layout.y + button.layout.height / 2.0;
    component
        .handle_input(&theme, 120, 80, ComponentInput::PointerMove { x, y })
        .unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();

    let tree = component.last_tree.as_ref().unwrap();
    let button = first_node_by_class(tree, "target").unwrap();
    assert!(button.state.contains(mesh_core_elements::NodeState::HOVERED));
    let icon = first_node_by_tag(tree, "icon").unwrap();
    assert!(component.transitions.contains_key(icon.id));
    let frame = component.last_frame_snapshot.as_ref().unwrap();
    let sampled = frame
        .node_by_id(icon.id)
        .unwrap()
        .style()
        .icon_fill
        .unwrap();
    assert!((0.0..1.0).contains(&sampled));
    assert_eq!(icon.computed_style.icon_fill, Some(sampled));
    let (rebuild, retained, flags, _) = component.take_dirty_for_paint();
    assert!(!rebuild);
    assert!(retained);
    assert!(flags.contains(ComponentDirtyFlags::PAINT));
    assert!(!flags.contains(ComponentDirtyFlags::LAYOUT));
}

#[test]
fn animation_transition_dirty_uses_relayout_for_geometry_changes() {
    let mut component = test_frontend_component("<template><box /></template>");
    // Box geometry animates through the layout animation; a font size is a
    // style animation that moves layout.
    let mut previous = transition_test_tree(mesh_core_elements::TransitionProperties {
        font_size: true,
        ..mesh_core_elements::TransitionProperties::none()
    });
    previous.children[0].computed_style.font_size = 12.0;

    let mut next = previous.clone();
    next.children[0].computed_style.font_size = 24.0;

    component.last_tree = Some(previous);
    component.dirty = false;
    component.style_only_dirty = false;
    component.dirty_types = ComponentDirtyFlags::empty();
    component.apply_style_animations(&mut next);

    let (requires_tree_rebuild, can_use_retained_path, flags, _) = component.take_dirty_for_paint();
    assert!(!requires_tree_rebuild);
    assert!(can_use_retained_path);
    assert!(flags.contains(ComponentDirtyFlags::STYLE));
    assert!(flags.contains(ComponentDirtyFlags::LAYOUT));
    assert!(flags.contains(ComponentDirtyFlags::PAINT));
}

#[test]
fn keyframe_animation_paint_only_rule_uses_visual_repaint() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { animation: pulse 1000ms linear infinite; }
@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut tree = component.build_tree(&theme, 120, 40);
    component.dirty = false;
    component.style_only_dirty = false;
    component.dirty_types = ComponentDirtyFlags::empty();
    component.apply_style_animations(&mut tree);

    let (requires_tree_rebuild, can_use_retained_path, flags, _) = component.take_dirty_for_paint();
    assert!(!requires_tree_rebuild);
    assert!(can_use_retained_path);
    assert!(flags.contains(ComponentDirtyFlags::STYLE));
    assert!(flags.contains(ComponentDirtyFlags::PAINT));
    assert!(!flags.contains(ComponentDirtyFlags::LAYOUT));
}

#[test]
fn component_keyframe_easing_reaches_shell_animation_state() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { animation: pulse 1000ms linear infinite; }
@keyframes pulse {
  0% { opacity: 0; animation-timing-function: ease-in; }
  50% { opacity: 0.5; animation-timing-function: steps(4, jump-start); }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    let rule = &component
        .keyframe_rules
        .values()
        .next()
        .expect("lowered shell keyframe rule")
        .rule;
    assert!(matches!(
        rule.stops[0].easing,
        Some(mesh_core_animation::Easing::EaseIn)
    ));
    assert!(matches!(
        rule.stops[1].easing,
        Some(mesh_core_animation::Easing::Steps(
            4,
            mesh_core_elements::StepPosition::JumpStart
        ))
    ));
}

#[test]
fn keyframe_animation_layout_rule_uses_relayout() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { animation: grow 1000ms linear infinite; }
@keyframes grow {
  0% { width: 40px; }
  100% { width: 80px; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut tree = component.build_tree(&theme, 120, 40);
    component.dirty = false;
    component.style_only_dirty = false;
    component.dirty_types = ComponentDirtyFlags::empty();
    component.apply_style_animations(&mut tree);

    let (requires_tree_rebuild, can_use_retained_path, flags, _) = component.take_dirty_for_paint();
    assert!(!requires_tree_rebuild);
    assert!(can_use_retained_path);
    assert!(flags.contains(ComponentDirtyFlags::STYLE));
    assert!(flags.contains(ComponentDirtyFlags::LAYOUT));
    assert!(flags.contains(ComponentDirtyFlags::PAINT));
}

#[test]
fn keyframe_animation_unknown_rule_stays_conservative() {
    let node = mesh_core_elements::WidgetNode::new("box");
    let style = mesh_core_animation::transition::AnimatableStyle::from_node(&node);
    let rule = mesh_core_animation::keyframes::KeyframeRule {
        name: "unknown".into(),
        stops: vec![
            mesh_core_animation::keyframes::KeyframeStop {
                offset: 0.0,
                style,
                easing: None,
                properties: mesh_core_elements::TransitionProperties::of_property("width"),
            },
            mesh_core_animation::keyframes::KeyframeStop {
                offset: 1.0,
                style,
                easing: None,
                properties: mesh_core_elements::TransitionProperties::of_property("width"),
            },
        ],
    };

    assert_eq!(
        crate::component::animation::keyframe_rule_animation_bucket(&rule, &style),
        mesh_core_elements::style::AnimationPropertyBucket::None
    );
}

#[test]
fn handler_without_state_change_does_not_force_rebuild() {
    let mut component = test_frontend_component(
        r#"
<template>
  <button onclick={onClick}>{label}</button>
</template>

<script lang="luau">
label = "Ready"

function onClick()
    label = "Ready"
end
</script>
"#,
    );
    component.clear_runtime_dirty_states();
    component.dirty = false;

    component.call_namespaced_handler("onClick", &[]).unwrap();

    assert!(!component.wants_render());
}

#[test]
fn handler_state_change_rebuilds_next_paint() {
    let mut component = test_frontend_component(
        r#"
<template>
  <button onclick={onClick}>{label}</button>
</template>

<script lang="luau">
label = "Ready"

function onClick()
    label = "Clicked"
end
</script>
"#,
    );
    component.clear_runtime_dirty_states();
    component.dirty = false;

    component.call_namespaced_handler("onClick", &[]).unwrap();
    assert!(component.wants_render());

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(96, 32);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(96, 32), &mut buffer, 1.0)
        .unwrap();
    // Every surface content-measures now; the first paint records measured_size
    // and requests one surface-config settle frame. Paint again so it stabilises.
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(96, 32), &mut buffer, 1.0)
        .unwrap();
    component.dirty = false;

    assert!(
        !component
            .runtimes
            .lock()
            .unwrap()
            .get(component.id())
            .unwrap()
            .script_ctx
            .state()
            .is_dirty()
    );
    assert!(!component.wants_render());
}

#[test]
fn keyframe_animation_continues_across_rebuild() {
    let mut component = test_frontend_component(
        r#"
<template>
  <button class="panel" onclick={onClick}>{label}</button>
</template>

<script lang="luau">
label = "Ready"

function onClick()
    label = "Updated"
end
</script>

<style>
.panel {
  animation: pulse 1000ms linear infinite;
}

@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 48);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 48), &mut buffer, 1.0)
        .unwrap();

    let key = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("active keyframe animation");
    let preserved_start = Instant::now()
        .checked_sub(Duration::from_millis(400))
        .expect("monotonic instant subtraction");
    component
        .keyframe_animations
        .get_mut(&key)
        .expect("active keyframe animation")
        .started_at = preserved_start;

    component.call_namespaced_handler("onClick", &[]).unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 48), &mut buffer, 1.0)
        .unwrap();

    assert_eq!(
        component
            .keyframe_animations
            .get(&key)
            .expect("preserved keyframe animation")
            .started_at,
        preserved_start
    );
}

#[test]
fn keyframe_pause_resume_keeps_progress_across_an_iteration_boundary() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel {
  animation: pulse 1000ms linear infinite alternate running;
}
@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    let key = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("active keyframe animation");
    let timeline_start = Instant::now()
        .checked_sub(Duration::from_millis(1250))
        .expect("monotonic instant subtraction");
    component
        .keyframe_animations
        .get_mut(&key)
        .expect("active keyframe animation")
        .started_at = timeline_start;

    let mut paused_tree = component.build_tree(&theme, 120, 40);
    std::sync::Arc::make_mut(&mut paused_tree.children[0].computed_style.animations)[0].play_state =
        mesh_core_elements::style::AnimationPlayState::Paused;
    component.apply_style_animations(&mut paused_tree);
    let paused_opacity = paused_tree.children[0].computed_style.opacity;
    assert!(
        component
            .keyframe_animations
            .get(&key)
            .and_then(|animation| animation.paused_at)
            .is_some()
    );

    let synthetic_pause_start = Instant::now()
        .checked_sub(Duration::from_secs(30))
        .expect("monotonic instant subtraction");
    let synthetic_timeline_start = synthetic_pause_start
        .checked_sub(Duration::from_millis(1250))
        .expect("monotonic instant subtraction");
    let paused_animation = component
        .keyframe_animations
        .get_mut(&key)
        .expect("paused keyframe animation");
    paused_animation.started_at = synthetic_timeline_start;
    paused_animation.paused_at = Some(synthetic_pause_start);

    let mut resumed_tree = component.build_tree(&theme, 120, 40);
    std::sync::Arc::make_mut(&mut resumed_tree.children[0].computed_style.animations)[0].play_state =
        mesh_core_elements::style::AnimationPlayState::Running;
    component.apply_style_animations(&mut resumed_tree);
    let resumed = component
        .keyframe_animations
        .get(&key)
        .expect("resumed keyframe animation");

    assert!(
        resumed
            .started_at
            .saturating_duration_since(synthetic_timeline_start)
            >= Duration::from_secs(29)
    );
    assert_eq!(resumed.paused_at, None);
    assert!((resumed_tree.children[0].computed_style.opacity - paused_opacity).abs() < 0.01);
}

#[test]
fn keyframe_animation_finite_completion_stops_render_requests() {
    let mut component = test_frontend_component(
        r#"
<template>
  <box class="panel" />
</template>

<style>
.panel {
  animation: pulse 50ms linear 1 forwards;
}

@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    assert!(component.wants_render());

    let key = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("active keyframe animation");
    component
        .keyframe_animations
        .get_mut(&key)
        .expect("active finite keyframe animation")
        .started_at = Instant::now()
        .checked_sub(Duration::from_millis(200))
        .expect("monotonic instant subtraction");
    component.dirty = false;
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    component.dirty = false;

    assert!(!component.wants_render());
    assert_eq!(
        component
            .keyframe_animation_lifecycles
            .get(&(key.node_id, key.list_index)),
        Some(&mesh_core_animation::AnimationLifecycle::Completed)
    );
}

#[test]
fn keyframe_animation_name_change_restarts_timeline() {
    let mut component = test_frontend_component(
        r#"
<template>
  <button class="panel">Pulse</button>
</template>

<style>
.panel {
  animation-name: pulse-a;
  animation-duration: 1000ms;
}

@keyframes pulse-a {
  0% { opacity: 0; }
  100% { opacity: 1; }
}

@keyframes pulse-b {
  0% { opacity: 1; }
  100% { opacity: 0; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 48);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 48), &mut buffer, 1.0)
        .unwrap();

    let original_start = Instant::now()
        .checked_sub(Duration::from_millis(400))
        .expect("monotonic instant subtraction");
    let original_id = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("initial keyframe animation");
    component
        .keyframe_animations
        .get_mut(&original_id)
        .expect("initial keyframe animation")
        .started_at = original_start;

    let mut tree = component.build_tree(&theme, 160, 48);
    std::sync::Arc::make_mut(&mut tree.children[0].computed_style.animations)[0].name = Some("pulse-b".into());
    component.apply_style_animations(&mut tree);
    component.last_tree = Some(tree);

    assert_eq!(
        component
            .keyframe_animation_lifecycles
            .get(&(original_id.node_id, original_id.list_index)),
        Some(&mesh_core_animation::AnimationLifecycle::Replaced)
    );
    assert!(!component.keyframe_animations.contains_key(&original_id));
    let replacement_id = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("replacement keyframe animation");
    assert_ne!(replacement_id, original_id);
    assert_eq!(replacement_id.node_id, original_id.node_id);
    assert_eq!(replacement_id.list_index, original_id.list_index);
    assert_ne!(
        replacement_id.declaration_generation,
        original_id.declaration_generation
    );
    assert_ne!(
        component
            .keyframe_animations
            .get(&replacement_id)
            .expect("replacement keyframe animation")
            .started_at,
        original_start
    );
}

#[test]
fn duplicate_keyframe_names_use_distinct_slots_and_replace_only_changed_declarations() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { animation: pulse 1000ms linear infinite, pulse 2000ms linear infinite; }
@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    assert_eq!(component.keyframe_animations.len(), 2);
    let mut initial = component
        .keyframe_animations
        .keys()
        .copied()
        .collect::<Vec<_>>();
    initial.sort_by_key(|id| id.list_index);
    assert_eq!(initial[0].list_index, 0);
    assert_eq!(initial[1].list_index, 1);
    let first_start = Instant::now()
        .checked_sub(Duration::from_millis(300))
        .expect("monotonic instant subtraction");
    for id in &initial {
        component
            .keyframe_animations
            .get_mut(id)
            .expect("initial animation")
            .started_at = first_start;
    }

    let mut tree = component.build_tree(&theme, 120, 40);
    std::sync::Arc::make_mut(&mut tree.children[0].computed_style.animations)[1].duration_ms = 3000;
    component.apply_style_animations(&mut tree);

    assert_eq!(component.keyframe_animations.len(), 2);
    let replacement = component
        .keyframe_animations
        .keys()
        .find(|id| id.list_index == 1)
        .copied()
        .expect("replacement animation");
    assert_ne!(
        replacement.declaration_generation,
        initial[1].declaration_generation
    );
    assert_eq!(
        component
            .keyframe_animation_lifecycles
            .get(&(replacement.node_id, replacement.list_index)),
        Some(&mesh_core_animation::AnimationLifecycle::Replaced)
    );
    let first = component
        .keyframe_animations
        .keys()
        .find(|id| id.list_index == 0)
        .copied()
        .expect("unchanged animation");
    assert_eq!(first, initial[0]);
    assert_eq!(
        component
            .keyframe_animations
            .get(&first)
            .expect("unchanged timeline")
            .started_at,
        first_start
    );
}

#[test]
fn keyframe_disappearance_cancels_the_instance_and_timeline() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { animation: pulse 1000ms linear infinite; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    let id = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("active animation");

    let mut tree = component.build_tree(&theme, 120, 40);
    tree.children[0].computed_style.animations = Default::default();
    component.apply_style_animations(&mut tree);

    assert!(component.keyframe_animations.is_empty());
    assert!(component.keyframe_rules.is_empty());
    assert_eq!(
        component
            .keyframe_animation_lifecycles
            .get(&(id.node_id, id.list_index)),
        Some(&mesh_core_animation::AnimationLifecycle::Cancelled)
    );
}

#[test]
fn keyframe_animation_infinite_keeps_render_requests_active() {
    let mut component = test_frontend_component(
        r#"
<template>
  <box class="panel" />
</template>

<style>
.panel {
  animation: pulse 50ms linear infinite;
}

@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    let key = *component
        .keyframe_animations
        .keys()
        .next()
        .expect("active keyframe animation");
    component
        .keyframe_animations
        .get_mut(&key)
        .expect("active infinite keyframe animation")
        .started_at = Instant::now()
        .checked_sub(Duration::from_millis(200))
        .expect("monotonic instant subtraction");
    component.dirty = false;
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    component.dirty = false;

    assert!(component.wants_render());
}

#[test]
fn idle_session_pauses_endless_keyframe_animations_until_input_resumes() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = test_frontend_component(
        r#"
<template>
  <column>
    <box class="panel" />
    <box class="once" />
  </column>
</template>

<style>
.panel { animation: pulse 400ms linear infinite; }
.once { animation: pulse 60000ms linear; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    let mut paint = |component: &mut FrontendSurfaceComponent| {
        component
            .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
            .unwrap();
    };
    paint(&mut component);
    paint(&mut component);
    let endless = |component: &FrontendSurfaceComponent| {
        component
            .keyframe_animations
            .values()
            .find(|animation| {
                animation.iteration_count
                    == mesh_core_elements::style::AnimationIterationCount::Infinite
            })
            .expect("endless animation")
            .play_state
    };
    assert_eq!(endless(&component), mesh_core_elements::style::AnimationPlayState::Running);

    component.set_session_idle(true);
    assert!(component.wants_render(), "one more frame applies the pause");
    paint(&mut component);
    assert_eq!(endless(&component), mesh_core_elements::style::AnimationPlayState::Paused);
    let frozen = panel_opacity(&component);
    // The finite animation still runs, and its frames leave the loop paused.
    assert!(component.wants_render());
    mesh_core_scripting::clock::sleep(Duration::from_millis(40));
    paint(&mut component);
    assert_eq!(panel_opacity(&component), frozen);

    component.set_session_idle(false);
    assert!(component.wants_render());
    paint(&mut component);
    assert_eq!(endless(&component), mesh_core_elements::style::AnimationPlayState::Running);
}

fn panel_opacity(component: &FrontendSurfaceComponent) -> f32 {
    fn find(node: &WidgetNode) -> Option<f32> {
        if node.class_tokens().iter().any(|class| class == "panel") {
            return Some(node.computed_style.opacity);
        }
        node.children.iter().find_map(find)
    }
    find(component.last_tree.as_ref().expect("painted tree")).expect("panel node")
}

/// Paint one animation-only frame with the keyframe timeline at `elapsed`.
fn paint_keyframe_frame_at(component: &mut FrontendSurfaceComponent, elapsed: Duration) {
    let started_at = Instant::now()
        .checked_sub(elapsed)
        .expect("monotonic instant subtraction");
    for animation in component.keyframe_animations.values_mut() {
        animation.started_at = started_at;
    }
    component.dirty = false;
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(120, 40),
            &mut buffer,
            1.0,
        )
        .unwrap();
}

/// Animation-only frames reuse the previous computed style. Sampling from it
/// would start each frame from the last animated value instead of the
/// authored one, so a missing 100% stop drifts toward the start.
#[test]
fn keyframes_sample_the_authored_value_across_animation_only_frames() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { opacity: 0.8; animation: fade 1000ms linear infinite; }
@keyframes fade {
  0% { opacity: 0; }
}
</style>
"#,
    );
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(120, 40),
            &mut buffer,
            1.0,
        )
        .unwrap();

    paint_keyframe_frame_at(&mut component, Duration::from_millis(250));
    paint_keyframe_frame_at(&mut component, Duration::from_millis(500));

    assert!(
        (panel_opacity(&component) - 0.4).abs() < 0.02,
        "{}",
        panel_opacity(&component)
    );
}

#[test]
fn a_finished_keyframe_animation_without_fill_restores_the_authored_value() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { opacity: 0.8; animation: fade 1000ms linear 1; }
@keyframes fade {
  0% { opacity: 0; }
  100% { opacity: 0.2; }
}
</style>
"#,
    );
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(120, 40),
            &mut buffer,
            1.0,
        )
        .unwrap();
    paint_keyframe_frame_at(&mut component, Duration::from_millis(500));
    assert!((panel_opacity(&component) - 0.1).abs() < 0.02);

    paint_keyframe_frame_at(&mut component, Duration::from_millis(2000));

    assert_eq!(panel_opacity(&component), 0.8);
}

#[test]
fn a_keyframe_animation_leaves_transitions_on_other_properties_running() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<style>
@keyframes fade {
  0% { opacity: 0; }
}
</style>
"#,
    );
    let mut previous = transition_test_tree(mesh_core_elements::TransitionProperties {
        background_color: true,
        opacity: true,
        ..mesh_core_elements::TransitionProperties::none()
    });
    previous.children[0].computed_style.animations =
        std::sync::Arc::from([mesh_core_elements::style::AnimationStyle {
            name: Some("fade".into()),
            duration_ms: 1000,
            iteration_count: mesh_core_elements::style::AnimationIterationCount::Infinite,
            ..mesh_core_elements::style::AnimationStyle::default()
        }]);
    previous.children[0].computed_style.background_color = mesh_core_elements::style::Color::BLACK;
    let mut next = previous.clone();
    next.children[0].computed_style.background_color = mesh_core_elements::style::Color::WHITE;
    let id = next.children[0].id;

    component.last_tree = Some(previous);
    component.apply_style_animations(&mut next);

    let transition = component
        .transitions
        .unfinished(id, Instant::now())
        .next()
        .expect("background transition");
    assert!(transition.source.properties.background_color);
    assert!(!component.keyframe_animations.is_empty());
}

#[test]
fn animation_only_tick_uses_scoped_retained_fingerprinting() {
    let mut component = test_frontend_component(
        r#"
<template>
  <row>
    <box class="animated" />
    <box />
  </row>
</template>
<style>
.animated { width: 20px; height: 20px; animation: pulse 1000ms linear infinite; }
@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    assert!(component.animation_only_dirty);
    component.set_profiling_enabled(true);
    component.take_profiling_records();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    assert!(component.retained_tree.last_update_was_scoped());
    assert!(component.take_profiling_records().iter().any(|record| {
        record.stage == mesh_core_debug::ProfilingStage::StyleRestyle
            && record.trigger_kind.as_deref() == Some("waste:empty_restyle_avoided")
    }));
}

/// A surface can be painted twice inside one frame (the render loop re-runs a
/// pass to honour a measured size). The animation pass compares against a
/// baseline captured during that same pass, so on the second pass a still
/// running animation reports no change even though the tree it is painting has
/// moved since the retained tree last recorded it. Leaving the node out of the
/// retained dirty roots holds the retained generation still while the tree
/// changes, which hands the display list one generation for two different
/// trees. A node whose animation is still running is dirty by definition.
///
/// The transition delay makes that pass-local "nothing changed" deterministic:
/// the transition is unmistakably live, but its value is pinned to the start
/// for the whole delay window.
#[test]
fn a_live_transition_stays_dirty_while_its_delay_pins_the_value() {
    let mut component = test_frontend_component("<template><box /></template>");
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(80, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(80, 40), &mut buffer, 1.0)
        .unwrap();

    let mut node = event_node("box", "root/0", 0.0, 0.0, 80.0, 20.0, &[]);
    std::sync::Arc::make_mut(&mut node.computed_style.transitions)[0] = mesh_core_elements::TransitionStyle {
        duration_ms: 200,
        delay_ms: 60_000,
        properties: mesh_core_elements::TransitionProperties {
            background_color: true,
            ..mesh_core_elements::TransitionProperties::none()
        },
        ..mesh_core_elements::TransitionStyle::default()
    };
    node.computed_style.background_color = mesh_core_elements::style::Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let node_id = node.id;
    let mut tree = root_with(vec![node]);
    let surface_css_props = component.surface_css_props();

    // First pass: the baseline differs from the node's target, so a transition
    // starts and immediately parks on its start value for the delay window.
    let mut baseline = crate::component::animation::collect_visual_styles(&tree);
    if let Some(style) = baseline.get_mut(&node_id) {
        style.background_color = mesh_core_elements::style::Color {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        };
    }
    component.apply_style_animations_with_previous(&mut tree, &baseline, &surface_css_props);

    // What pass one left on screen: the transition's start value, pinned by the
    // delay. This is the baseline the next pass in the same frame compares to.
    let held = crate::component::animation::collect_visual_styles(&tree);

    // Every pass re-resolves the authored style before animating, so the
    // transition target is still the authored colour rather than what pass one
    // painted.
    tree.children[0].computed_style.background_color = mesh_core_elements::style::Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };

    // Second pass, the one a re-run frame performs: the delay keeps the value
    // pinned, so nothing "changed" during this pass even though the transition
    // is still running.
    let dirty =
        component.apply_style_animations_with_previous(&mut tree, &held, &surface_css_props);

    assert!(
        dirty.contains(&node_id),
        "a running transition must keep its node in the retained dirty roots \
         even when the pass-local baseline is unchanged"
    );
}

#[test]
fn smooth_scroll_animation_uses_scoped_retained_fingerprinting() {
    let mut component = test_frontend_component(
        r#"
<template><scroll><box /></scroll></template>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(80, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(80, 40), &mut buffer, 1.0)
        .unwrap();

    component.scroll_animations.insert(
        runtime_node_id_for_key("root/0"),
        ScrollAnimation {
            start: ScrollOffsetState::default(),
            target: ScrollOffsetState { x: 0.0, y: 80.0 },
            start_time: Instant::now()
                .checked_sub(Duration::from_millis(50))
                .unwrap(),
            duration: Duration::from_millis(200),
        },
    );
    component.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(80, 40), &mut buffer, 1.0)
        .unwrap();

    assert!(component.retained_tree.last_update_was_scoped());
}

#[test]
fn external_invalidation_cancels_animation_only_frame() {
    let mut component = test_frontend_component(
        r#"
<template><box class="animated" /></template>
<style>
.animated { width: 20px; height: 20px; animation: pulse 1000ms linear infinite; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    assert!(component.animation_only_dirty);

    component.invalidate_surface_config();
    assert!(!component.animation_only_dirty);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
}

#[test]
fn animation_scoped_retained_diff_matches_full_pipeline() {
    let source = r#"
<template><row><box class="animated" /><box /></row></template>
<style>
.animated { animation: pulse 1000ms linear infinite; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>
"#;
    let mut scoped = test_frontend_component(source);
    let mut full = test_frontend_component(source);
    full.force_full_retained_update = true;
    let theme = default_theme();
    let mut scoped_buffer = PixelBuffer::new(120, 40);
    let mut full_buffer = PixelBuffer::new(120, 40);
    scoped
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(120, 40),
            &mut scoped_buffer,
            1.0,
        )
        .unwrap();
    full.paint_raster(
        &theme,
        SurfaceExtent::unpadded(120, 40),
        &mut full_buffer,
        1.0,
    )
    .unwrap();

    // The first paints leave measurement dirt behind. Settle it so the frame
    // that follows is driven by the animation alone.
    scoped
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(120, 40),
            &mut scoped_buffer,
            1.0,
        )
        .unwrap();
    full.paint_raster(
        &theme,
        SurfaceExtent::unpadded(120, 40),
        &mut full_buffer,
        1.0,
    )
    .unwrap();

    // Mark only the scoped side as an animation tick, as the frame timer does,
    // and advance both timelines together: a sample at the same instant changes
    // nothing, so the scoped path needs a visible animation step to run.
    scoped.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
    full.animation_only_dirty = false;
    paint_keyframe_frame_at(&mut scoped, Duration::from_millis(250));
    paint_keyframe_frame_at(&mut full, Duration::from_millis(250));

    assert!(scoped.retained_tree.last_update_was_scoped());
    assert!(!full.retained_tree.last_update_was_scoped());
    assert_eq!(
        scoped.retained_tree.last_dirty(),
        full.retained_tree.last_dirty()
    );
    assert_eq!(
        scoped.retained_tree.dirty_node_ids(),
        full.retained_tree.dirty_node_ids()
    );
}

// cargo test -p mesh-core-frontend-runtime --release -- animation_scoped_retained_end_to_end_benchmark --ignored --nocapture
#[test]
#[ignore = "release-only end-to-end animation retained-scope benchmark"]
fn animation_scoped_retained_end_to_end_benchmark() {
    let mut source = String::from("<template><row><box class=\"animated\" />");
    for _ in 0..1_024 {
        source.push_str("<box />");
    }
    source.push_str(
        r#"</row></template>
<style>
.animated { animation: pulse 1000ms linear infinite; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>"#,
    );

    let mut scoped = test_frontend_component(&source);
    let mut full = test_frontend_component(&source);
    let theme = default_theme();
    let mut scoped_buffer = PixelBuffer::new(64, 16);
    let mut full_buffer = PixelBuffer::new(64, 16);
    scoped
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(64, 16),
            &mut scoped_buffer,
            1.0,
        )
        .unwrap();
    full.paint_raster(
        &theme,
        SurfaceExtent::unpadded(64, 16),
        &mut full_buffer,
        1.0,
    )
    .unwrap();

    let iterations = 250;
    let mut scoped_time = Duration::ZERO;
    let mut full_time = Duration::ZERO;
    for iteration in 0..iterations {
        if iteration % 2 == 0 {
            let started = Instant::now();
            scoped
                .paint_raster(
                    &theme,
                    SurfaceExtent::unpadded(64, 16),
                    &mut scoped_buffer,
                    1.0,
                )
                .unwrap();
            scoped_time += started.elapsed();

            full.animation_only_dirty = false;
            let started = Instant::now();
            full.paint_raster(
                &theme,
                SurfaceExtent::unpadded(64, 16),
                &mut full_buffer,
                1.0,
            )
            .unwrap();
            full_time += started.elapsed();
        } else {
            full.animation_only_dirty = false;
            let started = Instant::now();
            full.paint_raster(
                &theme,
                SurfaceExtent::unpadded(64, 16),
                &mut full_buffer,
                1.0,
            )
            .unwrap();
            full_time += started.elapsed();

            let started = Instant::now();
            scoped
                .paint_raster(
                    &theme,
                    SurfaceExtent::unpadded(64, 16),
                    &mut scoped_buffer,
                    1.0,
                )
                .unwrap();
            scoped_time += started.elapsed();
        }
    }

    let speedup = full_time.as_secs_f64() / scoped_time.as_secs_f64();
    eprintln!(
        "end-to-end animation paints over {iterations} one-node-animated 1,026-node frames: full retained fingerprints {full_time:?}; scoped {scoped_time:?}; ratio {speedup:.3}x"
    );
    eprintln!("MESH_PERF metric=animation_frame_speedup value={speedup:.6}");
    assert!(scoped_time < full_time);
}

#[test]
fn keyframe_animation_missing_name_records_diagnostic() {
    let mut component = test_frontend_component(
        r#"
<template>
  <box class="panel" />
</template>

<style>
.panel {
  animation-name: pulse-missing;
  animation-duration: 120ms;
  width: 10px;
  height: 10px;
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert_eq!(diagnostics.error_count(), 1);
    assert!(matches!(
        diagnostics.health(),
        mesh_core_diagnostics::HealthStatus::Error(message)
            if message.contains("unresolved animation 'pulse-missing'")
    ));
}

#[test]
fn animation_token_runtime_diagnostic_reaches_component() {
    let mut component = test_frontend_component(
        r#"
<template>
  <box class="panel" />
</template>

<style>
.panel {
  animation-name: pulse;
  animation-duration: var(--animation-duration-fastest);
  width: 10px;
  height: 10px;
}

@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();

    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert!(diagnostics.error_count() >= 1);
    assert!(matches!(
        diagnostics.health(),
        mesh_core_diagnostics::HealthStatus::Error(message)
            if message.contains("animation.duration.fastest")
    ));
}

#[test]
fn animation_token_diagnostic_follows_a_non_structural_class_change() {
    let mut component = test_frontend_component(
        r#"
<template>
  <box class="panel">
    <box class="{itemClass}" />
    <text content="{label}" />
  </box>
</template>

<script lang="luau">
itemClass = "item"
label = "one"

function relabel()
    label = "two"
end

function breakItem()
    itemClass = "item broken"
end
</script>

<style>
.panel { width: 40px; height: 20px; }
.item { width: 10px; height: 10px; }
.broken { animation-duration: var(--animation-duration-fastest); }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    let extent = SurfaceExtent::unpadded(120, 40);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let diagnostics = component.diagnostics.clone().expect("diagnostics handle");
    assert_eq!(diagnostics.error_count(), 0);

    // An unrelated change diagnoses only its own node.
    component.call_namespaced_handler("relabel", &[]).unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(diagnostics.error_count(), 0);

    // The class change keeps the structure and dirties one node; that node
    // must still be diagnosed.
    component.call_namespaced_handler("breakItem", &[]).unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert!(matches!(
        diagnostics.health(),
        mesh_core_diagnostics::HealthStatus::Error(message)
            if message.contains("animation.duration.fastest")
    ));
}

#[test]
fn animation_diagnostics_need_no_second_style_resolution() {
    let source = r#"
<template>
  <box class="panel">{#for index in {1, 2, 3, 4}}<box class="{'item-' .. index}" />{/for}</box>
</template>
<style>
.panel { width: 40px; height: 20px; transition: opacity var(--animation-duration-short); }
.item-2 { transition: opacity var(--animation-duration-fastest); }
</style>
"#;
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    let extent = SurfaceExtent::unpadded(120, 40);
    let mut resolved = |diagnosed: bool| {
        let mut component = test_frontend_component(source);
        let diagnostics = component.diagnostics.clone().expect("diagnostics handle");
        if !diagnosed {
            component.diagnostics = None;
        }
        component.set_profiling_enabled(true);
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let visits = component.take_invalidation_snapshot().unwrap().node_visits;
        (visits["style_resolve"], diagnostics.error_count())
    };
    let (undiagnosed, silent) = resolved(false);
    let (diagnosed, errors) = resolved(true);
    assert!(undiagnosed > 0);
    assert_eq!(silent, 0);
    assert_eq!(errors, 1);
    assert_eq!(diagnosed, undiagnosed);
}

#[test]
fn an_unchanged_animation_error_is_reported_once() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" style="{size}" /></template>
<script lang="luau">
size = "width: 10px"
function grow() size = "width: 20px" end
</script>
<style>
.panel { height: 20px; animation-duration: var(--animation-duration-fastest); }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    let extent = SurfaceExtent::unpadded(120, 40);
    let diagnostics = component.diagnostics.clone().expect("diagnostics handle");
    component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    assert_eq!(diagnostics.error_count(), 1);
    component.call_namespaced_handler("grow", &[]).unwrap();
    component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    assert_eq!(diagnostics.error_count(), 1);
}

/// The render loop paints a surface again before presenting whenever
/// `wants_immediate_rerender` is true. A running animation re-arms the next
/// frame; it must not also ask for that corrective pass, or every animated
/// frame is restyled, laid out, and painted twice.
#[test]
fn a_running_animation_rearms_the_next_frame_without_a_second_pass() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { animation: pulse 1000ms linear infinite; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(120, 40);
    // The first paint measures the surface and legitimately owes a configure.
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
        .unwrap();
    for _ in 0..2 {
        component
            .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut buffer, 1.0)
            .unwrap();
        assert!(
            component.wants_render(),
            "the animation keeps frames coming"
        );
        assert!(!component.wants_immediate_rerender());
    }

    // Unrelated dirt on top of the re-arm is resolved in the same frame.
    component.invalidate_paint();
    assert!(component.wants_immediate_rerender());
}

const MOMENTUM_SCROLL_SOURCE: &str = r#"
<style>
scroll { width: 100px; height: 100px; overflow-y: auto; }
.content { width: 100px; height: 400px; flex-shrink: 0; }
</style>
<template><scroll><box class="content" /></scroll></template>
"#;

/// Momentum only moves a scroll offset. Its ticks must take the paint-only
/// path direct finger input takes, not a full restyle.
#[test]
fn momentum_ticks_are_paint_only_and_do_not_request_a_second_pass() {
    let mut component = test_frontend_component(MOMENTUM_SCROLL_SOURCE);
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(160, 120);
    let mut buffer = PixelBuffer::new(160, 120);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();

    for _ in 0..3 {
        component
            .handle_input(
                &theme,
                160,
                120,
                ComponentInput::TwoFingerScroll {
                    x: 20.0,
                    y: 20.0,
                    dx: 0.0,
                    dy: -12.0,
                },
            )
            .unwrap();
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    }
    let node_id = *component
        .scroll_inertia
        .keys()
        .next()
        .expect("finger input arms momentum");

    // Inside momentum's start delay the tick moves nothing: it only keeps
    // frames coming.
    assert_eq!(component.dirty_types, ComponentDirtyFlags::PAINT);
    assert!(!component.wants_immediate_rerender());

    // After the delay the tick moves the offset.
    let before = component.scroll_offsets[&node_id].y;
    let inertia = component.scroll_inertia.get_mut(&node_id).unwrap();
    inertia.last_input -= Duration::from_millis(100);
    inertia.last_tick -= Duration::from_millis(16);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.last_dirty_types, ComponentDirtyFlags::PAINT);
    assert!(component.scroll_offsets[&node_id].y > before);
    assert!(component.wants_render());
    assert_eq!(
        component.dirty_types,
        ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS,
        "a tick that moved the offset re-arms a paint plus scroll metrics, never STYLE"
    );
    assert!(!component.wants_immediate_rerender());

    // The next frame paints the moved offset without restyling.
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert!(
        !component
            .last_dirty_types
            .contains(ComponentDirtyFlags::STYLE)
    );
}

#[test]
fn smooth_scroll_ticks_are_paint_only_and_do_not_request_a_second_pass() {
    let mut component = test_frontend_component(MOMENTUM_SCROLL_SOURCE);
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(160, 120);
    let mut buffer = PixelBuffer::new(160, 120);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();

    component.scroll_animations.insert(
        runtime_node_id_for_key("root/0"),
        ScrollAnimation {
            start: ScrollOffsetState::default(),
            target: ScrollOffsetState { x: 0.0, y: 80.0 },
            start_time: Instant::now()
                .checked_sub(Duration::from_millis(50))
                .unwrap(),
            // Long enough to stay live, short enough that a tick moves the
            // offset by whole device pixels.
            duration: Duration::from_secs(1),
        },
    );
    component.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();

    assert_eq!(
        component.dirty_types,
        ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS
    );
    assert!(component.wants_render());
    assert!(!component.wants_immediate_rerender());
}

/// Published scroll offsets land on device pixels, so scrolled content keeps
/// its rounded-shape coverage and can move retained pixels in place. Finger
/// deltas smaller than a pixel still accumulate, and a wheel scroll ends on
/// its exact target.
#[test]
fn finger_and_wheel_scroll_offsets_land_on_device_pixels() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = test_frontend_component(MOMENTUM_SCROLL_SOURCE);
    let theme = default_theme();
    let scale = 1.5;
    let extent = SurfaceExtent::unpadded(160, 120);
    let mut buffer = PixelBuffer::new(240, 180);
    component
        .paint_raster(&theme, extent, &mut buffer, scale)
        .unwrap();
    let node_id = runtime_node_id_for_key("root/0");
    let on_device_pixel = |offset: f32| ((offset * scale) - (offset * scale).round()).abs() < 1e-3;

    for _ in 0..10 {
        component
            .handle_input(
                &theme,
                160,
                120,
                ComponentInput::TwoFingerScroll {
                    x: 50.0,
                    y: 50.0,
                    dx: 0.0,
                    dy: -0.4,
                },
            )
            .unwrap();
        let offset = component
            .scroll_offsets
            .get(&node_id)
            .copied()
            .unwrap_or_default()
            .y;
        assert!(on_device_pixel(offset), "finger offset {offset}");
    }
    let finger = component.scroll_offsets[&node_id].y;
    assert!((finger - 4.0).abs() <= 0.5 / scale, "sub-pixel deltas accumulate: {finger}");

    component.scroll_inertia.clear();
    component
        .handle_input(
            &theme,
            160,
            120,
            ComponentInput::Scroll {
                x: 50.0,
                y: 50.0,
                dx: 0.0,
                dy: -1.0,
            },
        )
        .unwrap();
    let target = component.scroll_animations[&node_id].target.y;
    let started = mesh_core_scripting::clock::now();
    while component.scroll_animations.contains_key(&node_id) {
        assert!(started.elapsed() < Duration::from_secs(2));
        mesh_core_scripting::clock::sleep(Duration::from_millis(8));
        component
            .paint_raster(&theme, extent, &mut buffer, scale)
            .unwrap();
        let offset = component.scroll_offsets[&node_id].y;
        assert!(
            on_device_pixel(offset) || offset == target,
            "wheel offset {offset}"
        );
    }
    assert_eq!(component.scroll_offsets[&node_id].y, target);
}

/// A declared transition makes every frame eligible for the style-animation
/// pass, but a paint-only frame reuses the retained styles and cannot start
/// one. With nothing live it skips the pass; a restyle still runs it.
#[test]
fn paint_only_frames_skip_the_style_animation_pass_when_nothing_is_live() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { width: 40px; height: 20px; opacity: 1; transition: opacity 200ms linear; }
.panel:hover { opacity: 0.5; }
</style>
"#,
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 40);
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert!(component.transitions.is_empty());

    let before = component.style_animation_passes;
    component.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.style_animation_passes, before);

    // Hover restyles, so the pass runs and starts the transition.
    component
        .handle_input(
            &theme,
            120,
            40,
            ComponentInput::PointerMove { x: 10.0, y: 10.0 },
        )
        .unwrap();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.style_animation_passes, before + 1);
    assert!(
        !component.transitions.is_empty(),
        "the hover transition starts"
    );

    // While it runs, even a paint-only frame samples it.
    component.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.style_animation_passes, before + 2);
}

const SCROLL_LIST_SOURCE: &str = r#"
<style>
scroll { width: 100px; height: 100px; overflow-y: auto; }
.row { width: 100px; height: 20px; flex-shrink: 0; background-color: #336699; }
.row.alt { background-color: #994433; }
</style>
<template>
  <scroll>
    <box class="row" /><box class="row alt" /><box class="row" /><box class="row alt" />
    <box class="row" /><box class="row alt" /><box class="row" /><box class="row alt" />
    <box class="row" /><box class="row alt" /><box class="row" /><box class="row alt" />
  </scroll>
</template>
"#;

fn scroll_by(component: &mut FrontendSurfaceComponent, theme: &Theme, dy: f32) {
    component
        .handle_input(
            theme,
            120,
            120,
            ComponentInput::TwoFingerScroll {
                x: 20.0,
                y: 20.0,
                dx: 0.0,
                dy,
            },
        )
        .unwrap();
}

/// Consecutive scroll frames change nothing but a scroll offset, so they skip
/// the full annotation walk — and must paint exactly what the full walk paints.
#[test]
fn consecutive_scroll_frames_annotate_only_scroll_offsets() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 120);
    let mut fast = test_frontend_component(SCROLL_LIST_SOURCE);
    let mut full = test_frontend_component(SCROLL_LIST_SOURCE);
    let mut fast_buffer = PixelBuffer::new(120, 120);
    let mut full_buffer = PixelBuffer::new(120, 120);
    for component in [&mut fast, &mut full] {
        reduce_motion(component);
    }
    full.force_full_interaction_frames = true;
    for _ in 0..2 {
        fast.paint_raster(&theme, extent, &mut fast_buffer, 1.0)
            .unwrap();
        full.paint_raster(&theme, extent, &mut full_buffer, 1.0)
            .unwrap();
    }

    for _ in 0..6 {
        scroll_by(&mut fast, &theme, -9.0);
        scroll_by(&mut full, &theme, -9.0);
        fast.paint_raster(&theme, extent, &mut fast_buffer, 1.0)
            .unwrap();
        full.paint_raster(&theme, extent, &mut full_buffer, 1.0)
            .unwrap();
        assert_eq!(fast_buffer.data(), full_buffer.data());
    }
    assert!(fast.scoped_annotation_frames >= 4);
    assert_eq!(full.scoped_annotation_frames, 0);
    let viewport = runtime_node_id_for_key("root/0");
    let offset = fast.scroll_offsets[&viewport];
    assert!(offset.y > 40.0);
    let metrics = first_node_by_tag(fast.last_tree.as_ref().unwrap(), "scroll")
        .unwrap()
        .resolved_scroll_metrics();
    assert_eq!(metrics.y, offset.y);
}

/// A paint-only frame can still change interaction state (e.g. a text
/// selection clears the pressed node). The changed node is projected.
#[test]
fn paint_only_frame_with_changed_interaction_state_projects_the_changed_node() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 120);
    let mut component = test_frontend_component(SCROLL_LIST_SOURCE);
    let mut buffer = PixelBuffer::new(120, 120);
    // The first paint owes a configure pass; settle before the paint-only frame.
    for _ in 0..2 {
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    }
    component.invalidate_paint();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert!(component.scoped_annotation_inputs.is_some());

    let row = first_node_with_class_token(component.last_tree.as_ref().unwrap(), "row")
        .unwrap()
        .id;
    component.pointer_down_id = Some(row);
    component.invalidate_paint();
    let before = component.scoped_annotation_frames;
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.scoped_annotation_frames, before + 1);
    let active = first_node_with_class_token(component.last_tree.as_ref().unwrap(), "row").unwrap();
    assert!(
        active.state.contains(NodeState::ACTIVE),
        "the pressed node is projected as :active"
    );
}

fn hovered_tile_scale(source: &str) -> f32 {
    let mut component = test_frontend_component(source);
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(400, 80);
    let mut buffer = PixelBuffer::new(400, 80);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let tree = component.last_tree.as_ref().expect("tree");
    let key = first_node_by_class(tree, "pick")
        .and_then(WidgetNode::mesh_key)
        .expect("picked tile")
        .to_owned();
    let (left, top, right, bottom) = find_node_bounds_by_key(tree, &key, 0.0, 0.0).expect("bounds");
    component
        .handle_input(
            &theme,
            400,
            80,
            ComponentInput::PointerMove {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
            },
        )
        .unwrap();
    for _ in 0..3 {
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    }
    let tree = component.last_tree.as_ref().expect("tree");
    let tile = first_node_by_class(tree, "pick").expect("picked tile");
    tile.computed_style.transform.scale_x
}

const TILE_STYLE: &str = r#"
<style>
.dock { width: 400px; height: 80px; gap: 8px; }
.tile { width: 60px; height: 60px; padding: 0; transform: scale(1); }
.tile:hover { transform: scale(1.5); }
.glyph { width: 40px; height: 40px; }
</style>
"#;

/// Dock tiles are generated by `{#for}`; a hovered generated button must match
/// `:hover` exactly like a hand-written one.
#[test]
fn hover_restyles_buttons_generated_by_a_for_loop() {
    let looped = format!(
        r#"
<template>
  <row class="dock">
    {{#for app in apps key={{app.id}}}}
      <button class="tile" class:pick={{app.id == "b"}} title={{app.id}}>
        <icon class="glyph" name="audio-volume-high" size="40" />
      </button>
    {{/for}}
  </row>
</template>
<script lang="luau">
apps = {{ {{ id = "a" }}, {{ id = "b" }}, {{ id = "c" }} }}
</script>
{TILE_STYLE}"#
    );
    let fixed = format!(
        r#"
<template>
  <row class="dock">
    <button class="tile" title="a"><icon class="glyph" name="audio-volume-high" size="40" /></button>
    <button class="tile pick" title="b"><icon class="glyph" name="audio-volume-high" size="40" /></button>
    <button class="tile" title="c"><icon class="glyph" name="audio-volume-high" size="40" /></button>
  </row>
</template>
{TILE_STYLE}"#
    );
    assert!(
        hovered_tile_scale(&fixed) > 1.0,
        "a static hovered button scales"
    );
    assert!(
        hovered_tile_scale(&looped) > 1.0,
        "a for-loop hovered button scales"
    );
}

// cargo test -p mesh-core-frontend-runtime --release --lib -- keyframe_animation_frame_profile --ignored --nocapture
#[test]
#[ignore = "release-only keyframe animation frame profile"]
fn keyframe_animation_frame_profile() {
    for nodes in [1usize, 10, 100] {
        let mut source = String::from("<template><row>");
        for _ in 0..nodes {
            source.push_str("<box class=\"spin\" />");
        }
        source.push_str(
            r#"</row></template>
<style>
.spin { width: 4px; height: 4px; animation: spin 1000ms linear infinite; }
@keyframes spin {
  0% { opacity: 0.2; transform: translateX(0px); }
  50% { opacity: 1; transform: translateX(2px); }
  100% { opacity: 0.2; transform: translateX(0px); }
}
</style>"#,
        );
        let mut component = test_frontend_component(&source);
        let theme = default_theme();
        let mut buffer = PixelBuffer::new(512, 8);
        for _ in 0..4 {
            component
                .paint_raster(&theme, SurfaceExtent::unpadded(512, 8), &mut buffer, 1.0)
                .unwrap();
        }
        let frames = 300u32;
        let started = Instant::now();
        for _ in 0..frames {
            component
                .paint_raster(&theme, SurfaceExtent::unpadded(512, 8), &mut buffer, 1.0)
                .unwrap();
        }
        let elapsed = started.elapsed();
        let compiles = component.keyframe_rule_compilations;
        eprintln!(
            "{nodes} animated nodes: {frames} frames {elapsed:?} ({:.1} us/frame); {compiles} rule compilations",
            elapsed.as_secs_f64() * 1e6 / f64::from(frames)
        );
        let per_instance = compiles as f64 / nodes as f64;
        if nodes == 100 {
            println!("MESH_PERF metric=keyframe_compilations_per_instance value={per_instance:.6}");
        }
        assert!(
            per_instance <= 1.0,
            "keyframe rules compile once per instance, not per frame"
        );
    }
}

#[test]
fn hover_and_transition_damage_matches_full_repaint() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    for scale in [1.0, 1.25, 2.0] {
        for hover_style in [
            "background: #58a4dc; border-radius: 12px; box-shadow: 3px 2px 4px #0008;",
            "opacity: 0.4; transform: translateX(8px) scale(1.1);",
            "width: 84px; padding: 4px;",
        ] {
            let source = format!(
                r#"
<template><column class="scene"><box class="target" /><box class="other" /></column></template>
<style>
.scene {{ width: 240px; height: 160px; padding: 20px; gap: 16px; background: linear-gradient(#1c2840, #697885); }}
.target {{ width: 64px; height: 40px; background: #d35770; border: 2px solid #eee; border-radius: 6px; transition: all 60ms linear; }}
.target:hover {{ {hover_style} }}
.other {{ width: 140px; height: 30px; background: #32a589; border-radius: 9px; }}
</style>"#
            );
            let mut component = test_frontend_component(&source);
            let width = (240.0 * scale) as u32;
            let height = (160.0 * scale) as u32;
            let extent = SurfaceExtent::unpadded(240, 160);
            let mut buffer = PixelBuffer::new(width, height);
            for _ in 0..3 {
                component
                    .paint_raster(&theme, extent, &mut buffer, scale)
                    .unwrap();
            }
            component.take_present_damage();
            let mut partial_frames = 0;
            for hovered in [true, false, true, false] {
                let event = if hovered {
                    ComponentInput::PointerMove { x: 40.0, y: 35.0 }
                } else {
                    ComponentInput::PointerLeave
                };
                component.handle_input(&theme, 240, 160, event).unwrap();
                assert!(
                    !component.surface_pixels_invalid,
                    "interaction keeps retained pixels"
                );
                for frame in 0..9 {
                    component
                        .paint_raster(&theme, extent, &mut buffer, scale)
                        .unwrap();
                    assert!(
                        !component.surface_pixels_invalid,
                        "animation keeps retained pixels"
                    );
                    let selected = component.retained_display_list.select_paint_commands(
                        Some(DamageRect {
                            x: 0,
                            y: 0,
                            width: 240,
                            height: 160,
                        }),
                        mesh_core_render::DisplayListRepaintPolicy::FullSurface,
                    );
                    let mut fresh = PixelBuffer::new(width, height);
                    mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics(
                        &selected,
                        &mut fresh,
                        scale,
                        None,
                        None,
                        None,
                        Some(component.id()),
                    );
                    let differing = buffer
                        .data()
                        .chunks(4)
                        .zip(fresh.data().chunks(4))
                        .filter(|(painted, full)| painted != full)
                        .count();
                    assert_eq!(
                        differing, 0,
                        "scale {scale}, hover {hovered}, frame {frame}, {hover_style}"
                    );
                    if component
                        .take_present_damage()
                        .iter()
                        .any(|rect| rect.width < 240 || rect.height < 160)
                    {
                        partial_frames += 1;
                    }
                    mesh_core_scripting::clock::sleep(Duration::from_millis(10));
                }
            }
            // A layout animation repaints the whole surface while painted
            // boxes move; the other styles keep the retained diff.
            let moves_layout = hover_style.starts_with("width");
            assert!(
                partial_frames > 0 || moves_layout,
                "retained diff must produce partial damage"
            );
        }
    }
}

#[test]
fn paint_only_hover_skips_layout_and_layout_rules_still_reflow() {
    let theme = default_theme();
    for (property, needs_layout) in [
        (
            "background: #e34; opacity: 0.7; transform: scale(1.1);",
            false,
        ),
        ("width: 90px;", true),
        ("font-size: 24px;", true),
        ("--child-width: 90px;", true),
    ] {
        let source = format!(
            r#"
<template><row><box class="target" /><box class="sibling" /></row></template>
<style>
row {{ width: 240px; height: 80px; }}
.target {{ width: 60px; height: 40px; background: #48a; }}
.target:hover {{ {property} }}
.sibling {{ width: 20px; height: 20px; background: #6b5; }}
</style>"#
        );
        let mut component = test_frontend_component(&source);
        let mut buffer = PixelBuffer::new(240, 80);
        let extent = SurfaceExtent::unpadded(240, 80);
        for _ in 0..3 {
            component
                .paint_raster(&theme, extent, &mut buffer, 1.0)
                .unwrap();
        }
        component.set_profiling_enabled(true);
        component.take_profiling_records();
        component
            .handle_input(
                &theme,
                240,
                80,
                ComponentInput::PointerMove { x: 20.0, y: 20.0 },
            )
            .unwrap();
        assert_eq!(
            component.dirty_types.contains(ComponentDirtyFlags::LAYOUT),
            needs_layout,
            "{property}"
        );
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
        assert_eq!(
            component
                .take_profiling_records()
                .iter()
                .any(|record| record.stage == mesh_core_debug::ProfilingStage::Layout),
            needs_layout,
            "{property}"
        );
        if property.starts_with("width") {
            let target =
                first_node_by_class(component.last_tree.as_ref().unwrap(), "target").unwrap();
            assert_eq!(target.layout.width, 90.0);
        }
    }
}

#[test]
fn user_part_hover_rules_schedule_restyle_and_classify_layout() {
    for (declarations, needs_layout) in [("opacity: 0.4", false), ("width: 90px", true)] {
        let mut theme = default_theme();
        theme
            .set_user_stylesheet(&format!(
                "@test/reactive-surface::part(target):hover {{ {declarations}; }}"
            ))
            .unwrap();
        let mut component = test_frontend_component(
            r#"
<template><row><box part="target" class="target"/><box class="sibling"/></row></template>
<style>row { width: 240px; height: 80px; } .target { width: 60px; height: 40px; } .sibling { width: 20px; height: 20px; }</style>"#,
        );
        let mut buffer = PixelBuffer::new(240, 80);
        let extent = SurfaceExtent::unpadded(240, 80);
        for _ in 0..3 {
            component
                .paint_raster(&theme, extent, &mut buffer, 1.0)
                .unwrap();
        }
        component.take_profiling_records();
        component
            .handle_input(
                &theme,
                240,
                80,
                ComponentInput::PointerMove { x: 20.0, y: 20.0 },
            )
            .unwrap();
        assert_eq!(
            component.dirty_types.contains(ComponentDirtyFlags::LAYOUT),
            needs_layout
        );
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
        let target = first_node_by_class(component.last_tree.as_ref().unwrap(), "target").unwrap();
        if needs_layout {
            assert_eq!(target.layout.width, 90.0);
        } else {
            assert_eq!(target.computed_style.opacity, 0.4);
        }
    }
}

#[test]
fn stepped_animation_sleeps_through_its_plateaus() {
    let mut component = test_frontend_component(
        r#"
<template><box class="caret" /></template>
<style>
.caret { width: 2px; height: 20px; background: white; animation: blink 400ms steps(1) infinite; }
@keyframes blink {
  50% { opacity: 0; }
  100% { opacity: 0; }
}
</style>
"#,
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(40, 40);
    let mut buffer = PixelBuffer::new(40, 40);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    // The first paint schedules its own follow-up frame.
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let (until, _) = component
        .animation_hold
        .expect("a stepped animation holds until its next step");
    assert!(until > std::time::Instant::now());
    assert!(
        !component.wants_render(),
        "a plateau must not request a frame"
    );
    assert!(component.wants_tick());
    assert_eq!(component.next_tick_deadline(), Some(until));

    while std::time::Instant::now() < until {
        std::thread::sleep(until - std::time::Instant::now());
    }
    assert!(
        component.wants_render(),
        "the step boundary requests a frame"
    );
    component.tick().unwrap();
    let opacity_before = component.last_tree.as_ref().unwrap().children[0]
        .computed_style
        .opacity;
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let opacity_after = component.last_tree.as_ref().unwrap().children[0]
        .computed_style
        .opacity;
    assert_ne!(
        opacity_before, opacity_after,
        "the woken frame shows the step"
    );
    assert!(
        component
            .animation_hold
            .is_some_and(|(next, _)| next > until)
    );
}

#[test]
fn continuous_animation_keeps_requesting_frames() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel" /></template>
<style>
.panel { width: 10px; height: 10px; animation: fade 400ms linear infinite; }
@keyframes fade { 100% { opacity: 0; } }
</style>
"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(40, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(40, 40), &mut buffer, 1.0)
        .unwrap();
    assert!(component.animation_hold.is_none());
    assert!(component.wants_render());
}

#[test]
fn animation_frame_visits_registered_nodes_and_full_diff_finds_no_omissions() {
    let mut source = String::from(r#"<template><row><box class="animated" />"#);
    for _ in 0..1024 {
        source.push_str("<box />");
    }
    source.push_str(
        r#"</row></template><style>
.animated { width: 10px; height: 10px; animation: pulse 1000ms linear infinite; }
@keyframes pulse { 0% { opacity: 0; } 100% { opacity: 1; } }
</style>"#,
    );
    let mut component = test_frontend_component(&source);
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(120, 40);
    for _ in 0..3 {
        component
            .paint_raster(&theme, SurfaceExtent::unpadded(120, 40), &mut pixels, 1.0)
            .unwrap();
    }
    assert!(
        component
            .take_invalidation_snapshot()
            .unwrap()
            .node_visits
            .is_empty()
    );
    component.set_profiling_enabled(true);
    for elapsed in [100, 250, 500, 750] {
        component.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
        paint_keyframe_frame_at(&mut component, Duration::from_millis(elapsed));
        let counts = component.take_invalidation_snapshot().unwrap().node_visits;
        assert_eq!(counts["animation_sample"], 1);
        assert_eq!(counts["annotation"], 0);
        assert_eq!(counts["restyle_scan"], 0);
        assert_eq!(counts["animation_previous_style"], 1);
        assert_eq!(counts["retained_discovery"], 0);
        assert_eq!(counts["validation"], 0);
        assert!(counts["retained_sync"] <= 3);
        assert!(counts["animation_lookup"] <= 8);
        assert_eq!(component.animation_nodes_visited, 1);
        assert!(component.retained_tree.last_selected_node_count <= 3);
        let tree = component.last_tree.clone().unwrap();
        let missed = component.retained_tree.update(&tree);
        assert!(!missed.any(), "sparse animation missed {missed:?}");
        assert!(component.retained_tree.render_dirty_node_ids().is_empty());
    }
}

fn hover_scope_source(clean_siblings: usize) -> String {
    let mut source = String::from(
        r#"<template><row class="strip"><box class="tile"><text class="label">a</text></box><box class="tile"><text class="label">b</text></box>"#,
    );
    for _ in 0..clean_siblings {
        source.push_str(r#"<box class="clean" />"#);
    }
    source.push_str(
        r#"</row></template><style>
.strip { width: 120px; height: 40px; }
.tile { width: 20px; height: 20px; color: #000000; }
.tile:hover { background-color: #ff0000; color: #0000ff; }
.clean { width: 0px; height: 0px; }
</style>"#,
    );
    source
}

fn hover_tile(component: &mut FrontendSurfaceComponent, theme: &Theme, index: usize) {
    let tree = component.last_tree.as_ref().unwrap();
    let key = first_node_by_tag(tree, "row").unwrap().children[index]
        .mesh_key()
        .unwrap()
        .to_owned();
    let (left, top, right, bottom) = find_node_bounds_by_key(tree, &key, 0.0, 0.0).unwrap();
    component
        .handle_input(
            theme,
            120,
            40,
            ComponentInput::PointerMove {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
            },
        )
        .unwrap();
}

/// Hover frames visit the hovered item's nodes, not the tree: annotation,
/// restyle, semantic and retained work stay flat as clean siblings grow. A
/// full diff finds nothing missed, a twin on the full walks paints and styles
/// identically, and a rebuild reproduces the twin's styles.
#[test]
fn hover_frame_visits_scale_with_the_hovered_item_not_the_tree() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 40);
    let mut per_size = Vec::new();
    for clean_siblings in [16, 1024] {
        let source = hover_scope_source(clean_siblings);
        let mut scoped = test_frontend_component(&source);
        let mut full = test_frontend_component(&source);
        full.force_full_interaction_frames = true;
        let mut scoped_pixels = PixelBuffer::new(120, 40);
        let mut full_pixels = PixelBuffer::new(120, 40);
        for component in [&mut scoped, &mut full] {
            reduce_motion(component);
        }
        for _ in 0..3 {
            scoped
                .paint_raster(&theme, extent, &mut scoped_pixels, 1.0)
                .unwrap();
            full.paint_raster(&theme, extent, &mut full_pixels, 1.0)
                .unwrap();
        }
        scoped.set_profiling_enabled(true);
        let _ = scoped.take_invalidation_snapshot();
        let mut visits = Vec::new();
        for tile in [0, 1, 0] {
            hover_tile(&mut scoped, &theme, tile);
            hover_tile(&mut full, &theme, tile);
            scoped
                .paint_raster(&theme, extent, &mut scoped_pixels, 1.0)
                .unwrap();
            full.paint_raster(&theme, extent, &mut full_pixels, 1.0)
                .unwrap();
            let counts = scoped.take_invalidation_snapshot().unwrap().node_visits;
            assert_eq!(counts["retained_discovery"], 0, "{counts:?}");
            visits.push([
                counts["annotation"],
                counts["restyle_scan"],
                counts["retained_lookup"],
                counts["retained_sync"],
                counts["accessibility_project"],
            ]);

            let tree = scoped.last_tree.clone().unwrap();
            let missed = scoped.retained_tree.update(&tree);
            assert!(!missed.any(), "scoped hover missed {missed:?}");
            assert_eq!(scoped_pixels.data(), full_pixels.data());
            let (mut scoped_styles, mut full_styles) = (Vec::new(), Vec::new());
            computed_styles(&tree, &mut scoped_styles);
            computed_styles(full.last_tree.as_ref().unwrap(), &mut full_styles);
            assert!(scoped_styles == full_styles, "computed styles diverged");
        }
        let hovered = first_node_by_tag(scoped.last_tree.as_ref().unwrap(), "row")
            .unwrap()
            .children[0]
            .clone();
        assert!(hovered.state.contains(NodeState::HOVERED));
        assert!(scoped.scoped_annotation_frames >= 3);
        // Targeted restyles keep the surface root's inherited text values.
        let mut retained_styles = Vec::new();
        computed_styles(full.last_tree.as_ref().unwrap(), &mut retained_styles);
        full.invalidate(ComponentDirtyFlags::TREE_REBUILD);
        full.paint_raster(&theme, extent, &mut full_pixels, 1.0)
            .unwrap();
        let mut rebuilt_styles = Vec::new();
        computed_styles(full.last_tree.as_ref().unwrap(), &mut rebuilt_styles);
        assert!(
            retained_styles == rebuilt_styles,
            "targeted restyle drifted from a rebuild"
        );
        per_size.push(visits);
    }
    assert_eq!(
        per_size[0], per_size[1],
        "hover visits grew with clean siblings"
    );
}

#[test]
fn transition_and_lifecycle_frames_visit_only_changed_nodes() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 40);
    let mut by_size = Vec::new();
    for count in [16, 1024] {
        let mut source = String::from("<template><row>");
        for _ in 0..count {
            source.push_str("<box class=\"clean\" />");
        }
        source.push_str(r#"<box class="target" /></row></template><style>
row { width: 120px; height: 40px; transition: none; }
.clean { width: 0; height: 0; transition: none; }
.target { width: 20px; height: 20px; background: #000000; transition: background-color 1000ms linear; }
.target:hover, .target.mesh-surface-entering { background: #ff0000; }
</style>"#);
        let mut scoped = test_frontend_component(&source);
        let mut full = test_frontend_component(&source);
        full.force_full_interaction_frames = true;
        reduce_motion(&mut scoped);
        reduce_motion(&mut full);
        let mut actual = PixelBuffer::new(120, 40);
        let mut expected = PixelBuffer::new(120, 40);
        for _ in 0..3 {
            scoped
                .paint_raster(&theme, extent, &mut actual, 1.0)
                .unwrap();
            full.paint_raster(&theme, extent, &mut expected, 1.0)
                .unwrap();
        }
        let target = first_node_by_tag(scoped.last_tree.as_ref().unwrap(), "row")
            .unwrap()
            .children[count]
            .mesh_key()
            .unwrap()
            .to_owned();
        scoped.set_profiling_enabled(true);
        let mut visits = Vec::new();
        for stage in 0..4 {
            for component in [&mut scoped, &mut full] {
                match stage {
                    0 => {
                        component.hovered_path = vec![runtime_node_id_for_key(&target)];
                    }
                    1 => {
                        component.hovered_path.clear();
                        component.set_entering_child_keys(HashSet::from([target.clone()]));
                    }
                    2 => {
                        component.set_entering_child_keys(HashSet::new());
                    }
                    _ => {}
                }
                component.invalidate_interaction_restyle();
            }
            scoped
                .paint_raster(&theme, extent, &mut actual, 1.0)
                .unwrap();
            full.paint_raster(&theme, extent, &mut expected, 1.0)
                .unwrap();
            let counts = scoped.take_invalidation_snapshot().unwrap().node_visits;
            assert_eq!(counts["validation"], 0, "stage {stage}: {counts:?}");
            assert!(
                counts["animation_previous_style"] <= 1,
                "stage {stage}: {counts:?}"
            );
            visits.push([
                counts["animation_previous_style"],
                counts["animation_sample"],
                counts["display_ancestors"],
            ]);
            assert_eq!(actual.data(), expected.data(), "stage {stage}");
            if stage >= 2 {
                let node = find_node_by_key(scoped.last_tree.as_ref().unwrap(), &target).unwrap();
                assert!(
                    !node
                        .attributes
                        .text(Prop::Class)
                        .unwrap_or_default()
                        .contains("mesh-surface-entering")
                );
            }
            let tree = scoped.last_tree.clone().unwrap();
            let missed = scoped.retained_tree.update(&tree);
            assert!(!missed.any(), "stage {stage}: {missed:?}");
            let (mut a, mut b) = (Vec::new(), Vec::new());
            computed_styles(&tree, &mut a);
            computed_styles(full.last_tree.as_ref().unwrap(), &mut b);
            assert!(a == b, "stage {stage}: styles diverged");
        }
        by_size.push(visits);
    }
    assert_eq!(by_size[0], by_size[1]);
}

/// Every node of an entering popover carries the lifecycle class; only those
/// it restyles, by rule or by inheritance, count as changed.
#[test]
fn popover_lifecycle_frames_restyle_only_nodes_the_class_reaches() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(120, 80);
    let mut by_size = Vec::new();
    // A descendant selector on the class reaches the whole subtree.
    for (count, descendant_rule) in [(8, false), (256, false), (8, true)] {
        let mut source = String::from(
            r#"<template><column><button ref="trigger">Open</button><popover class="pop" open="{open}" anchor-ref="trigger">"#,
        );
        for _ in 0..count {
            source.push_str(r#"<box class="clean" />"#);
        }
        source.push_str(
            r#"<box class="led" /><box class="own" /><box class="spin" /></popover></column></template>
<script lang="luau">open = true</script>
<style>
.pop { width: 60px; height: 40px; background: #000000; transition: none; }
.pop.mesh-surface-entering { background: #ff0000; }
.clean { width: 1px; height: 1px; transition: none; }
.own { width: 4px; height: 4px; background: #0000ff; transition: none; }
.own.mesh-surface-entering { background: #00ff00; }
.led { width: 4px; height: 4px; background: #0000ff; transition: none; }
.spin { width: 4px; height: 4px; animation: pulse 1000ms linear infinite; }
@keyframes pulse { from { opacity: 1; } to { opacity: 0.2; } }
"#,
        );
        if descendant_rule {
            source.push_str(".pop.mesh-surface-entering .led { background: #00ff00; }");
        }
        source.push_str("</style>");
        let mut scoped = test_frontend_component(&source);
        let mut full = test_frontend_component(&source);
        full.force_full_interaction_frames = true;
        let mut pixels = PixelBuffer::new(120, 80);
        for component in [&mut scoped, &mut full] {
            for _ in 0..3 {
                component
                    .paint_raster(&theme, extent, &mut pixels, 1.0)
                    .unwrap();
            }
        }
        let tree = scoped.last_tree.as_ref().unwrap();
        let key = first_node_with_class_token(tree, "pop")
            .unwrap()
            .mesh_key()
            .unwrap()
            .to_owned();
        let clean = first_node_with_class_token(tree, "clean").unwrap().id;
        let spin = first_node_with_class_token(tree, "spin").unwrap().id;
        let led_color = |component: &FrontendSurfaceComponent| {
            first_node_with_class_token(component.last_tree.as_ref().unwrap(), "led")
                .unwrap()
                .computed_style
                .background_color
        };
        let resting = led_color(&scoped);
        let mut restyled = Vec::new();
        for entering in [true, false] {
            let keys: HashSet<_> = entering.then(|| key.clone()).into_iter().collect();
            for component in [&mut scoped, &mut full] {
                component.set_entering_child_keys(keys.clone());
                component
                    .paint_raster(&theme, extent, &mut pixels, 1.0)
                    .unwrap();
            }
            let nodes = scoped.frame_restyled_nodes.clone().expect("scoped restyle");
            assert_eq!(
                nodes.contains(&clean),
                descendant_rule,
                "entering {entering}"
            );
            restyled.push(nodes.len());
            assert_eq!(led_color(&scoped) != resting, entering && descendant_rule);
            assert_eq!(led_color(&scoped), led_color(&full));
            let tree = scoped.last_tree.clone().unwrap();
            let own = first_node_with_class_token(&tree, "own").unwrap();
            assert!(nodes.contains(&own.id));
            let expected = first_node_with_class_token(full.last_tree.as_ref().unwrap(), "own");
            assert_eq!(
                own.computed_style.background_color,
                expected.unwrap().computed_style.background_color
            );
            // Skipped nodes keep their recorded class while the marker is
            // applied, so the record is exact again once it is gone.
            if !entering {
                let missed = scoped.retained_tree.update(&tree);
                assert!(!missed.any(), "{missed:?}");
            }
            assert!(
                scoped
                    .keyframe_animation_slots
                    .keys()
                    .any(|(id, _)| *id == spin),
                "the descendant's keyframes keep running"
            );
        }
        by_size.push(restyled);
    }
    assert_eq!(by_size[0], by_size[1], "restyles grew with clean rows");
}

#[test]
fn animation_reports_clamped_radius_even_when_the_effective_sample_is_unchanged() {
    let mut component = test_frontend_component(
        r#"<template><box style="width: 18px; height: 18px; border-radius: 9999px; transition: border-radius 100ms linear" /></template>"#,
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(40, 40);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(40, 40), &mut buffer, 1.0)
        .unwrap();
    let mut tree = component.last_tree.clone().unwrap();
    let target = &mut tree.children[0];
    let id = target.id;
    target.computed_style.border_radius = mesh_core_elements::Corners::all(9999.0);
    let props = component.surface_css_props();
    let dirty = component.apply_style_animations_with_previous(&mut tree, &HashMap::new(), &props);
    assert_eq!(
        tree.children[0].computed_style.border_radius,
        mesh_core_elements::Corners::all(9.0)
    );
    assert!(
        dirty.contains(&id),
        "the stored style changed despite an equal effective radius"
    );
    assert!(component.frame_dirty.iter().any(
        |(node, change)| node == id && change.contains(mesh_core_elements::ChangeClass::PAINT)
    ));
}

/// A keyed-list `class:` patch must start its layout animation in the frame
/// that applies it, painting from the old box rather than flashing the end
/// state.
#[test]
fn keyed_list_class_patch_starts_layout_transition_in_its_own_frame() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = test_frontend_component(
        r#"
<template>
  <row class="strip">
    {#for item in items key={item.id}}
      <button class="dot" class:on={item.on} onclick={pick(item.id)} />
    {/for}
  </row>
</template>
<script lang="luau">
local active = 1
items = {}
local function rebuild()
    local list = {}
    for id = 1, 3 do
        list[#list + 1] = { id = id, on = id == active }
    end
    items = list
end
rebuild()
function pick(id)
    active = id
    rebuild()
end
</script>
<style>
.strip { width: 300px; height: 20px; gap: 4px; }
.dot { width: 10px; height: 10px; padding: 0; transition: width 400ms linear; }
.on { width: 40px; }
</style>
"#,
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(300, 20);
    let mut buffer = PixelBuffer::new(300, 20);
    let widths = |component: &FrontendSurfaceComponent| -> Vec<f32> {
        let mut out = Vec::new();
        fn walk(node: &WidgetNode, out: &mut Vec<f32>) {
            if node
                .attributes
                .get(Prop::Class)
                .is_some_and(|c| c.split_whitespace().any(|t| t == "dot"))
            {
                out.push(node.paint_layout().width);
            }
            node.children.iter().for_each(|child| walk(child, out));
        }
        walk(component.last_tree.as_ref().unwrap(), &mut out);
        out
    };
    let deadline = mesh_core_scripting::clock::now() + std::time::Duration::from_secs(3);
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    while component.wants_render() && mesh_core_scripting::clock::now() < deadline {
        mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(8));
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    }
    assert_eq!(widths(&component), [40.0, 10.0, 10.0]);

    let tree = component.last_tree.as_ref().unwrap();
    let mut dots = Vec::new();
    fn keys(node: &WidgetNode, out: &mut Vec<String>) {
        if node
            .attributes
            .get(Prop::Class)
            .is_some_and(|c| c.split_whitespace().any(|t| t == "dot"))
        {
            out.push(node.mesh_key().unwrap().to_owned());
        }
        node.children.iter().for_each(|child| keys(child, out));
    }
    keys(tree, &mut dots);
    component.focused_key = Some(dots[1].clone());
    component
        .handle_input(
            &theme,
            300,
            20,
            ComponentInput::KeyPressed {
                key: "Enter".into(),
                modifiers: Default::default(),
            },
        )
        .unwrap();
    let mut frames = Vec::new();
    for _ in 0..4 {
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
        frames.push(widths(&component));
        mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(16));
    }
    eprintln!("{frames:?}");
    let first = &frames[0];
    assert!(
        first[1] < 25.0 && first[0] > 25.0,
        "first frame shows the start of the transition: {frames:?}"
    );
    for pair in frames.windows(2) {
        assert!(
            pair[1][1] >= pair[0][1],
            "the growing item never shrinks: {frames:?}"
        );
        assert!(
            pair[1][0] <= pair[0][0],
            "the shrinking item never grows: {frames:?}"
        );
    }
}

/// A binding patch that resizes scrolled content re-measures overflow for the
/// changed nodes and their ancestors after layout, matching a full re-measure,
/// and keeps the following frames on scoped annotation.
#[test]
fn layout_patch_remeasures_scroll_extents_without_a_full_annotation() {
    let mut component = test_frontend_component(
        r#"
<template>
  <column class="page">
    <button class="grow" onclick={grow()} />
    <column class="scroller">
      <box class="item" style:height={tall .. "px"} />
      <box class="item" />
    </column>
  </column>
</template>
<script lang="luau">
tall = 40
function grow()
    tall = tall + 60
end
</script>
<style>
.page { width: 200px; height: 200px; }
.grow { width: 20px; height: 20px; }
.scroller { height: 100px; overflow-y: scroll; }
.item { width: 100px; height: 40px; flex-shrink: 0; }
</style>
"#,
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(200, 200);
    let mut buffer = PixelBuffer::new(200, 200);
    for _ in 0..3 {
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    }
    let max_y = |component: &FrontendSurfaceComponent| {
        first_node_with_class_token(component.last_tree.as_ref().unwrap(), "scroller")
            .and_then(|node| node.scroll_metrics)
            .map(|metrics| metrics.max_y)
            .unwrap()
    };
    assert_eq!(max_y(&component), 0.0);
    let button = first_node_by_class(component.last_tree.as_ref().unwrap(), "grow")
        .unwrap()
        .mesh_key()
        .unwrap()
        .to_owned();
    let mut previous = 0.0;
    for _ in 0..2 {
        component.focused_key = Some(button.clone());
        component
            .handle_input(&theme, 200, 200, ComponentInput::KeyPressed { key: "Enter".into(), modifiers: Default::default() })
            .unwrap();
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        assert!(max_y(&component) > previous, "the patch frame reports the grown extent");
        previous = max_y(&component);
        let mut full = component.last_tree.clone().unwrap();
        let mut offsets = component.scroll_offsets.clone();
        mesh_core_interaction::annotate_overflow_tree(&mut full, &mut offsets);
        let refreshed = first_node_with_class_token(&full, "scroller").unwrap().scroll_metrics;
        assert_eq!(
            first_node_with_class_token(component.last_tree.as_ref().unwrap(), "scroller").unwrap().scroll_metrics,
            refreshed
        );
        assert!(component.scoped_annotation_inputs.is_some(), "the next frame stays scoped");
    }
}

#[test]
fn animation_target_coverage_requires_every_node_to_be_in_a_realized_popup() {
    let mut component = test_frontend_component("<template><box /></template>");
    let popup_key = "root/popup";
    let animated_key = "root/popup/animated";
    let mut animated = event_node("box", animated_key, 0.0, 0.0, 20.0, 20.0, &[]);
    animated.id = runtime_node_id_for_key(animated_key);
    let animated_id = animated.id;
    let mut popup = event_node("box", popup_key, 0.0, 0.0, 40.0, 40.0, &[]);
    popup.id = runtime_node_id_for_key(popup_key);
    popup.children = vec![animated].into();
    let mut tree = root_with(vec![popup]);
    tree.id = runtime_node_id_for_key("root");
    component.last_frame_snapshot =
        Some(mesh_core_elements::FrameSnapshot::complete(&tree, 1, None).unwrap());
    component.animation_only_dirty = true;
    component
        .entering_child_keys
        .insert(animated_key.to_owned());
    assert_eq!(
        component.animation_child_render_targets(&[popup_key]),
        Some(vec![popup_key.to_owned()])
    );
    // A completed parent animation with forwards fill remains registered.
    // Its retained final value must not make the parent an animation target.
    let parent_slot = (tree.id, 0);
    component.keyframe_animation_slots.insert(
        parent_slot,
        mesh_core_animation::AnimationInstanceId::new(tree.id, 0, 1),
    );
    component.keyframe_animation_lifecycles.insert(
        parent_slot,
        mesh_core_animation::AnimationLifecycle::Completed,
    );
    assert_eq!(
        component.animation_child_render_targets(&[popup_key]),
        Some(vec![popup_key.to_owned()])
    );
    component.keyframe_animation_lifecycles.insert(
        parent_slot,
        mesh_core_animation::AnimationLifecycle::Continued,
    );
    assert_eq!(component.animation_child_render_targets(&[popup_key]), None);
    component.keyframe_animation_slots.remove(&parent_slot);
    component.keyframe_animation_lifecycles.remove(&parent_slot);
    assert_eq!(component.animation_child_render_targets(&[]), None);
    component.entering_child_keys.insert("missing".to_owned());
    assert_eq!(component.animation_child_render_targets(&[popup_key]), None);
    component.entering_child_keys.remove("missing");
    component.entering_child_keys.insert("root".to_owned());
    assert_eq!(component.animation_child_render_targets(&[popup_key]), None);
    component.entering_child_keys.remove("root");
    component.surface_exiting = true;
    assert_eq!(component.animation_child_render_targets(&[popup_key]), None);
    component.surface_exiting = false;
    component.animation_only_dirty = false;
    assert_eq!(component.animation_child_render_targets(&[popup_key]), None);
    assert!(
        component
            .last_frame_snapshot
            .as_ref()
            .unwrap()
            .node_by_id(animated_id)
            .is_some()
    );
}

#[test]
fn border_width_keyframes_keep_geometry_and_hit_bounds_in_sync() {
    let mut component = test_frontend_component(
        r#"
<template><box class="panel"><button ref="target" onclick={activate} /></box></template>
<script lang="luau">function activate() end</script>
<style>
.panel { width: 100px; height: 40px; animation: grow 1000ms linear forwards; }
button { width: 20px; height: 10px; }
@keyframes grow { 0% { border-width: 0px; } 100% { border-width: 10px; } }
</style>
"#,
    );
    let mut buffer = PixelBuffer::new(120, 40);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(120, 40),
            &mut buffer,
            1.0,
        )
        .unwrap();
    for elapsed in [250, 500, 750, 1100] {
        component.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
        paint_keyframe_frame_at(&mut component, Duration::from_millis(elapsed));
        let tree = component.last_tree.as_ref().unwrap();
        let mut expected = tree.clone();
        mesh_core_elements::LayoutEngine::compute(&mut expected, 120.0, 40.0);
        fn target(node: &WidgetNode) -> Option<&WidgetNode> {
            if node
                .attributes
                .get(mesh_core_elements::Prop::Ref)
                .is_some_and(|value| value == "target")
            {
                return Some(node);
            }
            node.children.iter().find_map(target)
        }
        let key = target(tree).unwrap().mesh_key().unwrap();
        let actual = find_node_bounds_by_key(tree, key, 0.0, 0.0).unwrap();
        let full = find_node_bounds_by_key(&expected, key, 0.0, 0.0).unwrap();
        assert_eq!(actual, full, "elapsed={elapsed}");
        let (l, t, r, b) = full;
        assert_eq!(
            mesh_core_interaction::pointer_hit_test(tree, (l + r) / 2.0, (t + b) / 2.0),
            mesh_core_interaction::pointer_hit_test(&expected, (l + r) / 2.0, (t + b) / 2.0)
        );
        assert!(
            l >= if elapsed >= 1000 {
                10.0
            } else {
                elapsed as f32 / 100.0 - 1.0
            }
        );
    }
}

/// Children that leave the box of an animated-transform container are drawn on
/// every frame and leave nothing behind, whatever that box is.
#[test]
fn animated_containers_repaint_children_outside_their_box() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(240, 120);
    for strip in [
        "width: 0; height: 60px;",
        "width: 0; height: 0;",
        "position: absolute; left: 50%; width: 0; height: 60px;",
        "position: absolute; left: 0; top: 0; width: 200px; height: 60px;",
    ] {
        for stage in ["", "overflow: hidden; transform: skewX(-12deg);"] {
            let source = format!(
                r#"
<template><box class="scene"><box class="stage"><box class="strip">
<box class="card a" /><box class="card b"><box class="art" /></box><box class="card c" />
</box></box></box></template>
<style>
.scene {{ width: 240px; height: 120px; background: linear-gradient(#1c2840, #697885); }}
.stage {{ position: absolute; left: 20px; top: 20px; width: 200px; height: 80px; {stage} }}
.strip {{ {strip} animation: slide 180ms linear infinite alternate; }}
@keyframes slide {{ from {{ transform: translateX(-70px); }} to {{ transform: translateX(60px); }} }}
.card {{ position: absolute; top: 5px; width: 50px; height: 60px; }}
.a {{ left: -40px; background: #d35770; }}
.b {{ left: 30px; background: #32a589; transform: skewX(12deg); overflow: hidden; }}
.c {{ left: 170px; background: #eec04d; box-shadow: 0 8px 0 #000; }}
.art {{ width: 90px; height: 20px; background: #fff; }}
</style>"#
            );
            let mut component = test_frontend_component(&source);
            let mut buffer = PixelBuffer::new(240, 120);
            for frame in 0..24 {
                component
                    .paint_raster(&theme, extent, &mut buffer, 1.0)
                    .unwrap();
                let tree = component.last_tree.as_ref().unwrap();
                let mut list = mesh_core_render::RetainedDisplayList::default();
                list.update(tree, 240, 120, true, true);
                let selected = list.select_paint_commands(
                    Some(DamageRect {
                        x: 0,
                        y: 0,
                        width: 240,
                        height: 120,
                    }),
                    mesh_core_render::DisplayListRepaintPolicy::FullSurface,
                );
                let mut fresh = PixelBuffer::new(240, 120);
                mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics(
                    &selected,
                    &mut fresh,
                    1.0,
                    None,
                    None,
                    None,
                    Some(component.id()),
                );
                let differing = buffer
                    .data()
                    .chunks(4)
                    .zip(fresh.data().chunks(4))
                    .filter(|(painted, full)| painted != full)
                    .count();
                assert_eq!(differing, 0, "frame {frame}, strip {strip}, stage {stage}");
                let shown = buffer
                    .data()
                    .chunks(4)
                    .filter(|pixel| pixel[..3] == [0x89, 0xa5, 0x32])
                    .count();
                assert!(shown > 200, "{shown} card pixels, strip {strip}, stage {stage}");
                mesh_core_scripting::clock::sleep(Duration::from_millis(8));
            }
        }
    }
}

/// What a fade costs on CPU paint, for a popup its card fills and for a card in
/// a larger surface.
#[test]
#[ignore = "release fade damage profile"]
fn fading_popup_profile() {
    let theme = default_theme();
    let row = r#"<row class="row"><box class="icon" /><column class="copy"><text class="name">Balanced power</text><text class="note">Fans follow the load</text></column><box class="pill" /></row>"#;
    let shadow = "background: #20242e; border-radius: 18px; box-shadow: 0 8px 24px #0008;";
    for (name, (width, height), card) in [
        ("popup", (400, 440), shadow.to_owned()),
        ("card", (1280, 800), shadow.to_owned()),
        ("skewed card", (1280, 800), format!("{shadow} transform: skewX(-12deg);")),
    ] {
        let extent = SurfaceExtent::unpadded(width, height);
        let source = format!(
            r#"
<template><box class="scene"><box class="fade"><column class="card">{}</column></box></box></template>
<style>
.scene {{ width: {width}px; height: {height}px; background: linear-gradient(#1c2840, #697885); }}
.fade {{ position: absolute; left: 40px; top: 32px; width: 320px; height: 360px; animation: fade 400ms linear infinite alternate; }}
@keyframes fade {{ from {{ opacity: 0.02; }} to {{ opacity: 0.98; }} }}
.card {{ width: 320px; height: 360px; padding: 12px; gap: 8px; {card} }}
.row {{ width: 100%; height: 48px; align-items: center; gap: 10px; padding: 8px; background: #ffffff14; border-radius: 12px; }}
.icon {{ width: 32px; height: 32px; border-radius: 16px; background: linear-gradient(#58a4dc, #32a589); }}
.copy {{ flex-grow: 1; }}
.name {{ font-size: 14px; color: #fff; }}
.note {{ font-size: 11px; color: #ccd; }}
.pill {{ width: 44px; height: 22px; border-radius: 11px; background: #d35770; }}
</style>"#,
            row.repeat(6)
        );
        let mut component = test_frontend_component(&source);
        let mut buffer = PixelBuffer::new(width, height);
        for _ in 0..4 {
            component
                .paint_raster(&theme, extent, &mut buffer, 1.0)
                .unwrap();
        }
        component.take_present_damage();
        let mut times = Vec::new();
        let mut damaged = 0u64;
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(2));
            let started = Instant::now();
            component
                .paint_raster(&theme, extent, &mut buffer, 1.0)
                .unwrap();
            times.push(started.elapsed().as_secs_f64() * 1000.0);
            damaged += component
                .take_present_damage()
                .iter()
                .map(|rect| u64::from(rect.width) * u64::from(rect.height))
                .sum::<u64>();
        }
        times.sort_by(f64::total_cmp);
        println!(
            "MESH_PERF fading_popup {name}: frame p50 {:.2} ms, p90 {:.2} ms, {} px damaged per frame",
            times[100],
            times[180],
            damaged / 200
        );
    }
}

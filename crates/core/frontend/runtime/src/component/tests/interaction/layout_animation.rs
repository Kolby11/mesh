//! Layout changes animate the painted box while layout, hit testing and
//! semantics move to the final state at once.

use super::*;

const SOURCE: &str = r#"
<template>
  <column class="stage">
    <box class="card" class:wide={wide} onclick={toggle}>
      <text class="label">Label</text>
    </box>
    <box class="shown" hidden={not shown} />
    <box class="adder" onclick={add} />
    {#if extra}
    <box class="extra" />
    {/if}
  </column>
</template>
<script lang="luau">
wide = false
extra = false
shown = false
function toggle() wide = not wide end
function add() extra = true; shown = true end
</script>
<style>
.stage { width: 400px; height: 200px; }
.card { width: 100px; height: 40px; padding: 0; transition: width 200ms linear, background-color 200ms linear; }
.wide { width: 300px; }
.label { width: 60px; height: 20px; }
.extra { width: 50px; height: 10px; }
.shown { width: 50px; height: 10px; }
.adder { width: 10px; height: 10px; }
</style>
"#;

const WIDTH: u32 = 400;
const HEIGHT: u32 = 200;

fn paint(component: &mut FrontendSurfaceComponent) {
    let mut buffer = PixelBuffer::new(WIDTH, HEIGHT);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(WIDTH, HEIGHT),
            &mut buffer,
            1.0,
        )
        .unwrap();
}

fn settled() -> FrontendSurfaceComponent {
    let mut component = test_frontend_component(SOURCE);
    paint(&mut component);
    paint(&mut component);
    component
}

fn node<'a>(component: &'a FrontendSurfaceComponent, class: &str) -> &'a WidgetNode {
    first_node_by_class(component.last_tree.as_ref().unwrap(), class).unwrap()
}

fn call(component: &mut FrontendSurfaceComponent, class: &str, handler: &str) {
    let key = node(component, class).mesh_key().unwrap().to_owned();
    let tree = component.last_tree.take().unwrap();
    component.call_node_handler(&tree, &key, handler, &[]).unwrap();
    component.last_tree = Some(tree);
}

fn toggle(component: &mut FrontendSurfaceComponent) {
    call(component, "card", "click");
}

/// Paint until the animation settles, recording the card's painted width.
fn painted_widths(component: &mut FrontendSurfaceComponent) -> Vec<f32> {
    let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(3);
    let mut widths = Vec::new();
    loop {
        paint(component);
        let card = node(component, "card");
        assert_eq!(card.layout.width, 300.0, "layout lands on the final state");
        widths.push(card.paint_layout().width);
        if card.paint_geometry.is_none() || mesh_core_scripting::clock::now() > deadline {
            return widths;
        }
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
    }
}

#[test]
fn layout_change_paints_from_the_previous_rect_toward_the_final_layout() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = settled();
    toggle(&mut component);
    let widths = painted_widths(&mut component);
    assert!(widths.len() > 2, "{widths:?}");
    assert!(widths[0] < 200.0, "the first frame starts near the old box: {widths:?}");
    assert!(
        widths.windows(2).all(|pair| pair[1] >= pair[0]),
        "the painted width grows monotonically: {widths:?}"
    );
    assert_eq!(*widths.last().unwrap(), 300.0);
    // The last fraction of a pixel snaps onto the final box while the track
    // still has a moment to run.
    if let Some(ends_at) = component.layout_animator.next_deadline() {
        mesh_core_scripting::clock::sleep(ends_at.saturating_duration_since(mesh_core_scripting::clock::now()));
        paint(&mut component);
    }
    assert!(component.layout_animator.is_idle());
    // The label keeps its own final rect: content never re-wraps.
    assert_eq!(node(&component, "label").paint_geometry, None);
}

#[test]
fn hit_testing_uses_the_final_layout_while_painting_animates() {
    let mut component = settled();
    toggle(&mut component);
    paint(&mut component);
    let card = node(&component, "card");
    let painted = card.paint_layout();
    assert!(painted.width < 300.0, "{painted:?}");
    let (x, y) = (card.layout.x + 290.0, card.layout.y + 10.0);
    assert!(x > painted.x + painted.width, "probe lies outside the painted box");
    let path = mesh_core_interaction::find_node_path_at(component.last_tree.as_ref().unwrap(), x, y)
        .unwrap_or_default();
    assert!(
        path.iter().any(|key| Some(key.as_str()) == card.mesh_key()),
        "{path:?}"
    );
    assert!(
        component.painted_extents().is_none(),
        "painted extents cannot prune hit tests mid-animation"
    );
}

#[test]
fn css_geometry_transition_supplies_timing_but_never_interpolates_layout() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = settled();
    toggle(&mut component);
    paint(&mut component);
    assert_eq!(node(&component, "card").layout.width, 300.0);
    assert!(component.layout_animator.is_animating());
    let card_id = node(&component, "card").id;
    assert!(
        !component.transitions.contains_key(card_id),
        "no style transition interpolates the width"
    );
    let painted = painted_widths(&mut component);
    assert_eq!(*painted.last().unwrap(), 300.0);
}

#[test]
fn transition_none_lands_layout_changes_at_once() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let source = SOURCE.replace(
        "transition: width 200ms linear, background-color 200ms linear;",
        "transition: none;",
    );
    let mut component = test_frontend_component(&source);
    paint(&mut component);
    paint(&mut component);
    toggle(&mut component);
    assert_eq!(painted_widths(&mut component), [300.0]);
}

#[test]
fn reduced_motion_snaps_layout_changes() {
    let mut component = settled();
    reduce_motion(&mut component);
    toggle(&mut component);
    paint(&mut component);
    let card = node(&component, "card");
    assert_eq!(card.layout.width, 300.0);
    assert_eq!(card.paint_geometry, None);
    assert!(component.layout_animator.is_idle());
}

#[test]
fn direct_manipulation_snaps_layout_changes() {
    let mut component = settled();
    component.active_slider_id = Some(node(&component, "card").id);
    toggle(&mut component);
    paint(&mut component);
    assert_eq!(node(&component, "card").paint_geometry, None);
    assert!(component.layout_animator.is_idle());
}

#[test]
fn appearing_and_shown_nodes_do_not_animate() {
    let mut component = settled();
    call(&mut component, "adder", "click");
    paint(&mut component);
    assert_eq!(node(&component, "extra").paint_geometry, None);
    assert_eq!(node(&component, "shown").paint_geometry, None);
}

#[test]
fn retargeting_mid_flight_starts_from_the_painted_rect() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = settled();
    toggle(&mut component);
    paint(&mut component);
    mesh_core_scripting::clock::sleep(Duration::from_millis(60));
    paint(&mut component);
    let before = node(&component, "card").paint_layout().width;
    assert!(before > 100.0 && before < 300.0, "{before}");
    toggle(&mut component);
    paint(&mut component);
    let card = node(&component, "card");
    assert_eq!(card.layout.width, 100.0);
    let after = card.paint_layout().width;
    assert!(
        (after - before).abs() < 40.0,
        "the reversed animation continues from {before}, not the old target: {after}"
    );
}

#[test]
fn style_animation_that_moves_layout_is_not_interpolated_twice() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = test_frontend_component(
        r#"
<template>
  <column class="stage"><text class="label" class:big={big} onclick={grow}>Text</text></column>
</template>
<script lang="luau">
big = false
function grow() big = true end
</script>
<style>
.stage { width: 400px; height: 200px; }
.label { font-size: 12px; transition: font-size 200ms linear; }
.big { font-size: 24px; }
</style>
"#,
    );
    paint(&mut component);
    paint(&mut component);
    call(&mut component, "label", "click");
    for _ in 0..4 {
        paint(&mut component);
        assert_eq!(node(&component, "label").paint_geometry, None);
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
    }
}

const METER_SOURCE: &str = r#"
<template>
  <column class="stage">
    <box class="filler" />
    <box class="track" onclick={leap}><box class="fill" style:width={level .. "px"} onclick={bump} /></box>
  </column>
</template>
<script lang="luau">
level = 40
function bump() level += 4 end
function leap() level += 120 end
</script>
<style>
.stage { width: 400px; height: 200px; background-color: #101010; }
.filler { width: 400px; height: 120px; background-color: #202020; }
.track { width: 300px; height: 12px; background-color: #303030; }
.fill { height: 12px; background-color: #d0d0d0; transition: width 200ms linear; }
</style>
"#;

fn paint_into(component: &mut FrontendSurfaceComponent, buffer: &mut PixelBuffer) {
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(WIDTH, HEIGHT),
            buffer,
            1.0,
        )
        .unwrap();
}

#[test]
fn unattended_small_changes_land_without_animating() {
    let mut component = test_frontend_component(METER_SOURCE);
    paint(&mut component);
    paint(&mut component);
    call(&mut component, "fill", "click");
    paint(&mut component);
    let fill = node(&component, "fill");
    assert_eq!(fill.layout.width, 44.0);
    assert_eq!(fill.paint_geometry, None);
    assert!(component.layout_animator.is_idle());

    // The same change right after input is a response to it and glides.
    component.last_user_input = Some(Instant::now());
    call(&mut component, "fill", "click");
    paint(&mut component);
    assert!(component.layout_animator.is_animating());
}

#[test]
fn rigid_motion_damages_old_and_new_subtree_bounds() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = test_frontend_component(
        r#"
<template>
  <column class="stage">
    <row class="card" class:down={down} onclick={move_card}>
      <box class="dot"/>
    </row>
  </column>
</template>
<script lang="luau">
down = false
function move_card() down = true end
</script>
<style>
.stage { width: 400px; height: 200px; background: #182028; }
.card { width: 60px; height: 24px; background: #304050; transition: margin 300ms linear; }
.down { margin-top: 100px; }
.dot { width: 12px; height: 12px; background: #e0a040; }
</style>
"#,
    );
    let mut buffer = PixelBuffer::new(WIDTH, HEIGHT);
    paint_into(&mut component, &mut buffer);
    paint_into(&mut component, &mut buffer);
    call(&mut component, "card", "click");
    paint_into(&mut component, &mut buffer);
    component.take_present_damage();
    let mut frames = 0;
    while !component.layout_animator.is_idle() {
        let before = node(&component, "card").paint_layout();
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
        paint_into(&mut component, &mut buffer);
        let damage = component.take_present_damage();
        let card = node(&component, "card");
        let after = card.paint_layout();
        if !card.translate_paint_children || before == after {
            continue;
        }
        frames += 1;
        for rect in &damage {
            assert!(rect.width < WIDTH / 2, "{damage:?}");
        }
        for y in [before.y, after.y + after.height - 1.0] {
            assert!(
                damage
                    .iter()
                    .any(|rect| rect.y <= y as u32 && rect.y + rect.height > y as u32),
                "missing damage at {y}: {damage:?}"
            );
        }
    }
    assert!(frames > 0);
}

#[test]
fn moving_boxes_damage_their_parent_not_the_surface() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut component = test_frontend_component(METER_SOURCE);
    let mut buffer = PixelBuffer::new(WIDTH, HEIGHT);
    paint_into(&mut component, &mut buffer);
    paint_into(&mut component, &mut buffer);
    component.take_present_damage();
    call(&mut component, "track", "click");
    let track = node(&component, "track").layout;
    let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(3);
    let mut moving_frames = 0;
    loop {
        paint_into(&mut component, &mut buffer);
        let damage = component.take_present_damage();
        if node(&component, "fill").paint_geometry.is_some() {
            moving_frames += 1;
            for rect in &damage {
                assert!(
                    rect.y as f32 >= track.y - 1.0
                        && (rect.y + rect.height) as f32 <= track.y + track.height + 1.0,
                    "a moving fill damages only its track: {rect:?} outside {track:?}"
                );
            }
        }
        if component.layout_animator.is_idle() {
            break;
        }
        assert!(mesh_core_scripting::clock::now() < deadline, "the glide did not settle");
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
    }
    assert!(moving_frames > 1, "the fill glided for {moving_frames} frames");

    // Partial repaints over retained pixels end where a fresh paint does.
    let mut fresh = PixelBuffer::new(WIDTH, HEIGHT);
    component.request_paint();
    paint_into(&mut component, &mut fresh);
    assert!(buffer.data() == fresh.data(), "retained pixels drifted from a fresh paint");
}

/// A column of `rows` items below a header that grows: opening the header
/// moves every row down, so each animation frame only translates boxes.
fn shifting_list_source(rows: usize, stage: &str) -> String {
    format!(
        r##"
<script lang="luau">
open = false
rows = {{}}
for i = 1, {rows} do rows[i] = {{id = i, label = "Row " .. i}} end
function toggle() open = not open end
</script>
<template>
  <column class="stage">
    <box class="lead" class:open={{open}} />
    {{#for row in rows key={{row.id}}}}
    <row class="item"><box class="dot" /><text class="label">{{row.label}}</text></row>
    {{/for}}
  </column>
</template>
<style>
.stage {{ width: 400px; height: 900px; background: #182028; {stage} }}
.lead {{ width: 380px; height: 20px; background: #3060a0; border-radius: 6px; flex-shrink: 0; transition: height 250ms linear; }}
.open {{ height: 120px; }}
.item {{ flex-shrink: 0; width: 380px; height: 16px; padding: 2px 6px; gap: 6px; background: #283848; border-radius: 4px; box-shadow: 0 1px 2px #0006; }}
.dot {{ width: 10px; height: 10px; background: #e0a040; border-radius: 5px; }}
.label {{ color: #e8e8e8; font-size: 11px; }}
</style>
"##
    )
}

/// Every frame of a layout animation, composed from retained scene
/// recordings (moved nodes replayed under a translation), matches a fresh
/// paint of the same display list. The clipped case slides rows across a
/// clip edge, where a recording must not be reused at a new offset.
#[test]
fn moving_nodes_reuse_recordings_with_fresh_paint_parity() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    // Parallel painters bump the shared resource revision, which clears the
    // scene cache this test exercises.
    if crate::component::tests::common::isolate_frame_test(
        "component::tests::interaction::layout_animation::moving_nodes_reuse_recordings_with_fresh_paint_parity",
    ) {
        return;
    }
    use mesh_core_render::prepared_scene::SceneCanvas;
    use mesh_core_render::{FractionalScale, PixelCanvasSession, SurfaceCanvas};
    let theme = default_theme();
    let mut translated = 0;
    for (case, stage) in [("open", ""), ("clipped", "height: 240px; overflow: hidden;")] {
        for scale in [1.0f32, 1.5] {
            let policy = FractionalScale::new(scale);
            let (width, height) = (policy.physical_extent(400), policy.physical_extent(900));
            let extent = SurfaceExtent::unpadded(400, 900);
            let mut component = test_frontend_component(&shifting_list_source(12, stage));
            let mut canvas = SurfaceCanvas::Scene(SceneCanvas::new(width, height).unwrap());
            for _ in 0..3 {
                component.request_paint();
                component.paint(&theme, extent, &mut canvas, scale).unwrap();
            }
            // Round 0 checks the settled list before anything moves.
            for toggle in 0..3 {
                if toggle > 0 {
                    component.call_namespaced_handler("toggle", &[]).unwrap();
                }
                let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(2);
                let mut frame = 0;
                loop {
                    component.paint(&theme, extent, &mut canvas, scale).unwrap();
                    let SurfaceCanvas::Scene(scene) = &mut canvas else {
                        unreachable!()
                    };
                    translated += scene.preparation_metrics().translated_nodes;
                    let snapshot = scene.snapshot(policy).unwrap();
                    let mut replay = PixelBuffer::new(width, height);
                    PixelCanvasSession::new(&mut replay)
                        .with_canvas(|canvas| snapshot.resources().draw(canvas));
                    let selected = component.retained_display_list.select_paint_commands(
                        Some(mesh_core_render::DamageRect {
                            x: 0,
                            y: 0,
                            width: 400,
                            height: 900,
                        }),
                        mesh_core_render::DisplayListRepaintPolicy::FullSurface,
                    );
                    // The reference records every node afresh into a new scene.
                    let mut reference = SceneCanvas::new(width, height).unwrap();
                    reference.begin(component.retained_display_list.frame_paint_plan());
                    mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session(
                        &selected,
                        &mut reference.session(),
                        scale,
                        None,
                        None,
                        None,
                        Some(component.id()),
                        false,
                    );
                    let reference = reference.snapshot(policy).unwrap();
                    let mut fresh = PixelBuffer::new(width, height);
                    PixelCanvasSession::new(&mut fresh)
                        .with_canvas(|canvas| reference.resources().draw(canvas));
                    let differing = replay
                        .data()
                        .chunks(4)
                        .zip(fresh.data().chunks(4))
                        .filter(|(replayed, painted)| replayed != painted)
                        .count();
                    assert_eq!(
                        differing, 0,
                        "{case} at {scale}: toggle {toggle}, frame {frame}"
                    );
                    if component.layout_animator.is_idle() || mesh_core_scripting::clock::now() > deadline {
                        break;
                    }
                    frame += 1;
                    mesh_core_scripting::clock::sleep(Duration::from_millis(12));
                }
            }
        }
    }
    assert!(translated > 0, "moving rows must replay their recordings");
}

/// Frames that only move painted rects leave semantics alone and keep the
/// retained style and attribute fingerprints, which still match the tree.
#[test]
fn painted_rect_frames_skip_semantic_projection() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(400, 900);
    let mut component = test_frontend_component(&shifting_list_source(12, ""));
    let mut buffer = PixelBuffer::new(400, 900);
    for _ in 0..3 {
        component.request_paint();
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    }
    component.set_profiling_enabled(true);
    component.call_namespaced_handler("toggle", &[]).unwrap();
    component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
    component.take_invalidation_snapshot();
    let mut moving_frames = 0;
    while !component.layout_animator.is_idle() {
        mesh_core_scripting::clock::sleep(Duration::from_millis(12));
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let visits = component.take_invalidation_snapshot().unwrap().node_visits;
        let tree = component.last_tree.as_ref().unwrap();
        component.retained_tree.assert_complete(tree);
        if node(&component, "item").paint_geometry.is_some() {
            moving_frames += 1;
            let item = node(&component, "item");
            assert!(item.translate_paint_children);
            for child in &item.children {
                assert_eq!(child.paint_geometry, None);
                assert!(
                    !component
                        .retained_tree
                        .render_dirty_node_ids()
                        .contains(&child.id)
                );
                let painted = component
                    .retained_display_list
                    .paint_commands()
                    .iter()
                    .find(|cmd| cmd.node.id == child.id)
                    .expect("painted child");
                assert_eq!(
                    painted.node.layout.y,
                    child.layout.y + item.child_paint_offset().1
                );
            }
            assert_eq!(visits["accessibility_project"], 0, "{visits:?}");
        }
    }
    assert!(moving_frames > 2, "{moving_frames}");
    let item = node(&component, "item");
    assert_eq!(item.paint_geometry, None);
    assert_eq!(item.layout.y, 128.0);
}

// cargo test -p mesh-core-frontend-runtime --release --lib -- layout_animation_profile --ignored --nocapture
// MESH_LAYOUT_ROWS sets the list length (default 40).
#[test]
#[ignore = "release-only layout animation frame timing"]
fn layout_animation_profile() {
    use mesh_core_render::SurfaceCanvas;
    use mesh_core_render::prepared_scene::SceneCanvas;
    use std::collections::BTreeMap;
    let theme = default_theme();
    let rows = std::env::var("MESH_LAYOUT_ROWS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(40);
    let extent = SurfaceExtent::unpadded(400, 900);
    let mut component = test_frontend_component(&shifting_list_source(rows, ""));
    let mut canvas = SurfaceCanvas::Scene(SceneCanvas::new(400, 900).unwrap());
    for _ in 0..3 {
        component.request_paint();
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
    }
    component.set_profiling_enabled(true);
    let mut frames = Vec::new();
    let mut cpu = Vec::new();
    let mut stages: BTreeMap<&'static str, Duration> = BTreeMap::new();
    let mut visits: BTreeMap<String, u64> = BTreeMap::new();
    let (mut recorded, mut reused, mut translated) = (0, 0, 0);
    for _ in 0..6 {
        component.call_namespaced_handler("toggle", &[]).unwrap();
        component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
        component.take_profiling_records();
        component.take_invalidation_snapshot();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !component.layout_animator.is_idle() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(8));
            let started = Instant::now();
            let cpu_started = thread_cpu_ns();
            component.paint(&theme, extent, &mut canvas, 1.0).unwrap();
            frames.push(started.elapsed());
            cpu.push(thread_cpu_ns() - cpu_started);
            for record in component.take_profiling_records() {
                *stages.entry(record.stage.label()).or_default() += record.duration;
            }
            if let Some(snapshot) = component.take_invalidation_snapshot() {
                for (pass, count) in snapshot.node_visits {
                    *visits.entry(pass.to_string()).or_default() += count;
                }
            }
            let SurfaceCanvas::Scene(scene) = &canvas else {
                unreachable!()
            };
            let metrics = scene.preparation_metrics();
            recorded += metrics.recorded_nodes;
            reused += metrics.reused_nodes;
            translated += metrics.translated_nodes;
        }
    }
    assert!(!frames.is_empty(), "the header change must animate the rows");
    let count = frames.len();
    frames.sort_unstable();
    let mean = frames.iter().sum::<Duration>() / count as u32;
    println!(
        "MESH_PERF metric=layout_animation_rows{rows}_frame frames={count} mean_us={:.1} p50_us={:.1} p90_us={:.1}",
        mean.as_secs_f64() * 1e6,
        frames[count / 2].as_secs_f64() * 1e6,
        frames[count * 9 / 10].as_secs_f64() * 1e6,
    );
    cpu.sort_unstable();
    println!(
        "MESH_PERF metric=layout_animation_rows{rows}_frame_cpu mean_us={:.1} p50_us={:.1}",
        cpu.iter().sum::<u64>() as f64 / count as f64 / 1e3,
        cpu[count / 2] as f64 / 1e3,
    );
    println!(
        "MESH_PERF metric=layout_animation_rows{rows}_scene recorded_per_frame={:.1} reused_per_frame={:.1} translated_per_frame={:.1}",
        recorded as f64 / count as f64,
        reused as f64 / count as f64,
        translated as f64 / count as f64,
    );
    for (stage, total) in stages {
        println!(
            "MESH_PERF stage={stage} per_frame_us={:.1}",
            total.as_secs_f64() * 1e6 / count as f64
        );
    }
    for (pass, total) in visits {
        println!("MESH_PERF visits={pass} per_frame={:.1}", total as f64 / count as f64);
    }
}

/// CPU time this thread has run, from the scheduler's own accounting, so a
/// loaded machine's waiting time stays out of frame cost.
fn thread_cpu_ns() -> u64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|stat| stat.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

/// Stage 3: a content-measured layer surface expanding and shrinking animates
/// smoothly with at most two surface geometry reconfigs per transition, keeps
/// its exclusive zone at the final value throughout, and never clips its
/// painted box mid-flight.
#[test]
fn content_measured_layer_surface_envelope_animates_without_clipping_or_reconfig_churn() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    use mesh_core_frontend_shell_adapter::{PaintOverflow, ShellComponent};
    use mesh_core_wayland::SurfaceIntent;

    let source = r#"
<template>
  <column class="panel" class:tall={tall} onclick={toggle}>
    <box class="body" />
  </column>
</template>
<script lang="luau">
tall = false
function toggle() tall = not tall end
</script>
<style>
.panel { width: 120px; height: auto; padding: 0; flex-shrink: 0; transition: height 180ms linear; }
.body { width: 120px; height: 60px; flex-shrink: 0; background: #336699; transition: height 180ms linear; }
.panel.tall .body { height: 180px; }
</style>
"#;
    let theme = default_theme();
    let mut component = test_frontend_component(source);
    let mut stub = SurfaceIntent::default();
    let mut current_content = (120u32, 60u32);
    let mut current_overflow = PaintOverflow::default();

    let paint_step = |component: &mut FrontendSurfaceComponent,
                      stub: &mut SurfaceIntent,
                      current_content: &mut (u32, u32),
                      current_overflow: &mut PaintOverflow|
     -> (bool, u32, u32, i32) {
        let content = *current_content;
        let overflow = *current_overflow;
        // Mirror top-anchored layer paint reserve: horizontal centered (equal
        // left/right), top pinned at margin 0, bottom takes overflow.bottom.
        let pad_x = overflow.left.max(overflow.right);
        let pad_bottom = overflow.bottom;
        let padded = (content.0 + pad_x * 2, content.1 + pad_bottom);
        let extent = SurfaceExtent::padded(content, padded).with_content_origin((pad_x, 0));
        let mut buffer = PixelBuffer::new(padded.0.max(1), padded.1.max(1));
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
        let mut reconfigured = false;
        if component.wants_render() || component.measured_size.is_some() {
            component.render(stub).unwrap();
        }
        let next_content = (stub.width.max(1), stub.height.max(1));
        let next_overflow = component.paint_overflow();
        if next_content != *current_content || next_overflow != *current_overflow {
            *current_content = next_content;
            *current_overflow = next_overflow;
            component.surface_size_changed(next_content.0, next_content.1);
            reconfigured = true;
        }
        let next_pad_x = next_overflow.left.max(next_overflow.right);
        let next_padded_h = next_content.1 + next_overflow.bottom;
        (reconfigured, next_padded_h, next_pad_x, stub.exclusive_zone)
    };

    // Settle initial compact state (120x60).
    for _ in 0..4 {
        paint_step(&mut component, &mut stub, &mut current_content, &mut current_overflow);
    }
    assert_eq!(current_content, (120, 60));
    assert_eq!(stub.exclusive_zone, 60);

    // 1) Expand 60 -> 180: <= 2 reconfigs, constant final exclusive_zone = 180,
    // monotonic painted height, no mid-flight clipping.
    call(&mut component, "panel", "click");
    let mut expand_reconfigs = 0usize;
    let mut expand_heights = Vec::new();
    let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(3);
    loop {
        let (reconfigured, padded_h, _, ez) =
            paint_step(&mut component, &mut stub, &mut current_content, &mut current_overflow);
        if reconfigured {
            expand_reconfigs += 1;
        }
        assert_eq!(ez, 180, "exclusive zone must stay at the final value while expanding");
        let panel = node(&component, "panel");
        assert_eq!(panel.layout.height, 180.0);
        let painted = panel.paint_layout();
        assert!(
            painted.y + painted.height <= padded_h as f32 + 1.0,
            "expanding box clipped: painted={painted:?} padded_h={padded_h}"
        );
        expand_heights.push(painted.height);
        if component.layout_animator.is_idle() && !reconfigured {
            break;
        }
        assert!(mesh_core_scripting::clock::now() < deadline, "expand did not settle");
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
    }
    assert!(expand_reconfigs <= 2, "expand reconfigured {expand_reconfigs} times");
    assert!(expand_heights.len() > 2, "expand must animate: {expand_heights:?}");
    assert!(
        expand_heights.windows(2).all(|pair| pair[1] >= pair[0]),
        "expand painted heights must grow monotonically: {expand_heights:?}"
    );
    assert_eq!(*expand_heights.last().unwrap(), 180.0);
    assert_eq!(current_content, (120, 180));
    assert_eq!(current_overflow, PaintOverflow::default());

    // 2) Shrink 180 -> 60: <= 2 reconfigs (envelope reserve on start, settle
    // back to 60 on end), constant final exclusive_zone = 60, no clipping!
    call(&mut component, "panel", "click");
    let mut shrink_reconfigs = 0usize;
    let mut shrink_heights = Vec::new();
    let mut saw_envelope_reserve = false;
    let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(3);
    loop {
        let (reconfigured, padded_h, _, ez) =
            paint_step(&mut component, &mut stub, &mut current_content, &mut current_overflow);
        if reconfigured {
            shrink_reconfigs += 1;
        }
        if current_overflow.bottom >= 120 {
            saw_envelope_reserve = true;
        }
        assert_eq!(ez, 60, "exclusive zone must stay at the final value while shrinking");
        let panel = node(&component, "panel");
        assert_eq!(panel.layout.height, 60.0);
        let painted = panel.paint_layout();
        assert!(
            painted.y + painted.height <= padded_h as f32 + 1.0,
            "shrinking box clipped: painted={painted:?} padded_h={padded_h} content={current_content:?} overflow={current_overflow:?} env={:?} layout={:?}",
            component.layout_animator.envelope(panel.id),
            panel.layout
        );
        shrink_heights.push(painted.height);
        if component.layout_animator.is_idle() && !reconfigured {
            break;
        }
        assert!(mesh_core_scripting::clock::now() < deadline, "shrink did not settle");
        mesh_core_scripting::clock::sleep(Duration::from_millis(16));
    }
    assert!(saw_envelope_reserve, "shrinking layer must carry an envelope reserve");
    assert!(shrink_reconfigs <= 2, "shrink reconfigured {shrink_reconfigs} times");
    assert!(shrink_heights.len() > 2, "shrink must animate: {shrink_heights:?}");
    assert!(
        shrink_heights.windows(2).all(|pair| pair[1] <= pair[0]),
        "shrink painted heights must decrease monotonically: {shrink_heights:?}"
    );
    assert_eq!(*shrink_heights.last().unwrap(), 60.0);
    assert_eq!(current_content, (120, 60));
    assert_eq!(current_overflow, PaintOverflow::default());
}

#[test]
fn centered_fit_top_drawer_grows_and_shrinks_without_clipping_or_center_jump() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    use mesh_core_frontend_shell_adapter::{PaintOverflow, ShellComponent};
    use mesh_core_wayland::SurfaceIntent;

    let source = r#"
<template>
  <row class="drawer">
    <box class="fillet" />
    <column class="panel" class:media={page == "media"} class:perf={page == "perf"}>
      <row class="tabs">
        <button class="tab-home" onclick={goHome} />
        <button class="tab-media" onclick={goMedia} />
        <button class="tab-perf" onclick={goPerf} />
      </row>
      <row class="page" hidden={page ~= "home"} />
      <row class="page page-media" hidden={page ~= "media"} />
      <row class="page page-perf" hidden={page ~= "perf"} />
    </column>
    <box class="fillet" />
  </row>
</template>
<script lang="luau">
page = "home"
function goHome() page = "home" end
function goMedia() page = "media" end
function goPerf() page = "perf" end
</script>
<style>
.drawer { width: fit; overflow: hidden; exclusive-zone: none; transition: width 420ms cubic-bezier(0.05, 0.7, 0.1, 1), height 420ms cubic-bezier(0.05, 0.7, 0.1, 1); }
.fillet { width: 25px; height: 25px; flex-shrink: 0; }
.panel { width: 992px; padding: 0 20px 20px; gap: 14px; transition: width 420ms cubic-bezier(0.05, 0.7, 0.1, 1), height 420ms cubic-bezier(0.05, 0.7, 0.1, 1); }
.panel.media { width: 680px; }
.panel.perf { width: 820px; }
.tabs { width: 100%; height: 46px; }
.page { width: 100%; height: 256px; }
.page-media { height: 244px; }
.page-perf { height: 204px; }
</style>
"#;
    let theme = default_theme();
    let mut component = test_frontend_component(source);
    component.set_initial_style_container_size((2880, 1800));
    let mut stub = SurfaceIntent::default();
    let mut current_content = (1u32, 1u32);
    let mut current_overflow = PaintOverflow::default();
    let mut known = (false, false);

    let step = |component: &mut FrontendSurfaceComponent,
                stub: &mut SurfaceIntent,
                current_content: &mut (u32, u32),
                current_overflow: &mut PaintOverflow,
                known: &mut (bool, bool)|
     -> (bool, (u32, u32)) {
        let mut reconfigured = false;
        for _pass in 0..2 {
            let content = *current_content;
            let overflow = *current_overflow;
            let pad_x = overflow.left.max(overflow.right);
            let pad_bottom = overflow.bottom;
            let padded = (content.0 + pad_x * 2, content.1 + pad_bottom);
            let extent_content = (
                if known.0 { content.0 } else { 0 },
                if known.1 { content.1 } else { 0 },
            );
            let extent = SurfaceExtent::padded(extent_content, padded)
                .with_content_origin((pad_x, 0));
            let mut buffer = PixelBuffer::new(padded.0.max(1), padded.1.max(1));
            component
                .paint_raster(&theme, extent, &mut buffer, 1.0)
                .unwrap();
            if component.wants_render() || component.measured_size.is_some() {
                component.render(stub).unwrap();
            }
            let next_content = (stub.width.max(1), stub.height.max(1));
            let next_overflow = component.paint_overflow();
            *known = (stub.width > 0, stub.height > 0);
            if next_content != *current_content || next_overflow != *current_overflow {
                *current_content = next_content;
                *current_overflow = next_overflow;
                component.surface_size_changed(next_content.0, next_content.1);
                reconfigured = true;
                continue;
            }
            break;
        }
        let pad_x = current_overflow.left.max(current_overflow.right);
        let padded = (
            current_content.0 + pad_x * 2,
            current_content.1 + current_overflow.bottom,
        );
        (reconfigured, padded)
    };

    for _ in 0..3 {
        step(
            &mut component,
            &mut stub,
            &mut current_content,
            &mut current_overflow,
            &mut known,
        );
    }
    assert_eq!(current_content, (1042, 336));

    for (button, expected) in [
        ("tab-media", (730u32, 324u32)),
        ("tab-perf", (870u32, 284u32)),
        ("tab-media", (730u32, 324u32)),
        ("tab-home", (1042u32, 336u32)),
    ] {
        call(&mut component, button, "click");
        let mut frames = 0usize;
        let mut reconfigs = 0usize;
        let deadline = mesh_core_scripting::clock::now() + Duration::from_secs(3);
        loop {
            let (reconfigured, padded) = step(
                &mut component,
                &mut stub,
                &mut current_content,
                &mut current_overflow,
                &mut known,
            );
            if reconfigured {
                reconfigs += 1;
            }
            frames += 1;
            let drawer = node(&component, "drawer");
            let painted = drawer.paint_layout();
            assert!(
                painted.x >= -1.0
                    && painted.y >= -1.0
                    && painted.x + painted.width <= padded.0 as f32 + 1.0
                    && painted.y + painted.height <= padded.1 as f32 + 1.0,
                "{button}: drawer clipped: painted={painted:?} padded={padded:?} content={current_content:?} overflow={current_overflow:?}"
            );
            let screen_x = (2880.0 - padded.0 as f32) * 0.5 + painted.x;
            let screen_center = screen_x + painted.width * 0.5;
            assert!(
                (screen_center - 1440.0).abs() <= 1.0,
                "{button}: off-center jump: center={screen_center} painted={painted:?} padded={padded:?}"
            );
            if component.layout_animator.is_idle() && !reconfigured {
                break;
            }
            assert!(mesh_core_scripting::clock::now() < deadline, "{button} did not settle");
            mesh_core_scripting::clock::sleep(Duration::from_millis(16));
        }
        assert!(frames > 10, "{button} should animate smoothly over ~420ms, got {frames} frames");
        assert!(reconfigs <= 2, "{button} reconfigured {reconfigs} times");
        assert_eq!(current_content, expected, "{button} settled to wrong size");
        assert_eq!(current_overflow, PaintOverflow::default());
    }
}

#[test]
fn shared_motion_across_a_branch_replacement_keeps_final_layout() {
    let mut component = test_frontend_component(
        r#"
<template>
  <column>
    {#if detail}
      <row><box class="detail" data-motion-key="art" /></row>
    {:else}
      <button class="small" data-motion-key="art" onclick={expand} />
    {/if}
  </column>
</template>
<script lang="luau">
detail = false
function expand() detail = true end
</script>
<style>
.small { width: 60px; height: 40px; }
.detail { width: 240px; height: 80px; }
</style>"#,
    );
    paint(&mut component);
    call(&mut component, "small", "click");
    paint(&mut component);
    let detail = node(&component, "detail");
    assert_eq!(detail.layout.width, 240.0);
    let pose = detail
        .open_motion()
        .expect("a new node with the same motion key");
    assert_eq!((pose.scale(), pose.scale_y()), (0.25, 0.5));
    std::sync::Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion":{"reduced":true}}));
    paint(&mut component);
    assert!(node(&component, "detail").open_motion().is_none());
}

use super::*;
use mesh_core_elements::NodeId;
use std::collections::BTreeMap;

/// One keyed column whose middle (or first/last) item changes geometry.
/// `case` selects what changes; every other item is a clean sibling.
fn geometry_patch_source(siblings: usize, case: &str) -> String {
    if case == "clean_column" {
        return format!(
            r##"
<script lang="luau">
items = {{}}
for i = 1, 4 do items[i] = {{id = i, size = "1px"}} end
clean = {{}}
for i = 1, {siblings} do clean[i] = i end
target = 2
grown = false
function mutate()
    grown = not grown
    items[target].size = grown and "3px" or "1px"
end
</script>
<template><row style="width: 320px; height: 100px; align-items: flex-start">
<column style="width: 40px; align-items: flex-start">{{#for item in items key={{item.id}}}}<box style="width: 4px; background: #ff0000" style:height={{item.size}} />{{/for}}</column>
<column style="width: 40px">{{#for c in clean key={{c}}}}<box style="width: 1px; height: 1px" />{{/for}}</column>
</row></template>
"##
        );
    }
    let (body, item, target, toggle) = match case {
        "text_width" => (
            "<text>{item.label}</text>",
            "label = \"ab\"",
            siblings / 2,
            "items[target].label = grown and \"abcdefghijkl\" or \"ab\"",
        ),
        "box_width" => (
            "<box style=\"height: 1px; background: #ff0000\" style:width={item.size} />",
            "size = \"10px\"",
            siblings / 2,
            "items[target].size = grown and \"20px\" or \"10px\"",
        ),
        "box_height_last" => (
            "<box style=\"width: 4px; background: #ff0000\" style:height={item.size} />",
            "size = \"1px\"",
            siblings,
            "items[target].size = grown and \"3px\" or \"1px\"",
        ),
        "box_height_first" => (
            "<box style=\"width: 4px; background: #ff0000\" style:height={item.size} />",
            "size = \"1px\"",
            1,
            "items[target].size = grown and \"3px\" or \"1px\"",
        ),
        _ => unreachable!("{case}"),
    };
    format!(
        r##"
<script lang="luau">
items = {{}}
for i = 1, {siblings} do items[i] = {{id = i, {item}}} end
target = {target}
grown = false
function mutate()
    grown = not grown
    {toggle}
end
</script>
<template><column style="width: 320px; height: 100px; align-items: flex-start">
<column style="align-items: flex-start">{{#for item in items key={{item.id}}}}{body}{{/for}}</column>
</column></template>
"##
    )
}

pub(super) const GEOMETRY_CASES: [&str; 5] = [
    "clean_column",
    "text_width",
    "box_width",
    "box_height_last",
    "box_height_first",
];

fn layouts(node: &WidgetNode, out: &mut Vec<(NodeId, mesh_core_elements::LayoutRect)>) {
    out.push((node.id, node.layout));
    node.children.iter().for_each(|child| layouts(child, out));
}

const REPORTED_PASSES: [&str; 12] = [
    "layout_sync",
    "layout_write",
    "layout_extents",
    "layout_fit",
    "retained_sync",
    "annotation",
    "display_entries",
    "display_ancestors",
    "display_build",
    "accessibility_normalize",
    "restyle_scan",
    "style_resolve",
];

/// Steady-state visits for each geometry case at `siblings`, after checking
/// geometry, pixels and retained completeness against a full-build twin.
pub(super) fn geometry_patch_visits(case: &str, siblings: usize) -> Vec<BTreeMap<String, u64>> {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 100);
    let source = geometry_patch_source(siblings, case);
    let mut patched = test_frontend_component(&source);
    let mut full = test_frontend_component(&source);
    full.force_full_template_build = true;
    let mut actual = PixelBuffer::new(320, 100);
    let mut expected = PixelBuffer::new(320, 100);
    for _ in 0..3 {
        patched
            .paint_raster(&theme, extent, &mut actual, 1.0)
            .unwrap();
        full.paint_raster(&theme, extent, &mut expected, 1.0)
            .unwrap();
    }
    patched.set_profiling_enabled(true);
    let _ = patched.take_invalidation_snapshot();
    let mut frames = Vec::new();
    for turn in 0..4 {
        let scope = mesh_core_elements::frame_work::Scope::new(true);
        patched.call_namespaced_handler("mutate", &[]).unwrap();
        let handler = scope.snapshot();
        drop(scope);
        full.call_namespaced_handler("mutate", &[]).unwrap();
        patched
            .paint_raster(&theme, extent, &mut actual, 1.0)
            .unwrap();
        full.paint_raster(&theme, extent, &mut expected, 1.0)
            .unwrap();
        let snapshot = patched.take_invalidation_snapshot().unwrap();
        assert!(
            snapshot.patched_node_count >= 1,
            "{case}/{siblings}/{turn}: {snapshot:?}"
        );
        patched
            .retained_tree
            .assert_complete(patched.last_tree.as_ref().unwrap());
        let (mut patched_layouts, mut full_layouts) = (Vec::new(), Vec::new());
        layouts(patched.last_tree.as_ref().unwrap(), &mut patched_layouts);
        layouts(full.last_tree.as_ref().unwrap(), &mut full_layouts);
        let patched_rects: Vec<_> = patched_layouts.iter().map(|(_, rect)| *rect).collect();
        let full_rects: Vec<_> = full_layouts.iter().map(|(_, rect)| *rect).collect();
        if std::env::var_os("MESH_GEOMETRY_PROBE_SKIP_PARITY").is_none() {
            assert_eq!(patched_rects, full_rects, "{case}/{siblings}/{turn}");
            assert_eq!(actual.data(), expected.data(), "{case}/{siblings}/{turn}");
        }
        let mut visits: BTreeMap<String, u64> = snapshot
            .node_visits
            .into_iter()
            .filter(|(pass, _)| REPORTED_PASSES.contains(&pass.as_str()))
            .collect();
        for pass in [
            "keyed_item_compare",
            "keyed_key_validation",
            "binding_patch",
        ] {
            visits.insert(format!("handler_{pass}"), handler[pass]);
        }
        frames.push(visits);
    }
    frames
}

// cargo test -p mesh-core-frontend-runtime --release --lib -- geometry_patch_visit_profile --ignored --nocapture
#[test]
#[ignore = "prints per-pass visits for geometry-changing patches"]
fn geometry_patch_visit_profile() {
    for case in GEOMETRY_CASES {
        for siblings in [16, 1024] {
            let frames = geometry_patch_visits(case, siblings);
            println!("{case} siblings={siblings} {:?}", frames.last().unwrap());
        }
    }
}

// cargo test -p mesh-core-frontend-runtime --release --lib -- geometry_patch_frame_timing_profile --ignored --nocapture
// MESH_GEOMETRY_VISIBLE=1 keeps every sibling on screen (see `visible_geometry_source`).
#[test]
#[ignore = "release-only geometry-changing patch timing"]
fn geometry_patch_frame_timing_profile() {
    use std::time::{Duration, Instant};
    let theme = default_theme();
    let only = std::env::var("MESH_GEOMETRY_CASE").ok();
    let visible = std::env::var_os("MESH_GEOMETRY_VISIBLE").is_some();
    let height = if visible { 1100 } else { 100 };
    let extent = SurfaceExtent::unpadded(320, height);
    for (case, siblings) in GEOMETRY_CASES
        .into_iter()
        .filter(|case| only.as_deref().is_none_or(|only| only == *case))
        .filter(|case| !visible || *case != "box_height_first")
        .flat_map(|case| [(case, 16), (case, 1024)])
    {
        let source = if visible {
            visible_geometry_source(siblings, case)
        } else {
            geometry_patch_source(siblings, case)
        };
        let mut component = test_frontend_component(&source);
        let mut pixels = PixelBuffer::new(320, height);
        for _ in 0..3 {
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
        }
        let iterations = 200;
        let mut handler = Vec::with_capacity(iterations);
        let mut frame = Vec::with_capacity(iterations);
        for _ in 0..iterations {
            let started = Instant::now();
            component.call_namespaced_handler("mutate", &[]).unwrap();
            let handled = Instant::now();
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            handler.push(handled - started);
            frame.push(handled.elapsed());
        }
        for (stage, mut samples) in [("handler", handler), ("paint", frame)] {
            samples.sort_unstable();
            let mean = samples.iter().sum::<Duration>() / iterations as u32;
            for (stat, value) in [
                ("mean", mean),
                ("p50", samples[iterations / 2]),
                ("p90", samples[iterations * 9 / 10]),
            ] {
                println!(
                    "MESH_PERF metric=geometry_patch_{case}_{siblings}_{stage}_{stat}_us value={:.1}",
                    value.as_secs_f64() * 1e6
                );
            }
        }
    }
}

/// Like [`geometry_patch_source`], but every item stays on screen, so the
/// display patch, rather than pruning, decides what is rebuilt.
fn visible_geometry_source(siblings: usize, case: &str) -> String {
    let (body, item, target, toggle) = match case {
        "text_width" => (
            "<text style=\"font-size: 1px; line-height: 1px\">{item.label}</text>",
            "label = \"a\"",
            2,
            "items[target].label = grown and \"abcdefgh\" or \"a\"",
        ),
        "box_width" => (
            "<box style=\"height: 1px; background: #ff0000\" style:width={item.size} />",
            "size = \"10px\"",
            2,
            "items[target].size = grown and \"20px\" or \"10px\"",
        ),
        "box_height_last" => (
            "<box style=\"width: 4px; background: #ff0000\" style:height={item.size} />",
            "size = \"1px\"",
            siblings,
            "items[target].size = grown and \"3px\" or \"1px\"",
        ),
        _ => return geometry_patch_source(siblings, case),
    };
    format!(
        r##"
<script lang="luau">
items = {{}}
for i = 1, {siblings} do items[i] = {{id = i, {item}}} end
target = {target}
grown = false
function mutate()
    grown = not grown
    {toggle}
end
</script>
<template><column style="width: 320px; height: 1100px; align-items: flex-start">
<column style="align-items: flex-start; gap: 0px">{{#for item in items key={{item.id}}}}{body}{{/for}}</column>
</column></template>
"##
    )
}

/// Geometry-changing patches visit only the changed display nodes: entry
/// collection, command rebuilding, retained and layout synchronization and the
/// keyed-list compare stay constant as clean siblings grow. A shrink that
/// gives up its parent's coverage edge re-unions that parent's children, and
/// producer deltas select layout write-back, and retained child unions avoid
/// sibling scans in overflow annotation. Pixels, rects and the
/// retained tree match a full rebuild every frame.
#[test]
fn geometry_patch_frames_scale_with_the_change() {
    if crate::component::tests::common::isolate_frame_test(
        "component::tests::invalidation::sparse_geometry::geometry_patch_frames_scale_with_the_change",
    ) {
        return;
    }
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 1100);
    for case in ["clean_column", "text_width", "box_width", "box_height_last"] {
        let mut per_size = Vec::new();
        for siblings in [16, 1024] {
            let source = visible_geometry_source(siblings, case);
            let mut patched = test_frontend_component(&source);
            let mut full = test_frontend_component(&source);
            reduce_motion(&mut patched);
            reduce_motion(&mut full);
            full.force_full_template_build = true;
            let mut actual = PixelBuffer::new(320, 1100);
            let mut expected = PixelBuffer::new(320, 1100);
            for _ in 0..3 {
                patched
                    .paint_raster(&theme, extent, &mut actual, 1.0)
                    .unwrap();
                full.paint_raster(&theme, extent, &mut expected, 1.0)
                    .unwrap();
            }
            patched.set_profiling_enabled(true);
            let _ = patched.take_invalidation_snapshot();
            let mut frames = Vec::new();
            for turn in 0..4 {
                let scope = mesh_core_elements::frame_work::Scope::new(true);
                patched.call_namespaced_handler("mutate", &[]).unwrap();
                let handler = scope.snapshot();
                drop(scope);
                full.call_namespaced_handler("mutate", &[]).unwrap();
                patched
                    .paint_raster(&theme, extent, &mut actual, 1.0)
                    .unwrap();
                full.paint_raster(&theme, extent, &mut expected, 1.0)
                    .unwrap();
                let snapshot = patched.take_invalidation_snapshot().unwrap();
                assert!(snapshot.patched_node_count >= 1, "{case}/{siblings}/{turn}");
                patched
                    .retained_tree
                    .assert_complete(patched.last_tree.as_ref().unwrap());
                let (mut patched_layouts, mut full_layouts) = (Vec::new(), Vec::new());
                layouts(patched.last_tree.as_ref().unwrap(), &mut patched_layouts);
                layouts(full.last_tree.as_ref().unwrap(), &mut full_layouts);
                assert!(
                    patched_layouts
                        .iter()
                        .map(|(_, rect)| rect)
                        .eq(full_layouts.iter().map(|(_, rect)| rect)),
                    "{case}/{siblings}/{turn}: layouts diverged"
                );
                assert_eq!(actual.data(), expected.data(), "{case}/{siblings}/{turn}");
                let counts = snapshot.node_visits;
                eprintln!("geometry {case}/{siblings}/{turn}: {counts:?}");
                // Debug builds of the renderer always collect entries in full.
                if !cfg!(debug_assertions) {
                    assert_eq!(
                        counts["display_entries"], 0,
                        "{case}/{siblings}/{turn}: {counts:?}"
                    );
                }
                let mut constant = vec![
                    counts["display_build"],
                    counts["retained_sync"],
                    counts["layout_sync"],
                    counts["layout_write"],
                    counts["layout_extents"],
                    counts["annotation"],
                    handler["keyed_item_compare"],
                    handler["keyed_key_validation"],
                ];
                // Growth keeps the coverage update local.
                if turn % 2 == 0 {
                    constant.push(counts["display_ancestors"]);
                }
                if case == "clean_column" {
                    constant.extend([
                        counts["layout_write"],
                        counts["layout_extents"],
                        counts["annotation"],
                        counts["display_ancestors"],
                    ]);
                }
                frames.push(constant);
            }
            per_size.push(frames);
        }
        assert_eq!(
            per_size[0], per_size[1],
            "{case}: visits grew with clean siblings"
        );
    }
}

/// Item writes to a keyed list are recorded when state syncs: the patch
/// compares and key-checks only the written items. Key changes and resizes
/// still rebuild, and every frame matches a full rebuild.
#[test]
fn keyed_list_item_writes_compare_only_written_items() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 100);
    let mut per_size = Vec::new();
    for siblings in [16, 1024] {
        let source = format!(
            r##"
<script lang="luau">
items = {{}}
for i = 1, {siblings} do items[i] = {{id = i, color = "#ff0000"}} end
writes = 0
local function color()
    writes = writes + 1
    return string.format("#%02x00ff", writes)
end
function one() items[3].color = color() end
function two() items[2].color = color() items[5].color = color() end
function reassign()
    local copy = {{}}
    for i, item in ipairs(items) do copy[i] = {{id = item.id, color = item.color}} end
    copy[4].color = color()
    items = copy
end
function rekey() items[3].id = -1 end
shown = false
function toggle() shown = not shown end
function grow() table.insert(items, {{id = 0, color = "#ffffff"}}) end
</script>
<template><row style="width: 320px; height: 100px">
{{#for item in items key={{item.id}}}}<box style="width: 1px; height: 10px" style:background={{item.color}} />{{/for}}
{{#if shown}}<box style="width: 2px; height: 2px" />{{/if}}
</row></template>
"##
        );
        let mut patched = test_frontend_component(&source);
        let mut full = test_frontend_component(&source);
        full.force_full_template_build = true;
        let mut actual = PixelBuffer::new(320, 100);
        let mut expected = PixelBuffer::new(320, 100);
        for _ in 0..2 {
            patched
                .paint_raster(&theme, extent, &mut actual, 1.0)
                .unwrap();
            full.paint_raster(&theme, extent, &mut expected, 1.0)
                .unwrap();
        }
        patched.set_profiling_enabled(true);
        let _ = patched.take_invalidation_snapshot();
        let mut compares = Vec::new();
        // `toggle` rebuilds after delta patches, which must not read a
        // memoized list value from before them.
        for handler in [
            "one", "two", "reassign", "one", "toggle", "rekey", "one", "grow", "two",
        ] {
            let scope = mesh_core_elements::frame_work::Scope::new(true);
            patched.call_namespaced_handler(handler, &[]).unwrap();
            let counts = scope.snapshot();
            drop(scope);
            full.call_namespaced_handler(handler, &[]).unwrap();
            patched
                .paint_raster(&theme, extent, &mut actual, 1.0)
                .unwrap();
            full.paint_raster(&theme, extent, &mut expected, 1.0)
                .unwrap();
            let snapshot = patched.take_invalidation_snapshot().unwrap();
            assert_eq!(actual.data(), expected.data(), "{siblings}: {handler}");
            let patched_frame = snapshot.patched_node_count > 0;
            assert_eq!(
                patched_frame,
                !matches!(handler, "rekey" | "grow" | "toggle"),
                "{siblings}: {handler}: {snapshot:?}"
            );
            compares.push((handler, counts["keyed_item_compare"]));
        }
        per_size.push(compares);
    }
    assert_eq!(
        per_size[0], per_size[1],
        "keyed compares grew with the list"
    );
    let expected = [("one", 1), ("two", 2), ("reassign", 1), ("one", 1)];
    assert_eq!(&per_size[1][..4], &expected);
}

#[test]
fn producer_geometry_changes_match_full_commands_scroll_metrics_and_pixels() {
    fn metrics(node: &WidgetNode, out: &mut Vec<Option<mesh_core_elements::WidgetScrollMetrics>>) {
        out.push(node.scroll_metrics);
        for child in &node.children {
            metrics(child, out);
        }
    }
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 1100);
    let filter = std::env::var("MESH_GEOMETRY_MATRIX_CASE").ok();
    for siblings in [16, 1024] {
        for target in [1, siblings / 2, siblings] {
            for mode in [
                "wrap",
                "grow",
                "shrink",
                "align",
                "fractional",
                "clip",
                "fixed",
            ] {
                let case = format!("{mode}/{siblings}/{target}");
                if filter.as_deref().is_some_and(|filter| filter != case) {
                    continue;
                }
                let root_style = match mode {
                    "wrap" => "flex-direction: row; flex-wrap: wrap; align-items: flex-start",
                    "grow" | "shrink" => "flex-direction: row; align-items: flex-start",
                    "align" => "align-items: center",
                    _ => "align-items: flex-start",
                };
                let item_style = match mode {
                    "grow" => "flex-shrink: 0",
                    "shrink" => "flex-shrink: 1",
                    "clip" => "flex-shrink: 0; overflow: hidden",
                    "fixed" => "flex-shrink: 0; position: fixed",
                    _ => "flex-shrink: 0",
                };
                let mutate = match mode {
                    "grow" => "items[target].grow = grown and 3 or 1",
                    "shrink" => "items[target].shrink = grown and 3 or 1",
                    _ => "items[target].size = grown and '20.75px' or '8.25px'",
                };
                let inner = if mode == "clip" {
                    "<box style=\"width: 40px; height: 4px; flex-shrink: 0; background: #0000ff\" />"
                } else {
                    ""
                };
                let source = format!(
                    r##"
<script lang="luau">
items = {{}}
for i = 1, {siblings} do
    items[i] = {{id = i, size = "8.25px", grow = {grow}, shrink = {shrink},
        color = i % 2 == 0 and "#ff0000" or "#00ff00",
        x = tostring((i % 32) * 9) .. "px", y = tostring(math.floor(i / 32) * 2) .. "px"}}
end
target = {target}
grown = false
function mutate()
    grown = not grown
    {mutate}
end
</script>
<template><column style="width: 320px; height: 1100px; {root_style}; padding: 0.35px">
{{#for item in items key={{item.id}}}}
<box style="height: 0.75px; {item_style}" style:width={{item.size}}
    style:flex-grow={{item.grow}} style:flex-shrink={{item.shrink}}
    style:background={{item.color}} style:left={{item.x}} style:top={{item.y}}>{inner}</box>
{{/for}}
</column></template>
"##,
                    grow = if mode == "grow" { 1 } else { 0 },
                    shrink = if mode == "shrink" { 1 } else { 0 }
                );
                let mut patched = test_frontend_component(&source);
                let mut full = test_frontend_component(&source);
                reduce_motion(&mut patched);
                reduce_motion(&mut full);
                full.force_full_template_build = true;
                let (mut actual, mut expected) =
                    (PixelBuffer::new(320, 1100), PixelBuffer::new(320, 1100));
                for _ in 0..3 {
                    patched
                        .paint_raster(&theme, extent, &mut actual, 1.0)
                        .unwrap();
                    full.paint_raster(&theme, extent, &mut expected, 1.0)
                        .unwrap();
                }
                for turn in 0..2 {
                    patched.call_namespaced_handler("mutate", &[]).unwrap();
                    full.call_namespaced_handler("mutate", &[]).unwrap();
                    patched
                        .paint_raster(&theme, extent, &mut actual, 1.0)
                        .unwrap();
                    full.paint_raster(&theme, extent, &mut expected, 1.0)
                        .unwrap();
                    let (mut a, mut b) = (Vec::new(), Vec::new());
                    layouts(patched.last_tree.as_ref().unwrap(), &mut a);
                    layouts(full.last_tree.as_ref().unwrap(), &mut b);
                    if mode == "fractional" && turn == 0 {
                        assert_eq!(
                            a[target + 1].1.width,
                            21.0,
                            "fractional mutation was not applied"
                        );
                    }
                    let mismatch = a
                        .iter()
                        .zip(&b)
                        .enumerate()
                        .find(|(_, (actual, expected))| actual.1 != expected.1);
                    assert!(
                        a.len() == b.len() && mismatch.is_none(),
                        "{mode}/{siblings}/{target}/{turn}: lengths {}/{}; first mismatch {mismatch:?}; reference diagnostics: {:?}",
                        a.len(),
                        b.len(),
                        full.diagnostics.as_ref().map(|diagnostics| diagnostics.active_issues())
                    );
                    let (mut a, mut b) = (Vec::new(), Vec::new());
                    metrics(patched.last_tree.as_ref().unwrap(), &mut a);
                    metrics(full.last_tree.as_ref().unwrap(), &mut b);
                    assert_eq!(a, b, "metrics {mode}/{siblings}/{target}/{turn}");
                    let a = patched.retained_display_list.paint_commands();
                    let b = full.retained_display_list.paint_commands();
                    assert_eq!(
                        a.len(),
                        b.len(),
                        "commands {mode}/{siblings}/{target}/{turn}"
                    );
                    for (a, b) in a.iter().zip(b) {
                        assert_eq!(
                            (
                                a.kind,
                                a.node.id,
                                a.node.transform,
                                a.node.layout,
                                a.node.local_layout
                            ),
                            (
                                b.kind,
                                b.node.id,
                                b.node.transform,
                                b.node.layout,
                                b.node.local_layout
                            )
                        );
                        assert_eq!(format!("{:?}", a.clip), format!("{:?}", b.clip));
                        assert_eq!(
                            format!("{:?}", a.node.ancestor_clips),
                            format!("{:?}", b.node.ancestor_clips)
                        );
                    }
                    assert_eq!(
                        actual.data(),
                        expected.data(),
                        "pixels {mode}/{siblings}/{target}/{turn}"
                    );
                }
            }
        }
    }
}

/// Retained pixels after each frame must equal a fresh paint of the same
/// display list: any difference is a stale copy the frame's damage missed.
fn assert_retained_pixels_match_fresh_paint(
    component: &mut crate::component::FrontendSurfaceComponent,
    buffer: &PixelBuffer,
    width: u32,
    height: u32,
    context: &str,
) {
    let selected = component.retained_display_list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width,
            height,
        }),
        mesh_core_render::DisplayListRepaintPolicy::FullSurface,
    );
    let mut fresh = PixelBuffer::new(width, height);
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
    assert_eq!(differing, 0, "{context}");
}

#[test]
fn content_changes_inside_absolute_boxes_damage_their_old_bounds() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let (width, height) = (320u32, 120u32);
    let extent = SurfaceExtent::unpadded(width, height);
    let filter = std::env::var("MESH_ABSOLUTE_DAMAGE_CASE").ok();
    for (name, inner) in [
        (
            "text",
            r#"<box class="abs"><text class="label">{label}</text></box>"#,
        ),
        (
            "nested_text",
            r#"<box class="abs"><row class="chip"><text class="label">{label}</text></row></box>"#,
        ),
        (
            "transformed",
            r#"<box class="abs lifted"><row class="chip"><text class="label">{label}</text></row></box>"#,
        ),
        (
            "fit_parent",
            r#"<row class="abs fit"><text class="label">{label}</text></row>"#,
        ),
        (
            "overflowing",
            r#"<box class="abs tiny"><row class="chip"><text class="label">{label}</text></row></box>"#,
        ),
    ] {
        for (motion, padding) in [(false, 0), (true, 0), (false, 12), (true, 12)] {
            let case = format!(
                "{name}/{}/{padding}",
                if motion { "motion" } else { "reduced" }
            );
            if filter.as_deref().is_some_and(|filter| filter != case) {
                continue;
            }
            let source = format!(
                r##"
<script lang="luau">
grown = false
label = "ab"
function mutate()
    grown = not grown
    label = grown and "abcdefghijklmnopq" or "ab"
end
</script>
<template><box class="scene"><box class="anchor">{inner}</box></box></template>
<style>
.scene {{ width: 320px; height: 120px; background: #203040; }}
.anchor {{ position: relative; left: 40px; top: 20px; width: 60px; height: 40px; padding: {padding}px; background: #405060; }}
.abs {{ position: absolute; left: 10px; top: 30px; background: #a03050; padding: 4px; }}
.tiny {{ width: 20px; height: 16px; }}
.fit {{ width: fit; }}
.lifted {{ transform: translateY(-6px); }}
.chip {{ background: #30a050; padding: 2px; }}
.label {{ color: #ffffff; font-size: 14px; }}
</style>"##
            );
            let mut component = test_frontend_component(&source);
            let mut full = test_frontend_component(&source);
            full.force_full_template_build = true;
            reduce_motion(&mut full);
            if !motion {
                reduce_motion(&mut component);
            }
            let mut buffer = PixelBuffer::new(width, height);
            let mut expected = PixelBuffer::new(width, height);
            for _ in 0..3 {
                component
                    .paint_raster(&theme, extent, &mut buffer, 1.0)
                    .unwrap();
                full.paint_raster(&theme, extent, &mut expected, 1.0)
                    .unwrap();
            }
            for turn in 0..4 {
                component.call_namespaced_handler("mutate", &[]).unwrap();
                full.call_namespaced_handler("mutate", &[]).unwrap();
                full.paint_raster(&theme, extent, &mut expected, 1.0)
                    .unwrap();
                for frame in 0..8 {
                    component
                        .paint_raster(&theme, extent, &mut buffer, 1.0)
                        .unwrap();
                    assert_retained_pixels_match_fresh_paint(
                        &mut component,
                        &buffer,
                        width,
                        height,
                        &format!("{case}, turn {turn}, frame {frame}"),
                    );
                    if motion {
                        mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(40));
                    }
                }
                let differing = buffer
                    .data()
                    .chunks(4)
                    .zip(expected.data().chunks(4))
                    .filter(|(patched, full)| patched != full)
                    .count();
                assert_eq!(
                    differing, 0,
                    "{case}, turn {turn}: settled frame differs from a full build"
                );
            }
        }
    }
}

#[test]
fn hovered_absolute_bubbles_damage_every_frame_they_leave() {
    let theme = default_theme();
    let filter = std::env::var("MESH_ABSOLUTE_DAMAGE_CASE").ok();
    let source = r##"
<script lang="luau">
clock = "08:20"
function mutate() clock = clock == "08:20" and "08:21" or "08:20" end
</script>
<template><box class="cluster">
<row class="bubble clock"><column class="face"><text class="time">{clock}</text><text>Monday</text></column><column class="detail"><text>December 14</text><text>2026</text></column></row>
<column class="bubble music"><row class="face small"><text>M</text></row><column class="detail"><text>No tunes yet</text><text>Play something</text></column></column>
<row class="bubble other"><text>x</text></row>
</box></template>
<style>
.cluster { position: relative; width: 480px; height: 300px; background: #fff4f0; }
.bubble { position: absolute; padding: 0; gap: 12px; overflow: hidden; border-radius: 9999px; border: 3px solid #ffffff; box-shadow: 0 6px 14px #7a3c6e30; transform: scale(1); z-index: 1;
  transition: width 200ms spring(220, 13), height 200ms spring(220, 13), border-radius 120ms ease-out, transform 160ms spring(300, 11); }
.bubble:hover { transform: scale(1.04); z-index: 8; }
.clock { right: 14px; top: 12px; width: 168px; height: 168px; background: #e05080; }
.music { right: 196px; top: 20px; width: 122px; height: 122px; background: #9070e0; flex-direction: column; }
.other { right: 168px; top: 150px; width: 106px; height: 106px; background: #e0c040; }
.clock:hover { width: 330px; }
.music:hover { width: 270px; height: 268px; border-radius: 64px; align-items: center; }
.face { width: 162px; height: 162px; flex-shrink: 0; justify-content: center; align-items: center; }
.small { width: 116px; height: 116px; }
.time { font-size: 40px; color: #402040; }
.detail { flex-shrink: 0; gap: 4px; }
</style>"##;
    for scale in [1.0f32, 1.5] {
        for (target, point) in [("clock", (380.0, 90.0)), ("music", (220.0, 80.0))] {
            let case = format!("{target}/{scale}");
            if filter.as_deref().is_some_and(|filter| filter != case) {
                continue;
            }
            let clock = mesh_core_scripting::clock::ManualClock::hold();
            let mut component = test_frontend_component(source);
            let (width, height) = ((480.0 * scale) as u32, (300.0 * scale) as u32);
            let extent = SurfaceExtent::unpadded(480, 300);
            let mut buffer = PixelBuffer::new(width, height);
            for _ in 0..3 {
                component
                    .paint_raster(&theme, extent, &mut buffer, scale)
                    .unwrap();
            }
            for (turn, hovered) in [true, false, true, false].into_iter().enumerate() {
                let event = if hovered {
                    ComponentInput::PointerMove {
                        x: point.0,
                        y: point.1,
                    }
                } else {
                    ComponentInput::PointerLeave
                };
                component.handle_input(&theme, 480, 300, event).unwrap();
                for frame in 0..14 {
                    if frame == 5 {
                        component.call_namespaced_handler("mutate", &[]).unwrap();
                    }
                    component
                        .paint_raster(&theme, extent, &mut buffer, scale)
                        .unwrap();
                    let selected = component.retained_display_list.select_paint_commands(
                        Some(DamageRect {
                            x: 0,
                            y: 0,
                            width: 480,
                            height: 300,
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
                    let differing: Vec<usize> = buffer
                        .data()
                        .chunks(4)
                        .zip(fresh.data().chunks(4))
                        .enumerate()
                        .filter(|(_, (painted, full))| painted != full)
                        .map(|(index, _)| index)
                        .collect();
                    if let (Some(first), Some(last)) = (differing.first(), differing.last()) {
                        let w = width as usize;
                        panic!(
                            "{case}, turn {turn}, frame {frame}: {} stale pixels from ({}, {}) to ({}, {})",
                            differing.len(),
                            first % w,
                            first / w,
                            last % w,
                            last / w
                        );
                    }
                    clock.advance(std::time::Duration::from_millis(16));
                }
            }
        }
    }
}

#[test]
fn moved_absolute_boxes_damage_their_old_bounds_mid_animation() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let filter = std::env::var("MESH_ABSOLUTE_DAMAGE_CASE").ok();
    for (name, binding) in [
        ("inset", r#"style:left={x} style:top={y}"#),
        (
            "translate",
            r#"style:transform={"translate(" .. x .. ", " .. y .. ")"}"#,
        ),
        ("margin", r#"style:margin-left={x} style:margin-top={y}"#),
    ] {
        for scale in [1.0f32, 1.5] {
            for every in [2usize] {
                let case = format!("{name}/{scale}/{every}");
                if filter.as_deref().is_some_and(|filter| filter != case) {
                    continue;
                }
                let source = format!(
                    r##"
<script lang="luau">
step = 0
x = "10px"
y = "10px"
label = "card"
function mutate()
    step += 1
    x = tostring(10 + (step * 37) % 200) .. "px"
    y = tostring(10 + (step * 23) % 120) .. "px"
    label = step % 2 == 0 and "card" or "a wider card"
end
</script>
<template><box class="board"><column class="card" {binding}><row class="chrome"><text>{{label}}</text></row><box class="body" /></column></box></template>
<style>
.board {{ position: relative; width: 400px; height: 240px; background: #203040; }}
.card {{ position: absolute; left: 10px; top: 10px; width: fit; padding: 6px; background: #c04060; border-radius: 8px; box-shadow: 0 4px 8px #0008; }}
.chrome {{ background: #40c060; padding: 2px; }}
.body {{ width: 60px; height: 30px; background: #e0e0e0; }}
</style>"##
                );
                let mut component = test_frontend_component(&source);
                let mut full = test_frontend_component(&source);
                full.force_full_template_build = true;
                let mut expected = PixelBuffer::new((400.0 * scale) as u32, (240.0 * scale) as u32);
                let (width, height) = ((400.0 * scale) as u32, (240.0 * scale) as u32);
                let extent = SurfaceExtent::unpadded(400, 240);
                let mut buffer = PixelBuffer::new(width, height);
                for _ in 0..3 {
                    component
                        .paint_raster(&theme, extent, &mut buffer, scale)
                        .unwrap();
                }
                for frame in 0..40 {
                    if frame % every == 0 && frame < 28 {
                        component.call_namespaced_handler("mutate", &[]).unwrap();
                        full.call_namespaced_handler("mutate", &[]).unwrap();
                    }
                    full.paint_raster(&theme, extent, &mut expected, scale)
                        .unwrap();
                    component
                        .paint_raster(&theme, extent, &mut buffer, scale)
                        .unwrap();
                    let selected = component.retained_display_list.select_paint_commands(
                        Some(DamageRect {
                            x: 0,
                            y: 0,
                            width: 400,
                            height: 240,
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
                    let differing: Vec<usize> = buffer
                        .data()
                        .chunks(4)
                        .zip(fresh.data().chunks(4))
                        .enumerate()
                        .filter(|(_, (painted, full))| painted != full)
                        .map(|(index, _)| index)
                        .collect();
                    if let (Some(first), Some(last)) = (differing.first(), differing.last()) {
                        let w = width as usize;
                        panic!(
                            "{case}, frame {frame}: {} stale pixels from ({}, {}) to ({}, {})",
                            differing.len(),
                            first % w,
                            first / w,
                            last % w,
                            last / w
                        );
                    }
                    mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(12));
                }
                for _ in 0..30 {
                    mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(40));
                    component
                        .paint_raster(&theme, extent, &mut buffer, scale)
                        .unwrap();
                    full.paint_raster(&theme, extent, &mut expected, scale)
                        .unwrap();
                }
                let mut settled = PixelBuffer::new(width, height);
                let mut fresh = test_frontend_component(&source);
                for _ in 0..step_count(every) {
                    fresh.call_namespaced_handler("mutate", &[]).unwrap();
                }
                reduce_motion(&mut fresh);
                fresh
                    .paint_raster(&theme, extent, &mut settled, scale)
                    .unwrap();
                let stale = buffer
                    .data()
                    .chunks(4)
                    .zip(settled.data().chunks(4))
                    .filter(|(a, b)| a != b)
                    .count();
                let twin = expected
                    .data()
                    .chunks(4)
                    .zip(settled.data().chunks(4))
                    .filter(|(a, b)| a != b)
                    .count();
                assert_eq!(
                    (stale, twin),
                    (0, 0),
                    "{case}: settled pixels differ from a fresh paint (patched, full twin)"
                );
            }
        }
    }
}

fn step_count(every: usize) -> usize {
    (0..28).filter(|frame| frame % every == 0).count()
}

#[test]
fn absolute_content_in_a_padded_surface_reserve_damages_its_old_bounds() {
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let source = r##"
<script lang="luau">
grown = false
label = "ab"
x = "20px"
function mutate()
    grown = not grown
    label = grown and "abcdefghijklmnopqrstu" or "ab"
    x = grown and "-30px" or "20px"
end
</script>
<template><box class="root"><row class="abs" style:left={x}><text class="label">{label}</text></row></box></template>
<style>
.root { position: relative; width: 300px; height: 100px; background: #203040; }
.abs { position: absolute; top: 70px; width: fit; padding: 6px; background: #c04060; }
.label { color: #ffffff; font-size: 16px; }
</style>"##;
    for scale in [1.0f32, 1.5] {
        for motion in [false, true] {
            let mut component = test_frontend_component(source);
            if !motion {
                reduce_motion(&mut component);
            }
            let extent = SurfaceExtent::padded((300, 100), (400, 200));
            let (width, height) = ((400.0 * scale) as u32, (200.0 * scale) as u32);
            let mut buffer = PixelBuffer::new(width, height);
            for _ in 0..3 {
                component
                    .paint_raster(&theme, extent, &mut buffer, scale)
                    .unwrap();
            }
            for turn in 0..4 {
                component.call_namespaced_handler("mutate", &[]).unwrap();
                for frame in 0..10 {
                    component
                        .paint_raster(&theme, extent, &mut buffer, scale)
                        .unwrap();
                    let selected = component.retained_display_list.select_paint_commands(
                        Some(DamageRect {
                            x: 0,
                            y: 0,
                            width: 400,
                            height: 200,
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
                    let differing: Vec<usize> = buffer
                        .data()
                        .chunks(4)
                        .zip(fresh.data().chunks(4))
                        .enumerate()
                        .filter(|(_, (painted, full))| painted != full)
                        .map(|(index, _)| index)
                        .collect();
                    if let (Some(first), Some(last)) = (differing.first(), differing.last()) {
                        let w = width as usize;
                        panic!(
                            "scale {scale} motion {motion}, turn {turn}, frame {frame}: {} stale pixels from ({}, {}) to ({}, {})",
                            differing.len(),
                            first % w,
                            first / w,
                            last % w,
                            last / w
                        );
                    }
                    if motion {
                        mesh_core_scripting::clock::sleep(std::time::Duration::from_millis(30));
                    }
                }
            }
        }
    }
}

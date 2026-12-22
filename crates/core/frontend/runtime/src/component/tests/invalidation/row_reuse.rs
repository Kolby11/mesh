//! Reused rows of a keyed `{#for}` against a surface that builds every row.

use super::narrow_script::{apply_audio_update, prime_audio_component};
use super::*;
use serde_json::json;

const LIST: &str = r##"
<script lang="luau">
picked = ""
accent = "#ff0000"
unread = 0
local mark = "-"
rows = {}
local function row(id, revision)
    return { id = id, name = "Row " .. id, on = (id + revision) % 2 == 0, tags = { "x" .. revision } }
end
for i = 1, 6 do rows[i] = row(i, 0) end
function pick(id) picked = picked .. id .. "," end
function hover() picked = picked .. "h" end
function reset() rows = { row(1, 0), row(2, 0), row(3, 0) } end
function insert(at, id) local next = table.clone(rows); table.insert(next, math.min(at, #next + 1), row(id, 0)); rows = next end
function remove(at) local next = table.clone(rows); table.remove(next, at); rows = next end
function move(from, to)
    local next = table.clone(rows)
    local moved = table.remove(next, from)
    if moved then table.insert(next, math.min(to, #next + 1), moved) end
    rows = next
end
function edit(at, revision) if rows[at] then rows[at] = row(rows[at].id, revision) end end
function edit_and_remove(at, revision) edit(at, revision); remove(1) end
function recolor(value) accent = value; remove(1) end
function remark(value) mark = value; remove(1) end
function marked(name) return name .. mark end
function count(value) unread = value end
</script>
<template><column class="list">
<text>{unread}</text>
{#for row in rows key={row.id}}BODY{/for}
</column></template>
<style>
.list { width: 320px; height: 400px; }
.row { height: 22px; gap: 4px; background: #223344; animation: enter 200ms linear; }
.row-on { background: #446688; }
@keyframes enter { from { opacity: 0; transform: translateX(-20px); } to { opacity: 1; } }
</style>
"##;

fn localized(source: &str) -> FrontendSurfaceComponent {
    test_frontend_component_with_local_components(source, &[], Default::default(), &["locale.read"])
}

fn pair(body: &str) -> [FrontendSurfaceComponent; 2] {
    let source = LIST.replace("BODY", body);
    let mut pair = [localized(&source), localized(&source)];
    pair[1].force_full_template_build = true;
    pair
}

pub(crate) fn assert_same_nodes(reused: &WidgetNode, built: &WidgetNode, case: &str) {
    assert_eq!(reused.tag, built.tag, "{case}");
    assert_eq!(reused.mesh_key(), built.mesh_key(), "{case}");
    assert_eq!(reused.attributes, built.attributes, "{case}");
    assert_eq!(reused.layout, built.layout, "{case}");
    assert_eq!(reused.computed_style, built.computed_style, "{case}");
    assert_eq!(reused.accessibility, built.accessibility, "{case}");
    let place = |node: &WidgetNode| {
        node.template_bindings().map(|bindings| {
            (
                bindings
                    .keyed_item
                    .as_ref()
                    .map(|item| (item.index, item.list.keys.to_vec())),
                bindings.locals.clone(),
            )
        })
    };
    assert_eq!(place(reused), place(built), "{case}");
    assert_eq!(reused.children.len(), built.children.len(), "{case}");
    for (reused, built) in reused.children.iter().zip(built.children.iter()) {
        assert_same_nodes(reused, built, case);
    }
}

fn row_ids(node: &WidgetNode, ids: &mut Vec<(String, mesh_core_elements::NodeId)>) {
    if let Some(key) = node.mesh_key() {
        ids.push((key.to_owned(), node.id));
    }
    node.children.iter().for_each(|child| row_ids(child, ids));
}

fn rows_built(component: &mut FrontendSurfaceComponent) -> u64 {
    component
        .take_invalidation_snapshot()
        .and_then(|snapshot| snapshot.node_visits.get("row_build").copied())
        .unwrap_or_default()
}

/// Random edits of a list, over bodies that may and may not be reused, give
/// the nodes, pixels, identities and handlers of a full rebuild.
#[test]
fn reused_rows_match_rebuilt_rows() {
    let clock = mesh_core_scripting::clock::ManualClock::hold();
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 400);
    for (name, body, reusable) in [
        (
            "flat",
            r#"<row class="row" class:row-on={row.on} onclick={pick(row.id)}><text>{row.name}</text><text style:color={accent}>{row.tags[1]}</text></row>"#,
            true,
        ),
        (
            "branches",
            r#"{#if row.on}<row class="row row-on"><text>{row.name}</text></row>{:else}<text class="row">{string.upper(row.name)}</text>{/if}<box class="row" />"#,
            true,
        ),
        (
            "handlers",
            r#"<row class="row" onclick={pick(row.id)} onpointerenter={hover}><text>{row.name}</text></row>"#,
            true,
        ),
        (
            "library calls",
            r#"<row class="row"><text>{math.max(unread, row.id)}</text></row>"#,
            true,
        ),
        (
            "translations",
            r#"<row class="row"><text>{t("missing.key")}</text></row>"#,
            true,
        ),
        (
            "script function",
            r#"<row class="row"><text>{marked(row.name)}</text></row>"#,
            false,
        ),
        (
            "private local",
            r#"<row class="row"><text>{row.name .. mark}</text></row>"#,
            false,
        ),
        (
            "nested",
            r#"<row class="row"><text>{row.name}</text>{#for tag in row.tags key={tag}}<text>{tag}</text>{/for}</row>"#,
            false,
        ),
    ] {
        let [mut reused, mut built] = pair(body);
        let mut actual = PixelBuffer::new(320, 400);
        let mut expected = PixelBuffer::new(320, 400);
        let mut seed = 7u64;
        let mut below = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let mut next_id = 7;
        let mut ids = Vec::new();
        reused.set_profiling_enabled(true);
        for step in 0..120 {
            let at = below(7) + 1;
            let to = below(7) + 1;
            let (handler, args) = match below(9) {
                0 => ("insert", vec![json!(at), json!(1)]),
                1 => {
                    next_id += 1;
                    ("insert", vec![json!(at), json!(next_id)])
                }
                2 => ("remove", vec![json!(at)]),
                3 => ("move", vec![json!(at), json!(to)]),
                4 => ("edit", vec![json!(at), json!(step)]),
                5 => ("edit_and_remove", vec![json!(at), json!(step)]),
                6 => ("recolor", vec![json!(["#ff0000", "#00ff00"][step % 2])]),
                7 => ("remark", vec![json!(step.to_string())]),
                _ => ("count", vec![json!(step)]),
            };
            let case = format!("{name}, step {step}: {handler} {args:?}");
            if step > 0 {
                reused.call_namespaced_handler(handler, &args).unwrap();
                built.call_namespaced_handler(handler, &args).unwrap();
                built.invalidate_script_state();
            }
            reused
                .paint_raster(&theme, extent, &mut actual, 1.0)
                .unwrap();
            built
                .paint_raster(&theme, extent, &mut expected, 1.0)
                .unwrap();
            let (reused_tree, built_tree) = (
                reused.last_tree.as_ref().unwrap(),
                built.last_tree.as_ref().unwrap(),
            );
            assert_same_nodes(reused_tree, built_tree, &case);
            assert_eq!(actual.data(), expected.data(), "{case}");

            let mut now = Vec::new();
            row_ids(reused_tree, &mut now);
            let unique: HashSet<_> = now.iter().map(|(_, id)| *id).collect();
            assert_eq!(unique.len(), now.len(), "{case}: a node is placed twice");
            for (key, id) in &ids {
                if let Some((_, current)) = now.iter().find(|(current, _)| current == key) {
                    assert_eq!(current, id, "{case}: {key} changed identity");
                }
            }
            ids = now;
            clock.advance(Duration::from_millis([0, 30, 250][step % 3]));
        }
        for (handler, args) in [("reset", vec![]), ("insert", vec![json!(1), json!(101)])] {
            let _ = reused.take_invalidation_snapshot();
            for component in [&mut reused, &mut built] {
                component.call_namespaced_handler(handler, &args).unwrap();
                component
                    .paint_raster(&theme, extent, &mut actual, 1.0)
                    .unwrap();
            }
        }
        let rows = rows_built(&mut reused);
        assert_eq!(
            rows == 1,
            reusable,
            "{name}: {rows} rows built for one insertion"
        );
        let mut keys = Vec::new();
        row_ids(reused.last_tree.as_ref().unwrap(), &mut keys);
        for component in [&mut reused, &mut built] {
            let tree = component.last_tree.take().unwrap();
            for (key, _) in &keys {
                let _ = component.call_node_handler(&tree, key, "click", &[]);
            }
            component.last_tree = Some(tree);
        }
        let picked = |component: &FrontendSurfaceComponent| {
            component
                .runtime_state(component.root_instance_key())
                .and_then(|state| state.get("picked"))
        };
        assert_eq!(picked(&reused), picked(&built), "{name}");
    }
}

/// A list that grows with its rows resizes the container they are styled in,
/// which matters only to rules that query it.
#[test]
fn a_growing_container_rebuilds_rows_only_for_container_queries() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 400);
    for (style, expected) in [
        (".row { height: 20px; }", 1),
        (
            ".row { height: 20px; } @container (min-height: 70px) { .row { height: 30px; } }",
            4,
        ),
    ] {
        let mut component = test_frontend_component(&format!(
            r#"
<script lang="luau">
rows = {{ 1, 2 }}
function grow() local next = table.clone(rows); table.insert(next, #next + 1); rows = next end
</script>
<template><column><column>{{#for row in rows key={{row}}}}<text class="row">{{row}}</text>{{/for}}</column></column></template>
<style>{style}</style>"#
        ));
        component.set_profiling_enabled(true);
        let mut buffer = PixelBuffer::new(320, 400);
        for step in 0..4 {
            let _ = component.take_invalidation_snapshot();
            component
                .paint_raster(&theme, extent, &mut buffer, 1.0)
                .unwrap();
            if step == 2 {
                assert_eq!(rows_built(&mut component), expected, "{style}");
            }
            component.call_namespaced_handler("grow", &[]).unwrap();
        }
        assert_eq!(rendered_text(&component), ["1", "2", "3", "4", "5"]);
    }
}

/// Rows that read a service, or whose expression failed, are built each time.
#[test]
fn rows_with_unseen_inputs_are_built_again() {
    let source = r#"
<script lang="luau">
audio = require('mesh.audio@>=1.0')
rows = { 1, 2, 3 }
limits = 0
function grow() local next = table.clone(rows); table.insert(next, #next + 1); rows = next end
function repair() limits = { top = 9 }; grow() end
</script>
<template><column>{#for row in rows key={row}}BODY{/for}</column></template>
"#;
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(640, 160);
    for (body, expected) in [
        ("<text>{row}:{audio.percent}</text>", ["1:20", "4:20"]),
        (
            "{#if audio.percent > 15}<text>{row}!</text>{/if}",
            ["1!", "4!"],
        ),
        ("<text>{row}:{limits.top}</text>", ["1:9", "4:9"]),
    ] {
        let source = source.replace("BODY", body);
        let mut component = test_frontend_component_with_catalog(
            &source,
            audio_network_catalog(),
            &["service.audio.read"],
        );
        let mut buffer = PixelBuffer::new(640, 160);
        prime_audio_component(&mut component, &theme, &mut buffer);
        component.set_profiling_enabled(true);
        let _ = component.take_invalidation_snapshot();
        apply_audio_update(&mut component, 20, true);
        component.call_namespaced_handler("repair", &[]).unwrap();
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
        assert_eq!(rows_built(&mut component), 4, "{body}");
        let texts = rendered_text(&component);
        assert_eq!([&texts[0], &texts[3]], expected, "{body}");
        component.call_namespaced_handler("grow", &[]).unwrap();
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
        let rows = rows_built(&mut component);
        assert_eq!(rows, if body.contains("limits") { 1 } else { 5 }, "{body}");
    }
}

/// The cost of adding and removing one item of a 90-row list.
#[test]
#[ignore = "release keyed row reuse profile"]
fn keyed_row_reuse_profile() {
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(320, 400);
    let body = r#"<row class="row" class:row-on={row.on} onclick={pick(row.id)}><text>{row.name}</text>{#if row.on}<box class="mark" />{/if}<text style:color={accent}>{row.tags[1]}</text></row>"#;
    for (name, mut component) in ["reused", "rebuilt"].into_iter().zip(pair(body)) {
        let mut pixels = PixelBuffer::new(320, 400);
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        for id in 7..=90 {
            component
                .call_namespaced_handler("insert", &[json!(1), json!(id)])
                .unwrap();
        }
        component
            .paint_raster(&theme, extent, &mut pixels, 1.0)
            .unwrap();
        component.set_profiling_enabled(true);
        let (mut frames, mut builds, mut rows) = (Vec::new(), Vec::new(), 0);
        for step in 0..200 {
            let (handler, args) = if step % 2 == 0 {
                ("remove", vec![json!(1)])
            } else {
                ("insert", vec![json!(1), json!(90)])
            };
            component.call_namespaced_handler(handler, &args).unwrap();
            let _ = component.take_invalidation_snapshot();
            let _ = component.take_profiling_records();
            let started = std::time::Instant::now();
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
            frames.push(started.elapsed().as_secs_f64() * 1000.0);
            builds.push(
                component
                    .take_profiling_records()
                    .iter()
                    .filter(|record| record.stage == mesh_core_debug::ProfilingStage::TreeBuild)
                    .map(|record| record.duration.as_secs_f64() * 1000.0)
                    .sum::<f64>(),
            );
            rows += rows_built(&mut component);
        }
        frames.sort_by(f64::total_cmp);
        builds.sort_by(f64::total_cmp);
        println!(
            "MESH_PERF keyed_rows {name}: {} rows built in 200 frames, tree_build p50 {:.2} ms, frame p50 {:.2} ms",
            rows, builds[100], frames[100]
        );
    }
}

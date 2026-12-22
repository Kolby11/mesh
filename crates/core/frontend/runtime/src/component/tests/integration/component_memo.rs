use super::*;
use mesh_core_frontend_shell_adapter::ComponentContext;
use crate::component::catalog::{
    FrontendCatalog, ResolvedExtensionPointContribution, contribution_entry_key,
    extension_point_key,
};
use mesh_core_diagnostics::Diagnostics;
use mesh_core_frontend::CompiledFrontendModule;
use mesh_core_render::PixelBuffer;
use mesh_core_theme::default_theme;

const PARENT_ID: &str = "@test/memo-surface";

#[test]
fn offscreen_texture_imports_have_independent_layout_and_follow_child_updates() {
    let mut component = memo_surface(
        r##"
<template>
    <row class="stage">
        {#if shown}<Preview fill={fill} split={split} render-import="thumbnail=preview" />{/if}
        <box class="sample" material="return source.eval(p);" material-source="preview" />
        <box class="fallback" material="return source.eval(p);" material-source="unavailable" />
        <Private render-import="private=unavailable" />
    </row>
</template>
<script lang="luau">
local Preview = require("./components/preview.mesh")
local Private = require("./components/private.mesh")
fill = "#ff0000"
split = "50%"
shown = true
function change() fill = "#0000ff" end
function widen() split = "75%" end
function remove() shown = false end
</script>
<style>
    .stage { width: 48px; height: 24px; padding: 0px; gap: 0px; }
    .sample, .fallback { position: absolute; top: 0px; width: 16px; height: 16px; }
    .sample { left: 0px; }
    .fallback { left: 16px; background-color: #00ff00; }
</style>
"##,
        &[
            (
                "Preview",
                r##"
<template>
    <box class="texture" render-source="thumbnail" render-target="128 32" render-export="true">
        <button aria-label="Offscreen button" class="half" style:background-color={fill} style:width={split} />
    </box>
</template>
<script lang="luau">
fill = "#ff0000"
split = "50%"
</script>
<style>
    .texture { flex-direction: row; justify-content: end; background-color: #ffffff; }
    .half { height: 100%; }
</style>
"##,
            ),
            (
                "Private",
                r#"<template><box render-source="private" render-target="8 8" style="background-color: black" /></template>"#,
            ),
        ],
    );
    reduce_motion(&mut component);
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(48, 24);
    let mut pixels = PixelBuffer::new(48, 24);
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    let tree = component.last_tree.as_ref().unwrap();
    let texture = first_node_by_class(tree, "texture").unwrap();
    let sample = first_node_by_class(tree, "sample").unwrap();
    assert_eq!(texture.layout.width, 0.0);
    assert_eq!(sample.layout.width, 16.0);
    let button = first_node_by_class(texture, "half").unwrap();
    for target in [
        mesh_core_elements::InteractionTarget::Semantics,
        mesh_core_elements::InteractionTarget::Pointer,
    ] {
        assert!(!mesh_core_elements::node_can_receive_target(
            tree, button.id, target,
        ));
    }
    // The sample spans the producer's full width. Check the stretched
    // center and both sides of the rounded button away from its corners.
    let assert_sample = |pixels: &PixelBuffer, split: u32, fill| {
        for x in 0..16 {
            let p = pixels.get_pixel(x, 8);
            let expected = if x < split { (255, 255, 255, 255) } else { fill };
            assert_eq!((p.r, p.g, p.b, p.a), expected, "sample at x={x}");
        }
    };
    assert_sample(&pixels, 8, (255, 0, 0, 255));
    assert_eq!(pixels.get_pixel(24, 8).g, 255);
    assert_eq!(pixels.get_pixel(38, 8).a, 0);

    component.call_namespaced_handler("change", &[]).unwrap();
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert_sample(&pixels, 8, (0, 0, 255, 255));

    component.call_namespaced_handler("widen", &[]).unwrap();
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert_sample(&pixels, 4, (0, 0, 255, 255));

    component.call_namespaced_handler("remove", &[]).unwrap();
    component
        .paint_raster(&theme, extent, &mut pixels, 1.0)
        .unwrap();
    assert_eq!(pixels.get_pixel(12, 8).a, 0);
    assert_eq!(pixels.get_pixel(24, 8).g, 255);
}

/// Build a one-surface frontend whose catalog points back at the surface
/// itself so local PascalCase components resolve during render.
fn memo_surface(parent_src: &str, locals: &[(&str, &str)]) -> FrontendSurfaceComponent {
    let compiled = CompiledFrontendModule {
        manifest: minimal_test_manifest(PARENT_ID),
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(parent_src).unwrap().into(),
        public_props: Default::default(),
        local_components: locals
            .iter()
            .map(|(alias, src)| ((*alias).to_string(), parse_component(src).unwrap().into()))
            .collect(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::from([(
            PARENT_ID.into(),
            FrontendCatalogEntry {
                module_dir: PathBuf::from("."),
                compiled: compiled.clone().into(),
            },
        )]),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        compiled,
        PathBuf::from("."),
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: PARENT_ID.into(),
            surface_id: PARENT_ID.into(),
            diagnostics: Diagnostics::new(PARENT_ID),
        })
        .unwrap();
    component.visible = true;
    component
}

fn node_with_content<'a>(node: &'a WidgetNode, content: &str) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::Content)
        .is_some_and(|c| c == content)
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| node_with_content(child, content))
}

/// Force a full script-path rebuild and paint. The first build runs before
/// layout exists, so embedded container sizes settle only from the second
/// build onward — tests warm the memo with one extra rebuild before measuring.
fn rebuild(component: &mut FrontendSurfaceComponent, width: u32, height: u32) -> PixelBuffer {
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(width, height);
    component.invalidate_script_state();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();
    buffer
}

fn runtime_value(
    component: &FrontendSurfaceComponent,
    instance_key: &str,
    name: &str,
) -> Option<serde_json::Value> {
    component
        .runtimes
        .lock()
        .unwrap()
        .get(instance_key)
        .and_then(|runtime| runtime.script_ctx.state().get(name))
}

#[test]
fn unchanged_local_component_rebuild_reuses_memoized_subtree() {
    let mut component = memo_surface(
        r#"
<template>
    <box>
        <Child label="static" />
    </box>
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
</script>
"#,
        &[(
            "Child",
            r#"
<template>
    <text content="{label}" />
</template>
<script lang="luau">
label = ""
</script>
"#,
        )],
    );

    let theme = default_theme();
    let mut initial = PixelBuffer::new(160, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut initial, 1.0)
        .unwrap();
    // Warm-up: the second build settles embedded container sizes post-layout.
    let first = rebuild(&mut component, 160, 60);
    let hits_before = component.component_memo_hit_count();

    // A script-state invalidation with no actual changes rebuilds the surface
    // tree; the untouched child must come from the memo, producing identical
    // pixels.
    let second = rebuild(&mut component, 160, 60);
    assert_eq!(component.component_memo_hit_count(), hits_before + 1);
    assert_eq!(first.data(), second.data());
    let memoized_child =
        node_with_content(component.last_tree.as_ref().unwrap(), "static").unwrap();
    assert_eq!(
        memoized_child
            .attributes
            .get(Prop::Content)
            .map(String::as_str),
        Some("static"),
        "memoized child subtree still renders its content"
    );
    assert!(
        component.component_memo_shares_authored_payload(
            "@test/memo-surface/local:Child",
            memoized_child,
        ),
        "the live memo hit should share its immutable authored payload with the cache"
    );
}

#[test]
fn static_service_import_does_not_invalidate_unrelated_local_components() {
    let mut component = test_frontend_component_with_local_components(
        r#"
<template><column>{#if audio.muted}<text>muted</text>{:else}<text>live</text>{/if}<Child /></column></template>
<script lang="luau">
local audio = require("mesh.audio@>=1.0")
local Child = require("./components/child.mesh")
</script>"#,
        &[("Child", "<template><text>unchanged</text></template>")],
        audio_network_catalog(),
        &["service.audio.read"],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 80);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    let update = |component: &mut FrontendSurfaceComponent, muted| {
        component
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.audio".into(),
                source_module: "@mesh/pipewire-audio".into(),
                payload: serde_json::json!({"percent": 10, "muted": muted}),
            })
            .unwrap();
    };
    update(&mut component, false);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    rebuild(&mut component, 160, 80);
    let hits = component.component_memo_hit_count();
    update(&mut component, true);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    assert!(rendered_text(&component).iter().any(|text| text == "muted"));
    assert!(
        component.component_memo_hit_count() > hits,
        "unchanged child should be reused"
    );
}

#[test]
fn child_static_service_import_does_not_invalidate_its_sibling() {
    let mut component = test_frontend_component_with_local_components(
        r#"
<template><column><Reader /><Sibling /></column></template>
<script lang="luau">
local Reader = require("./components/reader.mesh")
local Sibling = require("./components/sibling.mesh")
</script>"#,
        &[
            (
                "Reader",
                r#"<template>{#if audio.muted}<text>muted</text>{:else}<text>live</text>{/if}</template>
<script lang="luau">local audio = require("mesh.audio@>=1.0")</script>"#,
            ),
            ("Sibling", "<template><text>unchanged</text></template>"),
        ],
        audio_network_catalog(),
        &["service.audio.read"],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 80);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    let update = |component: &mut FrontendSurfaceComponent, muted| {
        component
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.audio".into(),
                source_module: "@mesh/pipewire-audio".into(),
                payload: serde_json::json!({"percent": 10, "muted": muted}),
            })
            .unwrap();
    };
    update(&mut component, false);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    rebuild(&mut component, 160, 80);
    let hits = component.component_memo_hit_count();
    update(&mut component, true);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    assert!(rendered_text(&component).iter().any(|text| text == "muted"));
    assert!(
        component.component_memo_hit_count() > hits,
        "unchanged sibling should be reused"
    );
}

#[test]
fn repeated_local_aliases_have_independent_runtimes_and_memo_entries() {
    let mut component = memo_surface(
        r#"
<template>
    <row>
        <Child label="first" />
        <Child label="second" />
    </row>
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
</script>
"#,
        &[((
            "Child",
            r#"
<template><text content="{label}" /></template>
<script lang="luau">label = ""</script>
"#,
        ))],
    );

    let theme = default_theme();
    let mut initial = PixelBuffer::new(240, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 60), &mut initial, 1.0)
        .unwrap();
    rebuild(&mut component, 240, 60);

    assert_eq!(
        runtime_value(&component, "@test/memo-surface/local:Child#0", "label"),
        Some(serde_json::json!("first"))
    );
    assert_eq!(
        runtime_value(&component, "@test/memo-surface/local:Child#1", "label"),
        Some(serde_json::json!("second"))
    );

    let hits_before = component.component_memo_hit_count();
    rebuild(&mut component, 240, 60);
    assert_eq!(component.component_memo_hit_count(), hits_before + 2);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(node_with_content(tree, "first").is_some());
    assert!(node_with_content(tree, "second").is_some());
}

#[test]
fn loop_rendered_local_aliases_have_independent_positional_instances() {
    let mut component = memo_surface(
        r#"
<template>
    {#for item in items}
        <Child label={item.label} />
    {/for}
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
items = { { label = "first" }, { label = "second" } }
</script>
"#,
        &[((
            "Child",
            r#"
<template><text content="{label}" /></template>
<script lang="luau">label = ""</script>
"#,
        ))],
    );

    let theme = default_theme();
    let mut initial = PixelBuffer::new(240, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 60), &mut initial, 1.0)
        .unwrap();
    // Two loop-rendered roots overfill the surface measured from the first;
    // their 22px text roots shrink to their content once, changing the
    // container size the memo is keyed by.
    rebuild(&mut component, 240, 60);
    rebuild(&mut component, 240, 60);

    assert_eq!(
        runtime_value(&component, "@test/memo-surface/local:Child@0", "label"),
        Some(serde_json::json!("first"))
    );
    assert_eq!(
        runtime_value(&component, "@test/memo-surface/local:Child@1", "label"),
        Some(serde_json::json!("second"))
    );

    let hits_before = component.component_memo_hit_count();
    rebuild(&mut component, 240, 60);
    assert_eq!(component.component_memo_hit_count(), hits_before + 2);
}

#[test]
fn keyed_component_churn_retires_runtimes_memos_and_tasks() {
    let mut component = memo_surface(
        r#"
<template>
    {#for id in items key={id}}<Child />{/for}
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
items = {}
</script>
"#,
        &[("Child", r#"
<template><text content="{value}" /></template>
<script lang="luau">
value = 0
function mount() task.delay(60000, function() value += 1 end) end
</script>
"#)],
    );
    let set_items = |component: &mut FrontendSurfaceComponent, items: Vec<usize>| {
        component.runtimes.lock().unwrap().get_mut(PARENT_ID).unwrap()
            .script_ctx.set_member_state("items", serde_json::json!(items)).unwrap();
        rebuild(component, 160, 80);
    };
    rebuild(&mut component, 160, 80);
    let started = std::time::Instant::now();
    for round in 0..128 {
        set_items(&mut component, (round * 8..round * 8 + 8).collect());
        assert_eq!(component.runtimes.lock().unwrap().len(), 9);
        assert_eq!(component.component_memo.borrow().len(), 8);
        assert!(component.next_script_task_deadline().is_some());
        set_items(&mut component, Vec::new());
        assert_eq!(component.runtimes.lock().unwrap().len(), 1);
        assert!(component.component_memo.borrow().is_empty());
        assert_eq!(component.instance_keys.borrow().keys.len(), 1);
        assert_eq!(component.next_script_task_deadline(), None);
    }
    set_items(&mut component, vec![0]);
    assert!(component.next_script_task_deadline().is_some());
    eprintln!("128 insert/remove rounds with 8 unique children each: {:?}", started.elapsed());
}

#[test]
fn keyed_loop_components_keep_memo_identity_after_reorder() {
    let mut component = memo_surface(
        r#"
<template>
    {#for item in items key={item.id}}
        <Child label={item.label} />
    {/for}
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
items = { { id = "first", label = "First" }, { id = "second", label = "Second" } }
</script>
"#,
        &[(
            "Child",
            r#"
<template><text content="{label}" /></template>
<script lang="luau">label = ""</script>
"#,
        )],
    );

    let theme = default_theme();
    let mut initial = PixelBuffer::new(240, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 60), &mut initial, 1.0)
        .unwrap();
    // As in `loop_rendered_local_aliases_have_independent_positional_instances`,
    // the overfull surface settles on the second rebuild.
    rebuild(&mut component, 240, 60);
    rebuild(&mut component, 240, 60);
    let hits_before = component.component_memo_hit_count();

    component
        .runtimes
        .lock()
        .unwrap()
        .get_mut(PARENT_ID)
        .unwrap()
        .script_ctx
        .set_member_state(
            "items",
            serde_json::json!([
                { "id": "second", "label": "Second" },
                { "id": "first", "label": "First" }
            ]),
        )
        .unwrap();
    rebuild(&mut component, 240, 60);

    assert_eq!(component.component_memo_hit_count(), hits_before + 2);
    assert_eq!(
        runtime_value(
            &component,
            "@test/memo-surface/local:Child@0@key:\"first\"",
            "label"
        ),
        Some(serde_json::json!("First"))
    );
    assert_eq!(
        runtime_value(
            &component,
            "@test/memo-surface/local:Child@0@key:\"second\"",
            "label"
        ),
        Some(serde_json::json!("Second"))
    );
}

#[test]
fn keyed_loop_native_inputs_keep_runtime_value_after_reorder() {
    let mut component = memo_surface(
        r#"
<template>
    {#for item in items key={item.id}}
        <row><text content={item.id} /><input value={item.id} /></row>
    {/for}
</template>
<script lang="luau">
items = { { id = "first" }, { id = "second" } }
</script>
"#,
        &[],
    );
    let theme = default_theme();
    let mut initial = PixelBuffer::new(240, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 60), &mut initial, 1.0)
        .unwrap();

    let first_input =
        first_node_with_attr(component.last_tree.as_ref().unwrap(), "value", "first").unwrap();
    component
        .input_values
        .insert(first_input.id, "edited".into());
    component
        .runtimes
        .lock()
        .unwrap()
        .get_mut(PARENT_ID)
        .unwrap()
        .script_ctx
        .set_member_state(
            "items",
            serde_json::json!([{ "id": "second" }, { "id": "first" }]),
        )
        .unwrap();

    rebuild(&mut component, 240, 60);
    let rebuilt_first =
        first_node_with_attr(component.last_tree.as_ref().unwrap(), "value", "edited")
            .expect("keyed first input retains its runtime value");
    assert!(rebuilt_first.mesh_key().unwrap().contains(":\"first\"%2F0"));
}

#[test]
fn sibling_keyed_loops_with_overlapping_keys_get_distinct_node_ids() {
    let mut component = memo_surface(
        r#"
<template>
    <column>
        {#for item in left key={item}}
            <text content={item} />
        {/for}
        {#for item in right key={item}}
            <text content={item} />
        {/for}
    </column>
</template>
<script lang="luau">
left = { "a", "b" }
right = { "a", "b" }
</script>
"#,
        &[],
    );
    rebuild(&mut component, 240, 120);
    component
        .runtimes
        .lock()
        .unwrap()
        .get_mut(PARENT_ID)
        .unwrap()
        .script_ctx
        .set_member_state("right", serde_json::json!(["b", "a"]))
        .unwrap();
    rebuild(&mut component, 240, 120);

    fn loop_ids(node: &WidgetNode, ids: &mut Vec<NodeId>) {
        if node.loop_identity().is_some() {
            ids.push(node.id);
        }
        for child in &node.children {
            loop_ids(child, ids);
        }
    }
    let mut ids = Vec::new();
    loop_ids(component.last_tree.as_ref().unwrap(), &mut ids);
    assert_eq!(ids.len(), 4);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 4);
}

#[test]
fn control_flow_children_are_layout_transparent() {
    let mut component = memo_surface(
        r#"
<template>
    <row>
        <text content="before" />
        {#if visible}<text content="conditional" />{/if}
        {#for item in items}<text content={item} />{/for}
        <text content="after" />
    </row>
</template>
<script lang="luau">
visible = true
items = { "first", "second" }
</script>
"#,
        &[],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 60), &mut buffer, 1.0)
        .unwrap();

    let row = first_node_with_attr(
        component.last_tree.as_ref().unwrap(),
        "data-mesh-element",
        "row",
    )
    .unwrap();
    assert_eq!(row.children.len(), 5);
    assert!(row.children.iter().all(|child| child.tag == "text"));
}

fn memo_slot_surface(contribution_count: usize) -> FrontendSurfaceComponent {
    let entries = (0..contribution_count)
        .map(|index| {
            (
                "@test/memo-slot-widget".to_string(),
                format!("status-{index}"),
                format!("static slot {index}"),
            )
        })
        .collect::<Vec<_>>();
    slot_surface(&entries)
}

/// A host whose slot holds one contribution per `(source module, local id,
/// label)` entry, each rendering its label.
fn slot_surface(entries: &[(String, String, String)]) -> FrontendSurfaceComponent {
    slot_surface_with_widget_capabilities(entries, &[])
}

fn slot_surface_with_widget_capabilities(
    entries: &[(String, String, String)],
    widget_capabilities: &[&str],
) -> FrontendSurfaceComponent {
    const POINT: &str = "test.memo.slot";
    let mut parent_manifest = minimal_test_manifest(PARENT_ID);
    parent_manifest.hosted_extension_points.insert(
        POINT.into(),
        mesh_core_module::HostedExtensionPoint::default(),
    );
    let parent_compiled = CompiledFrontendModule {
        manifest: parent_manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(&format!(
            "<template><slot extension-point=\"{POINT}\"/></template>"
        ))
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let mut widget_manifest = minimal_test_manifest("@test/memo-slot-widget");
    widget_manifest.package.module_type = mesh_core_module::ModuleType::Widget;
    widget_manifest
        .capabilities
        .required
        .extend(widget_capabilities.iter().map(|capability| capability.to_string()));
    let contribution_compiled = CompiledFrontendModule {
        manifest: widget_manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component("<template><text content=\"{label}\"/></template>")
            .unwrap()
            .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::from([(
            PARENT_ID.into(),
            FrontendCatalogEntry {
                module_dir: PathBuf::from("."),
                compiled: parent_compiled.clone().into(),
            },
        )]),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::from([(
            extension_point_key(PARENT_ID, POINT),
            entries
                .iter()
                .enumerate()
                .map(|(index, (source, id, label))| {
                    let props = serde_json::Map::from_iter([(
                        "label".into(),
                        serde_json::Value::String(label.clone()),
                    )]);
                    ResolvedExtensionPointContribution {
                        source_module_id: source.clone(),
                        contribution_id: id.clone(),
                        order: index as i64,
                        props_fingerprint: crate::component::memo::slot_props_fingerprint(
                            &props,
                        ),
                        props,
                    }
                })
                .collect(),
        )]),
        extension_point_entries: entries
            .iter()
            .map(|(source, id, _)| {
                (
                    contribution_entry_key(source, id),
                    contribution_compiled.clone().into(),
                )
            })
            .collect(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        parent_compiled,
        PathBuf::from("."),
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: PARENT_ID.into(),
            surface_id: PARENT_ID.into(),
            diagnostics: Diagnostics::new(PARENT_ID),
        })
        .unwrap();
    component.visible = true;
    component
}

#[test]
fn equal_local_contribution_ids_from_different_modules_get_separate_instances() {
    let entries = [
        ("@alice/weather", "status", "alice status"),
        ("@bob/battery", "status", "bob status"),
        ("@bob/battery", "clock", "bob clock"),
    ]
    .map(|(source, id, label)| (source.to_string(), id.to_string(), label.to_string()));
    let mut component = slot_surface(&entries);
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(320, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(320, 60), &mut buffer, 1.0)
        .unwrap();
    rebuild(&mut component, 320, 60);

    let tree = component.last_tree.as_ref().unwrap();
    for (_, _, label) in &entries {
        assert!(node_with_content(tree, label).is_some(), "missing {label}");
    }
    let runtimes = component.runtimes.lock().unwrap();
    let keys = runtimes.keys().filter(|key| key.contains("/slot:")).collect::<Vec<_>>();
    assert_eq!(keys.len(), 3, "{keys:?}");
    assert!(keys.iter().any(|key| key.ends_with("/@alice/weather:status")), "{keys:?}");
    assert!(keys.iter().any(|key| key.ends_with("/@bob/battery:status")), "{keys:?}");
    assert!(keys.iter().any(|key| key.ends_with("/clock")), "{keys:?}");
}

#[test]
fn slot_contribution_services_are_cached_for_the_host_surface() {
    let entries = [("@test/memo-slot-widget", "status", "status")]
        .map(|(source, id, label)| (source.to_string(), id.to_string(), label.to_string()));
    let component =
        slot_surface_with_widget_capabilities(&entries, &["service.mesh.packages.read"]);
    assert!(
        component.declared_service_names.contains("mesh.packages"),
        "a slotted contribution's declared service must keep the host's payload cache warm: {:?}",
        component.declared_service_names
    );
}

#[test]
fn unchanged_slot_contribution_reuses_memoized_subtree() {
    let mut component = memo_slot_surface(1);

    let theme = default_theme();
    let mut initial = PixelBuffer::new(160, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut initial, 1.0)
        .unwrap();
    let initial = rebuild(&mut component, 160, 60);
    let hits_before = component.component_memo_hit_count();
    let second = rebuild(&mut component, 160, 60);

    assert_eq!(component.component_memo_hit_count(), hits_before + 1);
    assert_eq!(initial.data(), second.data());
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "static slot 0").is_some());
}

#[test]
fn catalog_generation_rebinds_affected_slot_host_and_keeps_root_runtime() {
    let mut component = memo_slot_surface(1);
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut buffer, 1.0)
        .unwrap();

    let root_runtime_generation = component
        .runtimes
        .lock()
        .unwrap()
        .get(PARENT_ID)
        .unwrap()
        .script_ctx
        .state()
        .mutation_generation();
    assert!(
        component
            .runtimes
            .lock()
            .unwrap()
            .values()
            .any(|runtime| runtime.script_ctx.module_id == "@test/memo-slot-widget")
    );

    let mut next_catalog = (*component.frontend_catalog).clone();
    next_catalog.extension_point_contributions.clear();
    component
        .frontend_catalog_handle
        .replace(next_catalog, None);

    assert_eq!(
        component
            .frontend_catalog
            .extension_point_contributions_for(PARENT_ID, "test.memo.slot")
            .len(),
        1,
        "the surface keeps its coherent old snapshot until notification"
    );
    assert!(component.frontend_catalog_changed());
    assert!(
        component
            .frontend_catalog
            .extension_point_contributions_for(PARENT_ID, "test.memo.slot")
            .is_empty()
    );

    let runtimes = component.runtimes.lock().unwrap();
    assert_eq!(
        runtimes
            .get(PARENT_ID)
            .unwrap()
            .script_ctx
            .state()
            .mutation_generation(),
        root_runtime_generation,
        "an unchanged root runtime must keep its Lua state"
    );
    assert!(
        runtimes
            .values()
            .all(|runtime| runtime.script_ctx.module_id != "@test/memo-slot-widget"),
        "the removed slot widget runtime must be invalidated"
    );
    drop(runtimes);

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut buffer, 1.0)
        .unwrap();
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "static slot 0").is_none());
}

#[test]
fn changed_prop_refreshes_child_without_visiting_unchanged_sibling() {
    let mut component = memo_surface(
        r#"
<template>
    <box>
        <Child label="{parent_label}" />
        <Other />
    </box>
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
local Other = require("./components/other.mesh")
parent_label = "one"
function setLabel()
    parent_label = "two"
end
</script>
"#,
        &[
            (
                "Child",
                r#"
<template>
    <text content="{label}" />
</template>
<script lang="luau">
label = ""
</script>
"#,
            ),
            (
                "Other",
                r#"
<template>
    <text content="sibling" />
</template>
"#,
            ),
        ],
    );

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(200, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(200, 60), &mut buffer, 1.0)
        .unwrap();
    // Warm-up: settle container sizes and populate the memo.
    rebuild(&mut component, 200, 60);
    let hits_before = component.component_memo_hit_count();

    component.call_namespaced_handler("setLabel", &[]).unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(200, 60), &mut buffer, 1.0)
        .unwrap();

    assert_eq!(component.component_memo_hit_count(), hits_before);
    assert!(!component.take_invalidation_snapshot().unwrap().full_rebuild);
    assert_eq!(
        runtime_value(&component, &format!("{PARENT_ID}/local:Child"), "label"),
        Some(serde_json::json!("two"))
    );
    let tree = component.last_tree.as_ref().unwrap();
    assert!(node_with_content(tree, "two").is_some());
    assert!(node_with_content(tree, "sibling").is_some());
}

#[test]
fn nested_descendant_state_change_invalidates_enclosing_memo() {
    let mut component = memo_surface(
        r#"
<template>
    <box>
        <Child />
    </box>
</template>
<script lang="luau">
local Child = require("./components/child.mesh")
</script>
"#,
        &[
            (
                "Child",
                r#"
<template>
    <box>
        <GrandChild />
    </box>
</template>
<script lang="luau">
local GrandChild = require("./components/grand-child.mesh")
</script>
"#,
            ),
            (
                "GrandChild",
                r#"
<template>
    <text content="{value}" />
</template>
<script lang="luau">
value = 0
function bump()
    value = value + 1
end
</script>
"#,
            ),
        ],
    );

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut buffer, 1.0)
        .unwrap();
    assert!(
        node_with_content(component.last_tree.as_ref().unwrap(), "0").is_some(),
        "initial grandchild value renders"
    );
    // Warm-up: settle container sizes and populate the memo, then prove the
    // untouched Child subtree is served from cache.
    rebuild(&mut component, 160, 60);
    let hits_before = component.component_memo_hit_count();
    rebuild(&mut component, 160, 60);
    assert_eq!(component.component_memo_hit_count(), hits_before + 1);
    let hits_before = component.component_memo_hit_count();

    // Mutating the grandchild's state must invalidate the enclosing Child
    // memo entry (descendant generation mismatch), not serve a stale subtree.
    component
        .call_namespaced_handler(
            &format!("__mesh_embed__::{PARENT_ID}/local:Child/local:GrandChild::bump"),
            &[],
        )
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.component_memo_hit_count(), hits_before);
    assert!(
        node_with_content(component.last_tree.as_ref().unwrap(), "1").is_some(),
        "rebuilt grandchild value renders through the enclosing component"
    );
}

#[test]
fn memoized_popover_wrapper_replays_promotion_flag() {
    let popover_src = r#"
<template>
    <popover>
        <text content="menu" />
    </popover>
</template>
"#;
    let mut parent_manifest = minimal_test_manifest(PARENT_ID);
    parent_manifest.dependencies.modules.insert(
        "@mesh/menu-popover".into(),
        mesh_core_module::manifest::DependencySpec::Simple(">=0.1.0".into()),
    );
    let mut popover_manifest = minimal_test_manifest("@mesh/menu-popover");
    popover_manifest.package.module_type = mesh_core_module::ModuleType::Component;

    let parent_compiled = CompiledFrontendModule {
        manifest: parent_manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(
            r#"
<template>
    <box>
        <MenuPopover />
    </box>
</template>
<script lang="luau">
local MenuPopover = require("@mesh/menu-popover")
</script>
"#,
        )
        .unwrap()
        .into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::from([(
            "MenuPopover".into(),
            "@mesh/menu-popover".into(),
        )]),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let popover_compiled = CompiledFrontendModule {
        manifest: popover_manifest,
        source_path: PathBuf::from("src/main.mesh"),
        component: parse_component(popover_src).unwrap().into(),
        public_props: Default::default(),
        local_components: HashMap::new(),
        module_component_imports: HashMap::new(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    };
    let catalog = FrontendCatalog {
        modules: HashMap::from([
            (
                PARENT_ID.into(),
                FrontendCatalogEntry {
                    module_dir: PathBuf::from("."),
                    compiled: parent_compiled.clone().into(),
                },
            ),
            (
                "@mesh/menu-popover".into(),
                FrontendCatalogEntry {
                    module_dir: PathBuf::from("."),
                    compiled: popover_compiled.into(),
                },
            ),
        ]),
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        parent_compiled,
        PathBuf::from("."),
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: PARENT_ID.into(),
            surface_id: PARENT_ID.into(),
            diagnostics: Diagnostics::new(PARENT_ID),
        })
        .unwrap();
    component.visible = true;

    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 60);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut buffer, 1.0)
        .unwrap();
    assert!(component.has_promoted_popover_wrappers.get());
    // Warm-up: settle container sizes and populate the memo.
    rebuild(&mut component, 160, 60);
    let hits_before = component.component_memo_hit_count();

    // On a rebuild that serves the popover wrapper from the memo, the
    // promotion presence flag (reset at the top of each surface build) must be
    // replayed so finalize_tree still collapses the wrapper out of flow.
    component.invalidate_script_state();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 60), &mut buffer, 1.0)
        .unwrap();
    assert_eq!(component.component_memo_hit_count(), hits_before + 1);
    assert!(
        component.has_promoted_popover_wrappers.get(),
        "memo hit must replay the promoted-popover presence flag"
    );
    let tree = component.last_tree.as_ref().unwrap();
    let wrapper = first_node_by_tag(tree, "surface").or(Some(tree)).unwrap();
    assert!(
        find_marker(wrapper),
        "cached wrapper keeps the promoted-popover marker"
    );
}

fn find_marker(node: &WidgetNode) -> bool {
    if node.is_promoted_popover() {
        return true;
    }
    node.children.iter().any(find_marker)
}

// cargo test -p mesh-core-frontend-runtime --release -- memoized_rebuild_beats_full_child_reeval --ignored --nocapture
#[test]
#[ignore = "release-only component render memoization benchmark"]
fn memoized_rebuild_beats_full_child_reeval() {
    let child_src = r#"
<template>
    <row>
        <icon name="{icon}" />
        <text content="{label}" />
        <text content="{detail}" />
    </row>
</template>
<script lang="luau">
icon = "info"
label = ""
detail = ""
effect(function(self)
    detail = string.format("%s!", label)
end)
</script>
"#;
    // Distinct aliases: repeated same-alias instances share one runtime and
    // deliberately miss the memo (props ping-pong bumps the shared state), so
    // model a navigation-bar-style surface of distinct child components.
    let children: String = (0..12)
        .map(|index| format!("        <Item{index} label=\"row {index}\" />\n"))
        .collect();
    let imports: String = (0..12)
        .map(|index| format!("local Item{index} = require(\"./components/item-{index}.mesh\")\n"))
        .collect();
    let parent_src = format!(
        r#"
<template>
    <box>
{children}    </box>
</template>
<script lang="luau">
{imports}</script>
"#
    );
    let aliases: Vec<String> = (0..12).map(|index| format!("Item{index}")).collect();
    let locals: Vec<(&str, &str)> = aliases
        .iter()
        .map(|alias| (alias.as_str(), child_src))
        .collect();
    let mut component = memo_surface(&parent_src, &locals);

    let iterations = 200;
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(400, 300);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(400, 300), &mut buffer, 1.0)
        .unwrap();
    rebuild(&mut component, 400, 300);

    // Miss path: clear the memo before every rebuild so each child re-runs
    // template evaluation, prop sync, and style resolution.
    let miss_started = std::time::Instant::now();
    for _ in 0..iterations {
        component.clear_component_memo();
        rebuild(&mut component, 400, 300);
    }
    let miss_time = miss_started.elapsed();

    // Hit path: unchanged children served from the memo on every rebuild.
    rebuild(&mut component, 400, 300);
    let hits_before = component.component_memo_hit_count();
    let hit_started = std::time::Instant::now();
    for _ in 0..iterations {
        rebuild(&mut component, 400, 300);
    }
    let hit_time = hit_started.elapsed();
    let hits = component.component_memo_hit_count() - hits_before;

    eprintln!(
        "component memoization: forced-miss rebuilds {miss_time:?}; memoized rebuilds {hit_time:?}; ratio {:.1}x; hits={hits}",
        miss_time.as_secs_f64() / hit_time.as_secs_f64()
    );
    assert_eq!(hits, iterations * 12);
    assert!(hit_time < miss_time);
}

#[test]
fn finalized_component_memo_matches_fresh_styles_semantics_and_pixels() {
    const SOURCE: &str = r#"
<template><box class={variant}><Child /></box></template>
<script lang="luau">
local Child = require("./components/child.mesh")
variant = "plain"
</script>
<style>
box { transition: none; }
.warm { color: #ff0000; font-size: 22px; }
.hidden { display: none; }
</style>
"#;
    const CHILD: &str = r#"
<template><button><text content="Memo child" /></button></template>
<style>button { transition: none; } text { transition: none; }</style>
"#;
    fn assert_projection(a: &WidgetNode, b: &WidgetNode) {
        assert_eq!(a.computed_style, b.computed_style);
        assert_eq!(a.accessibility, b.accessibility);
        assert_eq!(
            (a.layout.x, a.layout.y, a.layout.width, a.layout.height),
            (b.layout.x, b.layout.y, b.layout.width, b.layout.height)
        );
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(b.children.iter()) {
            assert_projection(a, b);
        }
    }
    // `transition: none` does not stop layout animation, which samples the
    // frame time; both surfaces must paint at the same time to match.
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let mut memo = memo_surface(SOURCE, &[("Child", CHILD)]);
    let mut fresh = memo_surface(SOURCE, &[("Child", CHILD)]);
    for _ in 0..3 {
        rebuild(&mut memo, 240, 80);
        rebuild(&mut fresh, 240, 80);
    }
    for (variant, width) in [
        ("plain", 240),
        ("warm", 240),
        ("hidden", 240),
        ("plain", 240),
        ("warm", 300),
        ("plain", 300),
    ] {
        for component in [&mut memo, &mut fresh] {
            component
                .runtimes
                .lock()
                .unwrap()
                .get_mut(PARENT_ID)
                .unwrap()
                .script_ctx
                .set_member_state("variant", serde_json::json!(variant))
                .unwrap();
        }
        fresh.clear_component_memo();
        let cached_pixels = rebuild(&mut memo, width, 80);
        let fresh_pixels = rebuild(&mut fresh, width, 80);
        assert_eq!(
            cached_pixels.data(),
            fresh_pixels.data(),
            "{variant} at {width}"
        );
        assert_projection(
            memo.last_tree.as_ref().unwrap(),
            fresh.last_tree.as_ref().unwrap(),
        );
    }
    assert!(memo.component_memo_hit_count() > 0);
}

#[test]
fn localized_children_share_resolver_and_replace_it_on_catalog_change() {
    let source = r#"<template><column><Child /><Child /></column></template><script lang="luau">local Child = require("./components/child.mesh")</script>"#;
    let mut surface = test_frontend_component_with_local_components(
        source,
        &[("Child", "<template><text>{t('message')}</text></template>")],
        InterfaceCatalog::default(),
        &["locale.read"],
    );
    let locale = |value: &str| {
        let mut engine = mesh_core_locale::LocaleEngine::new("en");
        engine.load_module_translations(
            "@test/reactive-surface",
            mesh_core_locale::TranslationSet {
                locale: "en".into(),
                messages: HashMap::from([("message".into(), value.into())]),
            },
        );
        engine
    };
    surface.locale_changed(&locale("first")).unwrap();
    let mut buffer = PixelBuffer::new(160, 80);
    let extent = SurfaceExtent::unpadded(160, 80);
    surface
        .paint_raster(&default_theme(), extent, &mut buffer, 1.0)
        .unwrap();
    assert!(rendered_text(&surface).iter().any(|text| text == "first"));
    let first = surface.shared_i18n_translator("@test/reactive-surface");
    assert!(std::sync::Arc::ptr_eq(
        &first,
        &surface.shared_i18n_translator("@test/reactive-surface")
    ));
    assert!(!std::sync::Arc::ptr_eq(
        &first,
        &surface.shared_i18n_translator("@test/other-module")
    ));
    surface.locale_changed(&locale("second")).unwrap();
    let second = surface.shared_i18n_translator("@test/reactive-surface");
    assert!(!std::sync::Arc::ptr_eq(&first, &second));
    surface
        .paint_raster(&default_theme(), extent, &mut buffer, 1.0)
        .unwrap();
    assert!(rendered_text(&surface).iter().any(|text| text == "second"));
}

#[test]
#[ignore = "release-only localized component mount workload"]
fn localized_component_mount_workload() {
    let theme = default_theme();
    for key_count in [10, 100] {
        for component_count in [1, 100, 1000] {
            let children = "<Child />".repeat(component_count);
            let source = format!(
                "<template><column>{children}</column></template><script lang=\"luau\">local Child = require(\"./components/child.mesh\")</script>"
            );
            let child = "<template><text>{t('key0')}</text></template>";
            let mut samples = [Vec::new(), Vec::new()];
            #[cfg(feature = "allocation-profiling")]
            let mut allocation_samples = [Vec::new(), Vec::new()];
            for repetition in 0..5 {
                let order = if repetition % 2 == 0 { [0, 1] } else { [1, 0] };
                for mode in order {
                    let mut surface = test_frontend_component_with_local_components(
                        &source,
                        &[("Child", child)],
                        InterfaceCatalog::default(),
                        &["locale.read"],
                    );
                    surface.disable_i18n_translator_cache = mode == 0;
                    surface.update_test_locale(|locale| {
                        locale.load_module_translations(
                            "@test/reactive-surface",
                            mesh_core_locale::TranslationSet {
                                locale: "en".into(),
                                messages: (0..key_count)
                                    .map(|index| (format!("key{index}"), format!("value{index}")))
                                    .collect(),
                            },
                        );
                    });
                    surface.runtimes.lock().unwrap().clear();
                    surface.init_root_runtime().unwrap();
                    #[cfg(feature = "allocation-profiling")]
                    let allocation_before = mesh_core_debug::allocation::snapshot();
                    let started = std::time::Instant::now();
                    let tree = surface.build_tree(&theme, 640, 800);
                    let elapsed = started.elapsed();
                    #[cfg(feature = "allocation-profiling")]
                    allocation_samples[mode].push(
                        mesh_core_debug::allocation::snapshot().saturating_delta(allocation_before),
                    );
                    assert_eq!(surface.runtimes.lock().unwrap().len(), component_count + 1);
                    assert!(rendered_text_from_node(&tree, "value0"));
                    samples[mode].push(elapsed.as_secs_f64() * 1000.0);
                }
            }
            for (mode, label) in ["uncached", "shared"].iter().enumerate() {
                samples[mode].sort_by(f64::total_cmp);
                println!(
                    "localized mount {label} components={component_count} catalog_keys={key_count}: median={:.3}ms range={:.3}–{:.3}ms",
                    samples[mode][2], samples[mode][0], samples[mode][4]
                );
                #[cfg(feature = "allocation-profiling")]
                {
                    allocation_samples[mode].sort_by_key(|sample| sample.allocation_count);
                    let middle = allocation_samples[mode][2];
                    println!(
                        "localized mount allocations {label} components={component_count} catalog_keys={key_count}: count={} bytes={} reallocations={}",
                        middle.allocation_count, middle.allocated_bytes, middle.reallocation_count
                    );
                }
            }
            if component_count == 1000 && key_count == 100 {
                #[cfg(feature = "allocation-profiling")]
                assert!(
                    allocation_samples[1][2].allocation_count + 100_000
                        < allocation_samples[0][2].allocation_count,
                    "localized_mount_shared_resolver_allocation_gate"
                );
            }
        }
    }
}

fn rendered_text_from_node(node: &WidgetNode, value: &str) -> bool {
    node.attributes
        .get(Prop::Content)
        .is_some_and(|content| content == value)
        || node
            .children
            .iter()
            .any(|child| rendered_text_from_node(child, value))
}

#[test]
#[cfg(feature = "allocation-profiling")]
fn missing_instance_storage_dense_directory_allocation_gate() {
    use mesh_core_scripting::storage::{StorageManager, StorageScope};
    let root = tempfile::tempdir().unwrap();
    let manager = StorageManager::new(root.path());
    let scopes: Vec<_> = (0..1000)
        .map(|index| StorageScope::frontend("@test/mount", "child", format!("child-{index}")))
        .collect();
    for scope in &scopes {
        assert!(manager.open(scope.clone()).diagnostics().is_empty());
    }
    let before = mesh_core_debug::allocation::snapshot();
    let started = std::time::Instant::now();
    for scope in &scopes {
        let storage = manager.open(scope.clone());
        assert!(storage.diagnostics().is_empty());
        assert_eq!(storage.revision(), 0);
    }
    let elapsed = started.elapsed();
    let allocations = mesh_core_debug::allocation::snapshot().saturating_delta(before);
    println!(
        "missing storage 1000 instances/1000 sibling locks: {elapsed:?}, {} allocations, {} bytes",
        allocations.allocation_count, allocations.allocated_bytes
    );
    assert!(
        allocations.allocation_count < 2_500_000,
        "missing_instance_storage_dense_directory_allocation_gate"
    );
}

#[test]
fn computed_component_props_refresh_child_without_rebuilding_parent() {
    let mut component = memo_surface(
        r#"<template><box><Child label={label(value)} count={value} /><text>{value}</text></box></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = 1
function label(value) return "value:" .. tostring(value) end
function change() value += 1 end
</script>"#,
        &[(
            "Child",
            r#"<props>{ label = { type = "string", default = "" }, count = { type = "number", default = 0 } }</props>
<template><column><text>{props.label}</text><text>{props.count}</text><text>{privateValue}</text></column></template>
<script lang="luau">privateValue = "retained"</script>"#,
        )],
    );
    rebuild(&mut component, 160, 80);
    let _ = component.take_invalidation_snapshot();
    component
        .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::change"), &[])
        .unwrap();
    assert!(
        !component.dirty_types.intersects(
            ComponentDirtyFlags::SCRIPT
                | ComponentDirtyFlags::TEXT
                | ComponentDirtyFlags::SCRIPT_NARROW
        ),
        "child inputs should use retained parent"
    );
    component
        .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::change"), &[])
        .unwrap();
    // The child's bindings that read the changed props are patched at write
    // time, as the parent's own bindings are; nothing is queued for paint.
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "value:3").is_some());
    assert!(component.pending_component_prop_refreshes.is_empty());
    let mut buffer = PixelBuffer::new(160, 80);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(160, 80),
            &mut buffer,
            1.0,
        )
        .unwrap();
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "value:3").is_some());
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "3").is_some());
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "retained").is_some());
    let count = component
        .runtimes
        .lock()
        .unwrap()
        .get(format!("{PARENT_ID}/local:Child").as_str())
        .unwrap()
        .host_props["count"]
        .as_f64();
    assert_eq!(count, Some(3.0));
    let snapshot = component.take_invalidation_snapshot().unwrap();
    assert!(!snapshot.full_rebuild);
    let patched = buffer.data().to_vec();
    let full = rebuild(&mut component, 160, 80);
    assert_eq!(patched, full.data());
}

#[test]
fn child_effects_rerun_when_their_props_change() {
    let mut component = memo_surface(
        r#"<template><box><Child count={value} /></box></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = 1
function change() value += 1 end
</script>"#,
        &[(
            "Child",
            r#"<props>{ count = { type = "number", default = 0 } }</props>
<template><text>{doubled}</text></template>
<script lang="luau">
doubled = "unset"
runs = 0
effect(function() runs += 1; doubled = "doubled:" .. tostring(props.count * 2) end)
</script>"#,
        )],
    );
    rebuild(&mut component, 160, 80);
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "doubled:2").is_some());
    let runs = || runtime_value(&component, &format!("{PARENT_ID}/local:Child"), "runs");
    let settled_runs = runs();
    let mut buffer = PixelBuffer::new(160, 80);
    for (expected, full_rebuild) in [("doubled:4", false), ("doubled:6", true)] {
        component
            .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::change"), &[])
            .unwrap();
        if full_rebuild {
            rebuild(&mut component, 160, 80);
        } else {
            component
                .paint_raster(
                    &default_theme(),
                    SurfaceExtent::unpadded(160, 80),
                    &mut buffer,
                    1.0,
                )
                .unwrap();
        }
        assert!(
            node_with_content(component.last_tree.as_ref().unwrap(), expected).is_some(),
            "{expected} must render in the frame that published the prop"
        );
    }
    let runs = runtime_value(&component, &format!("{PARENT_ID}/local:Child"), "runs");
    assert_eq!(
        runs.and_then(|runs| runs.as_f64()),
        settled_runs.and_then(|runs| runs.as_f64()).map(|runs| runs + 2.0),
        "one rerun per prop change"
    );
}

#[test]
fn component_service_props_refresh_nested_structure_and_preserve_child_state() {
    let mut component = test_frontend_component_with_local_components(
        r#"<template><column><Child label={tostring(audio.percent)} visible={audio.muted} /></column></template>
<script lang="luau">
local audio = require("mesh.audio@>=1.0")
local Child = require("./components/child.mesh")
</script>"#,
        &[
            (
                "Child",
                r#"<template><column>{#if visible}<GrandChild label={label} />{:else}<text>hidden</text>{/if}<text>{privateValue}</text></column></template>
<script lang="luau">
local GrandChild = require("./components/grand.mesh")
label = ""
visible = false
privateValue = "original"
function retain() privateValue = "preserved" end
</script>"#,
            ),
            (
                "GrandChild",
                r#"<template><text>{label}</text></template><script lang="luau">label = ""</script>"#,
            ),
        ],
        audio_network_catalog(),
        &["service.audio.read"],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(160, 80);
    let update = |component: &mut FrontendSurfaceComponent, percent, muted| {
        component
            .handle_service_event(&ServiceEvent::Updated {
                service: "mesh.audio".into(),
                source_module: "@mesh/pipewire-audio".into(),
                payload: serde_json::json!({"percent":percent,"muted":muted}),
            })
            .unwrap();
    };
    update(&mut component, 10, false);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    let root = component.root_instance_key().to_owned();
    component
        .call_namespaced_handler(&format!("__mesh_embed__::{root}/local:Child::retain"), &[])
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    let _ = component.take_invalidation_snapshot();
    update(&mut component, 40, true);
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(160, 80), &mut buffer, 1.0)
        .unwrap();
    assert!(!component.take_invalidation_snapshot().unwrap().full_rebuild);
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "40").is_some());
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "preserved").is_some());
    let patched = buffer.data().to_vec();
    let full = rebuild(&mut component, 160, 80);
    assert_eq!(patched, full.data());
}

#[test]
fn component_prop_expression_failure_retains_prior_prop_while_siblings_update() {
    let mut component = memo_surface(
        r#"<template><column><Child label={label(value)} /><text>{value}</text></column></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = 1
function label(value) if value > 1 then error("invalid label") end return "valid" end
function change() value = 2 end
</script>"#,
        &[(
            "Child",
            r#"<template><text>{label}</text></template><script lang="luau">label = ""</script>"#,
        )],
    );
    rebuild(&mut component, 160, 80);
    component
        .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::change"), &[])
        .unwrap();
    assert!(
        !component
            .dirty_types
            .contains(ComponentDirtyFlags::SCRIPT_NARROW),
        "a failing prop binding must not abort healthy sibling patches"
    );
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "valid").is_some());
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "2").is_some());
    let diagnostics = component.diagnostics.as_ref().expect("diagnostics handle");
    assert!(diagnostics.active_issues().iter().any(|issue| {
        issue.category == mesh_core_diagnostics::DiagnosticCategory::Template
            && issue.message.contains("invalid label")
    }));
}

#[test]
fn component_prop_refresh_preserves_override_and_validates_host_values() {
    let mut component = memo_surface(
        r#"<template><column><Child count={value} /></column></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = 1
function equivalent() value = 1.0 end
function invalid() value = "invalid" end
</script>"#,
        &[(
            "Child",
            r#"<props>{ count = { type = "number", default = 0, min = 0, max = 10 } }</props>
<template><text>{props.count}</text></template>
<script lang="luau">function override() props.count = 7 end</script>"#,
        )],
    );
    rebuild(&mut component, 160, 80);
    component
        .call_namespaced_handler(
            &format!("__mesh_embed__::{PARENT_ID}/local:Child::override"),
            &[],
        )
        .unwrap();
    let mut buffer = PixelBuffer::new(160, 80);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(160, 80),
            &mut buffer,
            1.0,
        )
        .unwrap();
    for handler in ["equivalent", "invalid"] {
        component
            .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::{handler}"), &[])
            .unwrap();
        assert!(!component.dirty_types.intersects(
            ComponentDirtyFlags::SCRIPT
                | ComponentDirtyFlags::TEXT
                | ComponentDirtyFlags::SCRIPT_NARROW
        ));
        component
            .paint_raster(
                &default_theme(),
                SurfaceExtent::unpadded(160, 80),
                &mut buffer,
                1.0,
            )
            .unwrap();
        assert!(node_with_content(component.last_tree.as_ref().unwrap(), "7").is_some());
    }
    let count = component
        .runtimes
        .lock()
        .unwrap()
        .get(format!("{PARENT_ID}/local:Child").as_str())
        .unwrap()
        .host_props["count"]
        .as_f64();
    assert_eq!(count, Some(0.0));
}

#[test]
fn unrecorded_component_prop_boundary_keeps_conservative_rebuild() {
    let mut component = memo_surface(
        r#"<template><Child /></template><script lang="luau">local Child = require("./components/child.mesh")</script>"#,
        &[
            (
                "Child",
                r#"<template><GrandChild label={value} /></template>
<script lang="luau">
local GrandChild = require("./components/grand.mesh")
value = "before"
function change() value = "after" end
</script>"#,
            ),
            (
                "GrandChild",
                r#"<template><text>{label}</text></template><script lang="luau">label = ""</script>"#,
            ),
        ],
    );
    rebuild(&mut component, 160, 80);
    component.template_binding_index =
        crate::component::template_patch::TemplateBindingIndex::build(
            component.last_tree.as_ref().unwrap(),
            &HashMap::new(),
        );
    component
        .call_namespaced_handler(
            &format!("__mesh_embed__::{PARENT_ID}/local:Child::change"),
            &[],
        )
        .unwrap();
    assert!(
        component
            .dirty_types
            .contains(ComponentDirtyFlags::SCRIPT_NARROW)
    );
    let mut buffer = PixelBuffer::new(160, 80);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(160, 80),
            &mut buffer,
            1.0,
        )
        .unwrap();
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "after").is_some());
}

#[test]
fn child_structure_and_sibling_keyed_list_refresh_in_one_batch() {
    let mut component = memo_surface(
        r#"<template><column class="parent"><Child label={value} />{#for item in items key=item.id}<text>{item.label}</text>{/for}</column></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = ""
items = {{ id = "parent", label = "before" }}
function change() value = "after"; items[1].label = "updated" end
</script><style>.parent { width: 160px; height: 80px; }</style>"#,
        &[(
            "Child",
            r#"<template><column>{#if label == ""}{#for row in rows key=row.id}<text>{row.label}</text>{/for}{:else}<text>{label}</text>{/if}</column></template>
<script lang="luau">
label = ""
rows = {{ id = "child", label = "child row" }}
</script>"#,
        )],
    );
    let mut buffer = rebuild(&mut component, 160, 80);
    component
        .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::change"), &[])
        .unwrap();
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(160, 80),
            &mut buffer,
            1.0,
        )
        .unwrap();
    assert!(!component.take_invalidation_snapshot().unwrap().full_rebuild);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(node_with_content(tree, "after").is_some());
    assert!(node_with_content(tree, "updated").is_some());
    assert!(node_with_content(tree, "child row").is_none());
    for _ in 0..3 {
        if !component.wants_immediate_rerender() {
            break;
        }
        component
            .paint_raster(
                &default_theme(),
                SurfaceExtent::unpadded(160, 80),
                &mut buffer,
                1.0,
            )
            .unwrap();
    }
    let expected = rebuild(&mut component, 160, 80);
    assert!(
        buffer.data() == expected.data(),
        "retained pixels must match full rebuild"
    );
}

#[test]
fn child_callbacks_batch_parent_prop_writes_without_rebuilding_parent() {
    let mut component = memo_surface(
        r#"<template><column class="parent"><Child value={value} onbump={bump} /><text>{value}</text></column></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = 1
function bump() value += 1 end
</script><style>.parent { width: 160px; height: 80px; }</style>"#,
        &[(
            "Child",
            r#"<template><text>{value}</text></template>
<script lang="luau">
value = 0
onbump = nil
function click() onbump() end
</script>"#,
        )],
    );
    let mut buffer = rebuild(&mut component, 160, 80);
    let handler = format!("__mesh_embed__::{PARENT_ID}/local:Child::click");
    for _ in 0..2 {
        component.call_namespaced_handler(&handler, &[]).unwrap();
        assert!(
            !component
                .dirty_types
                .contains(ComponentDirtyFlags::SCRIPT_NARROW)
        );
    }
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(160, 80),
            &mut buffer,
            1.0,
        )
        .unwrap();
    assert!(!component.take_invalidation_snapshot().unwrap().full_rebuild);
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "3").is_some());
    let expected = rebuild(&mut component, 160, 80);
    assert!(
        buffer.data() == expected.data(),
        "callback patch must match full rebuild"
    );
}

#[test]
fn memo_reuse_confirms_equal_fingerprints_by_value() {
    let mut component = memo_surface(
        r#"<template><box><Child /></box></template>
<script lang="luau">local Child = require("./components/child.mesh")</script>"#,
        &[("Child", "<template><text>child</text></template>")],
    );
    rebuild(&mut component, 160, 60);
    let instance = format!("{PARENT_ID}/local:Child");
    let props = |label: &str| {
        let mut props = mesh_core_elements::ComponentCompositionProps::default();
        props.values.insert("label", label.to_string());
        props
    };
    let (stored, colliding) = (props("first"), props("second"));
    let calls = std::collections::BTreeMap::new();
    let mut node = mesh_core_elements::WidgetNode::new("box");
    component.store_component_memo(
        &instance,
        7,
        crate::component::memo::MemoPropsRef::Component(&stored, &calls),
        None,
        10.0,
        10.0,
        component.memo_effect_marks(),
        &mut node,
    );
    let lookup = |props: &mesh_core_elements::ComponentCompositionProps| {
        component.lookup_component_memo(
            &instance,
            7,
            crate::component::memo::MemoPropsRef::Component(props, &calls),
            None,
            10.0,
            10.0,
        )
    };
    assert!(lookup(&stored).is_some());
    assert!(
        lookup(&colliding).is_none(),
        "an equal fingerprint over different props must not reuse the subtree"
    );
}

#[test]
fn javascript_child_renders_updated_props_in_the_same_frame() {
    let mut component = memo_surface(
        r#"<template><box><Child count={value} /></box></template>
<script lang="luau">
local Child = require("./components/child.mesh")
value = 1
function change() value += 1 end
</script>"#,
        &[(
            "Child",
            r#"<props>{ count = { type = "number", default = 0 } }</props>
<template><text>{model.label}</text></template>
<script lang="ts">
const label = () => "doubled:" + 2 * Number(mesh.props.count);
const model = { label: label() };
function onUpdate(): void { model.label = label(); }
</script>"#,
        )],
    );
    rebuild(&mut component, 160, 80);
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "doubled:2").is_some());
    component
        .call_namespaced_handler(&format!("__mesh_embed__::{PARENT_ID}::change"), &[])
        .unwrap();
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(160, 80),
            &mut PixelBuffer::new(160, 80),
            1.0,
        )
        .unwrap();
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "doubled:4").is_some());
}

/// A list a child reads from a prop is refreshed by rebuilding only that
/// child, so the enclosing component's memo entry still holds the empty list.
/// Finalization must not copy projections between those different shapes.
#[test]
fn child_list_prop_filling_inside_a_popover_drops_the_stale_parent_memo() {
    let mut component = memo_surface(
        r#"
<template>
    <box><Console /></box>
</template>
<script lang="luau">
local Console = require("./components/console.mesh")
</script>
"#,
        &[
            (
                "Console",
                r#"
<template>
    <column>
        <button ref="prompt" aria-label="Prompt" />
        <popover open={open} anchor-ref="prompt" aria-label="Output">
            <Output output={output} />
        </popover>
    </column>
</template>
<script lang="luau">
local Output = require("./output.mesh")
open = false
output = {}
function help()
    output = { { id = 1, text = "first" }, { id = 2, text = "second", app = "x" } }
    open = true
end
</script>
"#,
            ),
            (
                "Output",
                r#"
<template>
    <column>
        {#for line in output key={line.id}}
            {#if line.app}
                <button aria-label={line.text}><text content={line.text} /></button>
            {:else}
                <text content={line.text} />
            {/if}
        {/for}
    </column>
</template>
<script lang="luau">
output = {}
</script>
"#,
            ),
        ],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(320, 240);
    let mut paint = |component: &mut FrontendSurfaceComponent| {
        component
            .paint_raster(
                &theme,
                SurfaceExtent::unpadded(320, 240),
                &mut buffer,
                1.0,
            )
            .unwrap();
    };
    paint(&mut component);
    paint(&mut component);
    let help = format!("__mesh_embed__::{PARENT_ID}/local:Console::help");
    component.call_namespaced_handler(&help, &[]).unwrap();
    paint(&mut component);
    paint(&mut component);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(node_with_content(tree, "first").is_some());
    assert!(node_with_content(tree, "second").is_some());
}

#[test]
fn retiring_keyed_page_never_recycles_memo_stamps_on_stateful_child_rebuild() {
    let mut component = memo_surface(
        r#"
<template>
    <column>
        <text>{parent_tick}</text>
        {#if page == "list"}
            {#for item in items key={item.id}}
                <EntryCard label={item.name} />
            {/for}
        {:else}
            <ProfilesPanel />
        {/if}
    </column>
</template>
<script lang="luau">
local EntryCard = require("./entry-card.mesh")
local ProfilesPanel = require("./profiles-panel.mesh")
page = "list"
parent_tick = 0
items = {
    { id = "@mesh/one", name = "One" },
    { id = "@mesh/two", name = "Two" },
    { id = "@mesh/three", name = "Three" },
    { id = "@mesh/four", name = "Four" },
    { id = "@mesh/five", name = "Five" },
    { id = "@mesh/six", name = "Six" },
}
function open_profiles() page = "profiles" end
function bump_parent() parent_tick += 1 end
</script>
"#,
        &[
            (
                "EntryCard",
                r#"
<template><text>{label}</text></template>
<script lang="luau">label = ""</script>
"#,
            ),
            (
                "ProfilesPanel",
                r#"
<template>
    <column>
        <text class="prompt-state">{prompt_open and "prompt-visible" or "prompt-hidden"}</text>
        <text class="step-count">{steps}</text>
    </column>
</template>
<script lang="luau">
prompt_open = false
steps = 0
function show_prompt()
    prompt_open = true
    steps += 1
end
</script>
"#,
            ),
        ],
    );
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(240, 200);
    let mut buffer = PixelBuffer::new(240, 200);
    let mut paint = |component: &mut FrontendSurfaceComponent| {
        component
            .paint_raster(&theme, extent, &mut buffer, 1.0)
            .unwrap();
    };

    // Mount the keyed list page first (with slash-containing keys like `@mesh/one`).
    paint(&mut component);
    rebuild(&mut component, 240, 200);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(node_with_content(tree, "One").is_some());
    // Ensure keyed instances escaped `/` so `parent_instance_key` resolves to PARENT_ID.
    let has_escaped = component
        .runtimes
        .lock()
        .unwrap()
        .keys()
        .any(|key| key.contains("%2F"));
    assert!(has_escaped, "slash in loop key must be percent-escaped");

    // Switch to the profiles page; retiring the 6 keyed instances must not reset
    // subtree generation stamps.
    component
        .call_namespaced_handler("open_profiles", &[])
        .unwrap();
    paint(&mut component);
    rebuild(&mut component, 240, 200);
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "prompt-hidden").is_some());

    // Mutate the stateful child via write-time patch, then force a parent rebuild.
    let show_prompt = format!("__mesh_embed__::{PARENT_ID}/local:ProfilesPanel::show_prompt");
    component
        .call_namespaced_handler(&show_prompt, &[])
        .unwrap();
    paint(&mut component);
    assert!(node_with_content(component.last_tree.as_ref().unwrap(), "prompt-visible").is_some());

    component
        .call_namespaced_handler("bump_parent", &[])
        .unwrap();
    rebuild(&mut component, 240, 200);
    let tree = component.last_tree.as_ref().unwrap();
    assert!(
        node_with_content(tree, "prompt-visible").is_some(),
        "parent rebuild must never restore a stale memoized child via a recycled stamp"
    );
    assert!(node_with_content(tree, "prompt-hidden").is_none());
}

/// Children whose effects derive a label from public fields the parent's
/// markup sets: a table global, a scalar global and a list in a keyed loop.
const FIELD_CHILD: &str = r#"<template><column><text>{label}</text><text>{caption}</text></column></template>
<script lang="luau">
notes = {}
name = "default"
label = "unset"
caption = "unset"
runs = 0
effect(function()
    runs += 1
    local texts = {}
    for _, note in notes do texts[#texts + 1] = note end
    label = "notes:" .. table.concat(texts, ",")
end)
effect(function() caption = "name:" .. name end)
</script>"#;

#[test]
fn child_effects_see_public_fields_set_by_the_parents_markup() {
    for looped in [false, true] {
        let child = r#"<Child notes={items} name={name} />"#;
        let body = if looped {
            r#"{#for row in rows key={row.id}}<box><Child notes={row.notes} name={row.name} /></box>{/for}"#
        } else {
            child
        };
        let mut component = memo_surface(
            &format!(
                r#"<template><column>{body}</column></template>
<script lang="luau">
local Child = require("./components/child.mesh")
items = {{ "a" }}
name = "one"
rows = {{ {{ id = "r", notes = items, name = name }} }}
local function publish(list, title)
    items = list
    name = title
    rows = {{ {{ id = "r", notes = list, name = title }} }}
end
function replace() publish({{ "b", "c" }}, "two") end
function append() publish({{ "b", "c", "d" }}, "three") end
</script>"#
            ),
            &[("Child", FIELD_CHILD)],
        );
        rebuild(&mut component, 200, 120);
        let shows =
            |component: &FrontendSurfaceComponent, label: &str, caption: &str, step: &str| {
                let tree = component.last_tree.as_ref().unwrap();
                assert!(
                    node_with_content(tree, label).is_some()
                        && node_with_content(tree, caption).is_some(),
                    "looped={looped}, {step}: expected {label} and {caption}"
                );
            };
        shows(&component, "notes:a", "name:one", "first frame");
        let mut buffer = PixelBuffer::new(200, 120);
        for (handler, label, caption) in [
            ("replace", "notes:b,c", "name:two"),
            ("append", "notes:b,c,d", "name:three"),
        ] {
            component.call_namespaced_handler(handler, &[]).unwrap();
            component
                .paint_raster(
                    &default_theme(),
                    SurfaceExtent::unpadded(200, 120),
                    &mut buffer,
                    1.0,
                )
                .unwrap();
            shows(&component, label, caption, handler);
        }
    }
}

#[test]
fn namespaced_handlers_rerun_effects_reading_the_tables_they_write() {
    let mut component = memo_surface(
        r#"<template><column><text>{summary}</text></column></template>
<script lang="luau">
local function restore() return { { id = "a" } } end
widgets = {}
placed = {}
summary = ""
local function refresh()
    local list = {}
    for _, widget in widgets do list[#list + 1] = { id = widget.id } end
    placed = list
end
function init() widgets = restore() end
effect(refresh)
effect(function()
    local ids = {}
    for _, item in placed do ids[#ids + 1] = item.id end
    summary = "ids:" .. table.concat(ids, ",")
end)
function add()
    local list = table.clone(widgets)
    list[#list + 1] = { id = "b" }
    widgets = list
end
function rename()
    local list = table.clone(widgets)
    list[1] = table.clone(list[1])
    list[1].id = "z"
    widgets = list
end
function edit() widgets[2].id = "y" end
</script>"#,
        &[],
    );
    rebuild(&mut component, 200, 80);
    assert_eq!(
        runtime_value(&component, PARENT_ID, "summary"),
        Some(serde_json::json!("ids:a"))
    );
    for (handler, expected) in [
        ("add".to_string(), "ids:a,b"),
        (format!("__mesh_embed__::{PARENT_ID}::rename"), "ids:z,b"),
        ("edit".to_string(), "ids:z,y"),
    ] {
        component.call_namespaced_handler(&handler, &[]).unwrap();
        assert_eq!(
            runtime_value(&component, PARENT_ID, "summary"),
            Some(serde_json::json!(expected)),
            "{handler} settles before it returns"
        );
        rebuild(&mut component, 200, 80);
        assert!(node_with_content(component.last_tree.as_ref().unwrap(), expected).is_some());
    }
}

/// Everything a frame shows of `node`, one line per node.
fn describe(node: &WidgetNode, out: &mut Vec<String>) {
    // Callback handles are numbered per script context as they are bound.
    let handlers: Vec<_> = node.event_handlers.iter().map(|(event, _)| event).collect();
    out.push(format!(
        "{} {:?} {:?} {:?} {:?} {:?} {:?}",
        node.id,
        node.tag,
        node.layout,
        node.attributes,
        handlers,
        node.source_file(),
        node.computed_style
    ));
    for child in &node.children {
        describe(child, out);
    }
}

/// A nested keyed list inside a child component builds only the item whose
/// inner keys changed, as a build of the whole surface would, and a later
/// surface build does not bring the old rows back.
#[test]
fn child_inner_key_changes_build_one_item_like_a_full_build() {
    let parent = r#"<template><column class="page"><Child title={caption} /></column></template>
<script lang="luau">
local Child = require("./components/child.mesh")
caption = "one"
function retitle() caption = "two" end
</script>
<style>.page { padding: 4px; } .action { color: #ff0000; }</style>"#;
    let child = r#"<template><column><text>{title}</text>{#for card in cards key={card.id}}<row class="card">{#for action in card.actions key={action.key}}<button class="action" onclick={pick(action.label)}><text>{card.id .. action.label}</text></button>{/for}</row>{/for}</column></template>
<script lang="luau">
title = ""
picked = ""
cards = {}
for i = 1, 3 do
    cards[i] = { id = i, actions = { { key = "a", label = "A" }, { key = "b", label = "B" } } }
end
function pick(label) picked = label end
function grow() table.insert(cards[2].actions, 2, { key = "c", label = "C" }) end
function clear() cards[1].actions = {} end
</script>
<style>.card { gap: 6px; } .action { background-color: #00ff00; padding: 2px; }</style>"#;
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let extent = SurfaceExtent::unpadded(320, 200);
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(320, 200);
    let mut patched = memo_surface(parent, &[("Child", child)]);
    let mut rebuilt = memo_surface(parent, &[("Child", child)]);
    rebuilt.force_full_template_build = true;
    for component in [&mut patched, &mut rebuilt] {
        rebuild(component, 320, 200);
        rebuild(component, 320, 200);
    }
    patched.set_profiling_enabled(true);
    let child_key = format!("{PARENT_ID}/local:Child");
    for (handler, key) in [
        ("grow", child_key.as_str()),
        ("clear", child_key.as_str()),
        ("retitle", PARENT_ID),
    ] {
        let _ = patched.take_profiling_records();
        let handler = format!("__mesh_embed__::{key}::{handler}");
        patched.call_namespaced_handler(&handler, &[]).unwrap();
        rebuilt.call_namespaced_handler(&handler, &[]).unwrap();
        if key == PARENT_ID {
            patched.invalidate_script_state();
        }
        rebuilt.invalidate_script_state();
        for component in [&mut patched, &mut rebuilt] {
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
        }
        if key != PARENT_ID {
            let builds: Vec<_> = patched
                .take_profiling_records()
                .into_iter()
                .filter(|record| record.stage == mesh_core_debug::ProfilingStage::TreeBuild)
                .filter_map(|record| record.trigger_kind)
                .collect();
            assert_eq!(builds, ["keyed_item"], "{handler}");
        }
        let (mut actual, mut expected) = (Vec::new(), Vec::new());
        describe(patched.last_tree.as_ref().unwrap(), &mut actual);
        describe(rebuilt.last_tree.as_ref().unwrap(), &mut expected);
        assert_eq!(actual, expected, "{handler}");
    }

    let tree = patched.last_tree.as_ref().unwrap();
    fn button_of<'a>(node: &'a WidgetNode, label: &str) -> Option<&'a WidgetNode> {
        if node.children.iter().any(|text| {
            text.attributes
                .get(Prop::Content)
                .is_some_and(|content| content == label)
        }) {
            return Some(node);
        }
        node.children
            .iter()
            .find_map(|child| button_of(child, label))
    }
    let target = button_of(tree, "2C")
        .unwrap()
        .event_handlers
        .get("click")
        .unwrap()
        .clone();
    patched.call_handler_target(&target, &[]).unwrap();
    assert_eq!(
        runtime_value(&patched, &child_key, "picked"),
        Some(serde_json::json!("C"))
    );
}

/// Inner loops over a call or a script member patch in place while their keys
/// hold and build only the items whose keys changed, as a full build would.
#[test]
fn inner_loops_that_read_state_patch_like_a_full_build() {
    let source = r#"<template><column class="page"><text>{note}</text>{#for card in cards key={card.id}}<row class="card"><text>{card.title}</text>{#for line in lines(card) key={line.key}}<column class="line" onclick={pick(line.label)}><text>{card.title .. line.label}</text>{#for tag in tags key={tag.id}}<text class="tag">{line.key .. tag.name}</text>{/for}</column>{/for}</row>{/for}</column></template>
<script lang="luau">
note = "-"
suffix = "!"
picked = ""
open = {}
tags = { { id = 1, name = "x" }, { id = 2, name = "y" } }
cards = {}
for i = 1, 4 do cards[i] = { id = i, title = "card" .. i, count = i % 3 } end
function lines(card)
    local rows = {}
    for i = 1, card.count + (open[tostring(card.id)] and 2 or 0) do
        rows[i] = { key = "k" .. i, label = card.id .. ":" .. i .. suffix }
    end
    return rows
end
function pick(label) picked = label end
function remark() note = "read by no loop" end
function relabel() suffix = "?" end
function expand() open = { ["2"] = true, ["3"] = true } end
function retitle() cards[1].title = "renamed" end
function collapse() open = {} end
function rename_tag() tags = { { id = 1, name = "z" }, { id = 2, name = "y" } } end
function add_tag() tags = { { id = 3, name = "new" }, { id = 1, name = "z" }, { id = 2, name = "y" } } end
function clear_tags() tags = {} end
function relabel_again() suffix = "." end
</script>
<style>.page { padding: 4px; } .card { gap: 6px; } .line { background-color: #00ff00; padding: 2px; }</style>"#;
    let _clock = mesh_core_scripting::clock::ManualClock::hold();
    let extent = SurfaceExtent::unpadded(640, 480);
    let theme = default_theme();
    let mut pixels = PixelBuffer::new(640, 480);
    let mut patched = memo_surface(source, &[]);
    let mut rebuilt = memo_surface(source, &[]);
    rebuilt.force_full_template_build = true;
    for component in [&mut patched, &mut rebuilt] {
        rebuild(component, 640, 480);
        rebuild(component, 640, 480);
    }
    patched.set_profiling_enabled(true);
    for (handler, builds) in [
        ("remark", &[][..]),
        ("relabel", &[]),
        ("expand", &["keyed_item"]),
        ("retitle", &[]),
        ("collapse", &["keyed_item"]),
        ("rename_tag", &[]),
        ("add_tag", &["keyed_item"]),
        ("clear_tags", &["keyed_item"]),
        ("relabel_again", &[]),
    ] {
        let _ = patched.take_profiling_records();
        patched.call_namespaced_handler(handler, &[]).unwrap();
        rebuilt.call_namespaced_handler(handler, &[]).unwrap();
        rebuilt.invalidate_script_state();
        for component in [&mut patched, &mut rebuilt] {
            component
                .paint_raster(&theme, extent, &mut pixels, 1.0)
                .unwrap();
        }
        let built: Vec<_> = patched
            .take_profiling_records()
            .into_iter()
            .filter(|record| record.stage == mesh_core_debug::ProfilingStage::TreeBuild)
            .filter_map(|record| record.trigger_kind)
            .collect();
        assert_eq!(built, builds, "{handler}");
        let (mut actual, mut expected) = (Vec::new(), Vec::new());
        describe(patched.last_tree.as_ref().unwrap(), &mut actual);
        describe(rebuilt.last_tree.as_ref().unwrap(), &mut expected);
        assert_eq!(actual, expected, "{handler}");
    }
    let line = first_node_by_class(patched.last_tree.as_ref().unwrap(), "line").unwrap();
    let target = line.event_handlers.get("click").unwrap().clone();
    patched.call_handler_target(&target, &[]).unwrap();
    assert_eq!(
        runtime_value(&patched, PARENT_ID, "picked"),
        Some(serde_json::json!("1:1."))
    );
}

/// A call that fails on a write empties its loop and is reported by the full
/// build; the loop comes back when the call works again.
#[test]
fn an_inner_loop_whose_call_fails_falls_back_to_a_full_build() {
    let source = r#"<template><column>{#for card in cards key={card}}<row class="card"><text>{card}</text>{#for line in lines(card) key={line}}<text class="line">{line}</text>{/for}</row>{/for}</column></template>
<script lang="luau">
broken = false
cards = { "a", "b" }
function lines(card)
    if broken then error("no lines") end
    return { card .. "1", card .. "2" }
end
function fail() broken = true end
function recover() broken = false end
</script>"#;
    let mut component = memo_surface(source, &[]);
    rebuild(&mut component, 200, 120);
    rebuild(&mut component, 200, 120);
    let lines = |component: &FrontendSurfaceComponent| {
        fn count(node: &WidgetNode) -> usize {
            usize::from(node.class_tokens().iter().any(|class| class == "line"))
                + node.children.iter().map(count).sum::<usize>()
        }
        count(component.last_tree.as_ref().unwrap())
    };
    assert_eq!(lines(&component), 4);
    for (handler, expected) in [("fail", 0), ("recover", 4)] {
        component.call_namespaced_handler(handler, &[]).unwrap();
        rebuild(&mut component, 200, 120);
        assert_eq!(lines(&component), expected, "{handler}");
    }
}

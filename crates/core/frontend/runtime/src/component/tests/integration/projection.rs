use super::*;
use crate::component::catalog::FrontendCatalog;
use mesh_core_diagnostics::Diagnostics;
use mesh_core_frontend::CompiledFrontendModule;
use mesh_core_frontend_shell_adapter::ComponentContext;
use mesh_core_render::PixelBuffer;
use mesh_core_theme::default_theme;

const PARENT_ID: &str = "@test/projection";
const CARD_KEY: &str = "@test/projection/local:Card";
const WIDTH: u32 = 240;
const HEIGHT: u32 = 200;

const CARD: &str = r##"
<template>
    <column class="card">
        <text class="title">{title}</text>
        <slot />
        {#if slots.actions}<row class="bar"><slot name="actions" /></row>{/if}
        <slot name="detail"><text class="empty">nothing here</text></slot>
        <text class="count">{opened}</text>
    </column>
</template>
<script lang="luau">
title = ""
opened = 0
function open() opened += 1 end
</script>
<style>
    .card { color: #112233; font-size: 20px; }
    .bar { gap: 2px; }
</style>
"##;

fn compiled(
    module_id: &str,
    source: &str,
    locals: &[(&str, &str)],
    imports: &[(&str, &str)],
) -> CompiledFrontendModule {
    let mut manifest = minimal_test_manifest(module_id);
    for (_, module) in imports {
        manifest.dependencies.modules.insert(
            (*module).to_string(),
            mesh_core_module::manifest::DependencySpec::Simple("*".into()),
        );
    }
    CompiledFrontendModule {
        manifest,
        source_path: PathBuf::from(format!("{module_id}/src/main.mesh")),
        component: parse_component(source).unwrap().into(),
        public_props: Default::default(),
        local_components: locals
            .iter()
            .map(|(alias, source)| ((*alias).to_string(), parse_component(source).unwrap().into()))
            .collect(),
        module_component_imports: imports
            .iter()
            .map(|(alias, module)| ((*alias).to_string(), (*module).to_string()))
            .collect(),
        watched_paths: Vec::new(),
        source_bytes: Default::default(),
    }
}

fn surface_with(
    parent: CompiledFrontendModule,
    others: Vec<CompiledFrontendModule>,
) -> FrontendSurfaceComponent {
    let mut modules = HashMap::new();
    for module in std::iter::once(parent.clone()).chain(others) {
        modules.insert(
            module.manifest.package.id.clone(),
            FrontendCatalogEntry {
                module_dir: PathBuf::from("."),
                compiled: module.into(),
            },
        );
    }
    let catalog = FrontendCatalog {
        modules,
        diagnostics: Default::default(),
        extension_point_contributions: HashMap::new(),
        extension_point_entries: HashMap::new(),
        node_slot_placements: Default::default(),
        dependency_forks: Default::default(),
    };
    let mut component = FrontendSurfaceComponent::new_for_test(
        parent,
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
    reduce_motion(&mut component);
    component
}

fn surface(parent: &str, locals: &[(&str, &str)]) -> FrontendSurfaceComponent {
    surface_with(compiled(PARENT_ID, parent, locals, &[]), Vec::new())
}

thread_local! {
    /// A surface keeps its pixels between frames, and a patched frame draws
    /// only its damage, so every paint of one test goes to one buffer.
    static FRAME: std::cell::RefCell<PixelBuffer> =
        std::cell::RefCell::new(PixelBuffer::new(WIDTH, HEIGHT));
}

fn paint(component: &mut FrontendSurfaceComponent) -> Vec<u8> {
    FRAME.with_borrow_mut(|buffer| {
        component
            .paint_raster(
                &default_theme(),
                SurfaceExtent::unpadded(WIDTH, HEIGHT),
                buffer,
                1.0,
            )
            .unwrap();
        buffer.data().to_vec()
    })
}

fn rebuild(component: &mut FrontendSurfaceComponent) -> Vec<u8> {
    component.invalidate_script_state();
    paint(component)
}

fn texts(component: &FrontendSurfaceComponent) -> Vec<String> {
    rendered_text(component)
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .collect()
}

fn child_value(component: &FrontendSurfaceComponent, key: &str, name: &str) -> serde_json::Value {
    component
        .runtimes
        .lock()
        .unwrap()
        .get(key)
        .and_then(|runtime| runtime.script_ctx.state().get(name))
        .unwrap_or_default()
}

fn rgb(r: u8, g: u8, b: u8) -> mesh_core_elements::style::Color {
    mesh_core_elements::style::Color { r, g, b, a: 255 }
}

fn class_path<'a>(node: &'a WidgetNode, class: &str, path: &mut Vec<&'a WidgetNode>) -> bool {
    path.push(node);
    if node
        .attributes
        .get(Prop::Class)
        .is_some_and(|classes| classes.split_whitespace().any(|token| token == class))
    {
        return true;
    }
    if node.children.iter().any(|child| class_path(child, class, path)) {
        return true;
    }
    path.pop();
    false
}

#[test]
fn default_and_named_slots_render_in_source_order_with_fallback() {
    let mut component = surface(
        r#"
<template>
    <Card title="Sound">
        <text class="body">{body}</text>
        <button slot="actions" class="save" onclick={save}><text>Save</text></button>
        <text>second default</text>
        <button slot="actions" class="drop"><text>Drop</text></button>
    </Card>
</template>
<script lang="luau">
local Card = require("./card.mesh")
body = "hello"
function save() body = "saved" end
</script>
"#,
        &[("Card", CARD)],
    );
    paint(&mut component);
    assert_eq!(
        texts(&component),
        ["Sound", "hello", "second default", "Save", "Drop", "nothing here", "0"]
    );
    assert_eq!(
        child_value(&component, CARD_KEY, "slots"),
        serde_json::json!({ "default": true, "actions": true })
    );

    // The content sits inside the child's own elements, not beside them.
    let tree = component.last_tree.as_ref().unwrap();
    let mut path = Vec::new();
    assert!(class_path(tree, "save", &mut path));
    let classes: Vec<_> = path
        .iter()
        .filter_map(|node| node.attributes.get(Prop::Class).map(String::as_str))
        .collect();
    assert_eq!(classes, ["card", "bar", "save"]);
}

#[test]
fn empty_instance_reports_no_slots_and_shows_fallback() {
    let mut component = surface(
        r#"<template><Card title="Bare" /></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
        &[("Card", CARD)],
    );
    paint(&mut component);
    assert_eq!(texts(&component), ["Bare", "nothing here", "0"]);
    assert_eq!(child_value(&component, CARD_KEY, "slots"), serde_json::json!({}));
    let tree = component.last_tree.as_ref().unwrap();
    assert!(first_node_by_class(tree, "bar").is_none());
}

#[test]
fn slots_table_is_read_only_in_script() {
    let mut component = surface(
        r#"<template><Probe><text>x</text></Probe></template>
<script lang="luau">local Probe = require("./probe.mesh")</script>"#,
        &[(
            "Probe",
            r#"<template><column><slot /><text>{seen}</text></column></template>
<script lang="luau">
seen = slots.default and "filled" or "empty"
function tamper() slots.default = false end
</script>"#,
        )],
    );
    paint(&mut component);
    assert_eq!(texts(&component), ["x", "filled"]);
    let handler = format!("__mesh_embed__::{PARENT_ID}/local:Probe::tamper");
    component.call_namespaced_handler(&handler, &[]).unwrap();
    assert_eq!(
        child_value(&component, &format!("{PARENT_ID}/local:Probe"), "slots"),
        serde_json::json!({ "default": true })
    );
}

#[test]
fn projected_handler_runs_in_the_parent_and_patches_without_remounting_the_child() {
    let mut component = surface(
        r#"
<template>
    <Card title="Sound">
        <text class="body">{body}</text>
        <button slot="actions" class="save" onclick={save}><text>Save</text></button>
    </Card>
</template>
<script lang="luau">
local Card = require("./card.mesh")
body = "hello"
function save() body = "saved" end
</script>
"#,
        &[("Card", CARD)],
    );
    paint(&mut component);
    rebuild(&mut component);

    // Give the child state of its own, to prove it survives the parent write.
    let open = format!("__mesh_embed__::{CARD_KEY}::open");
    component.call_namespaced_handler(&open, &[]).unwrap();
    paint(&mut component);
    assert_eq!(child_value(&component, CARD_KEY, "opened"), serde_json::json!(1));

    let tree = component.last_tree.as_ref().unwrap();
    let save = first_node_by_class(tree, "save").unwrap();
    let target = save.event_handlers.get("click").unwrap().clone();
    assert_eq!(target.instance_key(), Some(PARENT_ID));
    component.take_invalidation_snapshot();
    component.call_handler_target(&target, &[]).unwrap();
    assert!(
        !component
            .dirty_types
            .contains(ComponentDirtyFlags::SCRIPT_NARROW),
        "a text binding inside projected content is patched in place"
    );
    let patched = paint(&mut component);
    assert!(!component.take_invalidation_snapshot().unwrap().full_rebuild);
    assert_eq!(texts(&component), ["Sound", "saved", "Save", "nothing here", "1"]);
    assert_eq!(child_value(&component, CARD_KEY, "opened"), serde_json::json!(1));

    let expected = rebuild(&mut component);
    assert!(patched == expected, "patch must match a full rebuild");
    assert_eq!(texts(&component), ["Sound", "saved", "Save", "nothing here", "1"]);
}

/// Props of a child holding slot content are written into the live child, and
/// the content's own bindings are patched in the same batch.
#[test]
fn prop_changes_patch_a_child_holding_projected_content() {
    let mut component = surface(
        r#"
<template>
    <column>
        <Card title={heading} note={label("note")}>
            <text class="body">{body}</text>
        </Card>
    </column>
</template>
<script lang="luau">
local Card = require("./components/card.mesh")
heading = "one"
body = "first"
function label(key) return "label " .. key end
function next() heading = "two"; body = "second" end
function back() heading = "one" end
function content() body = "third" end
</script>
"#,
        &[("Card", r#"
<template>
    <column>
        <text>{title}</text>
        <text>{note}</text>
        <slot />
    </column>
</template>
<script lang="luau">
title = ""
note = ""
</script>
"#)],
    );
    reduce_motion(&mut component);
    paint(&mut component);
    rebuild(&mut component);
    let _ = component.take_invalidation_snapshot();
    for (action, expected) in [
        ("next", ["two", "label note", "second"]),
        ("back", ["one", "label note", "second"]),
        ("content", ["one", "label note", "third"]),
        ("next", ["two", "label note", "second"]),
    ] {
        component.call_namespaced_handler(action, &[]).unwrap();
        let patched = paint(&mut component);
        let snapshot = component.take_invalidation_snapshot().unwrap();
        assert!(snapshot.patched_node_count > 0, "{action}: {snapshot:?}");
        assert_eq!(texts(&component), expected, "{action}");
        assert_eq!(patched, rebuild(&mut component), "{action}");
        let _ = component.take_invalidation_snapshot();
    }
}

/// A prop the child reads in a condition changes its shape, and slot content
/// exists only while the parent template is built.
#[test]
fn structural_prop_change_rebuilds_a_child_holding_projected_content() {
    let mut component = surface(
        r#"
<template>
    <column class="root">
        <Card open={open}><text>{body}</text></Card>
    </column>
</template>
<script lang="luau">
local Card = require("./components/card.mesh")
open = false
body = "first"
function toggle() open = not open; body = body .. "!" end
</script>
<style>.root { width: 200px; height: 120px; }</style>
"#,
        &[("Card", r#"
<template>
    <column>
        {#if open}<text>open</text>{/if}
        <slot />
    </column>
</template>
<script lang="luau">
open = false
</script>
"#)],
    );
    reduce_motion(&mut component);
    paint(&mut component);
    rebuild(&mut component);
    for expected in [vec!["open", "first!"], vec!["first!!"], vec!["open", "first!!!"]] {
        component.call_namespaced_handler("toggle", &[]).unwrap();
        let painted = paint(&mut component);
        assert_eq!(texts(&component), expected);
        assert_eq!(painted, rebuild(&mut component));
    }
}

#[test]
fn child_state_change_keeps_projected_content() {
    let mut component = surface(
        r#"<template><Card title="Sound"><text>{body}</text></Card></template>
<script lang="luau">
local Card = require("./card.mesh")
body = "hello"
</script>"#,
        &[("Card", CARD)],
    );
    paint(&mut component);
    let open = format!("__mesh_embed__::{CARD_KEY}::open");
    component.call_namespaced_handler(&open, &[]).unwrap();
    paint(&mut component);
    assert_eq!(texts(&component), ["Sound", "hello", "nothing here", "1"]);
    rebuild(&mut component);
    assert_eq!(texts(&component), ["Sound", "hello", "nothing here", "1"]);
}

#[test]
fn structural_parent_change_rebuilds_projected_content() {
    let mut component = surface(
        r#"
<template>
    <Card title="List">
        {#if shown}<text>visible</text>{/if}
        {#for item in items key={item.id}}<text class="item">{item.name}</text>{/for}
    </Card>
</template>
<script lang="luau">
local Card = require("./card.mesh")
shown = false
items = { { id = "a", name = "Alpha" } }
function show() shown = true end
function grow() items = { { id = "a", name = "Alpha" }, { id = "b", name = "Beta" } } end
function rename() items = { { id = "a", name = "Anna" }, { id = "b", name = "Beta" } } end
</script>
"#,
        &[("Card", CARD)],
    );
    paint(&mut component);
    rebuild(&mut component);
    assert_eq!(texts(&component), ["List", "Alpha", "nothing here", "0"]);

    for (handler, expected) in [
        ("show", vec!["List", "visible", "Alpha", "nothing here", "0"]),
        ("grow", vec!["List", "visible", "Alpha", "Beta", "nothing here", "0"]),
        ("rename", vec!["List", "visible", "Anna", "Beta", "nothing here", "0"]),
    ] {
        component.call_namespaced_handler(handler, &[]).unwrap();
        paint(&mut component);
        assert_eq!(texts(&component), expected, "after {handler}");
        // The surface root takes its content-measured height on the frame
        // after the content grew.
        let live = paint(&mut component);
        let fresh = rebuild(&mut component);
        assert!(live == fresh, "{handler} must match a full rebuild");
    }
}

#[test]
fn unchanged_rebuild_reuses_the_child_holding_projected_content() {
    let mut component = surface(
        r#"<template><Card title="Sound"><text>{body}</text></Card></template>
<script lang="luau">
local Card = require("./card.mesh")
body = "hello"
function change() body = "changed" end
</script>"#,
        &[("Card", CARD)],
    );
    paint(&mut component);
    let first = rebuild(&mut component);
    let hits = component.component_memo_hit_count();
    let second = rebuild(&mut component);
    assert_eq!(component.component_memo_hit_count(), hits + 1);
    assert!(first == second);

    // The parent's own state is part of what the cached subtree was built from.
    component.call_namespaced_handler("change", &[]).unwrap();
    let hits = component.component_memo_hit_count();
    rebuild(&mut component);
    assert_eq!(component.component_memo_hit_count(), hits);
    assert_eq!(texts(&component), ["Sound", "changed", "nothing here", "0"]);
}

#[test]
fn content_forwarded_through_two_components_follows_the_outer_parent() {
    let mut component = surface(
        r#"<template><Outer><text class="deep">{body}</text></Outer></template>
<script lang="luau">
local Outer = require("./outer.mesh")
body = "one"
function change() body = "two" end
function show() extra = true end
extra = false
</script>"#,
        &[
            (
                "Outer",
                r#"<template><column class="outer"><Inner><slot /><text>outer tail</text></Inner></column></template>
<script lang="luau">local Inner = require("./inner.mesh")</script>"#,
            ),
            (
                "Inner",
                r#"<template><column class="inner"><text>inner head</text><slot /></column></template>"#,
            ),
        ],
    );
    paint(&mut component);
    rebuild(&mut component);
    assert_eq!(texts(&component), ["inner head", "one", "outer tail"]);
    let tree = component.last_tree.as_ref().unwrap();
    let mut path = Vec::new();
    assert!(class_path(tree, "deep", &mut path));
    let classes: Vec<_> = path
        .iter()
        .filter_map(|node| node.attributes.get(Prop::Class).map(String::as_str))
        .collect();
    assert_eq!(classes, ["outer", "inner", "deep"]);

    // Neither component between the parent and the text has state of its own
    // that changes; the forwarded content must still be rebuilt.
    component.call_namespaced_handler("change", &[]).unwrap();
    component.invalidate_script_state();
    paint(&mut component);
    assert_eq!(texts(&component), ["inner head", "two", "outer tail"]);
}

#[test]
fn projected_content_keeps_parent_styles_and_inherits_where_it_lands() {
    let mut component = surface(
        r##"
<template><Card title="Styled"><text class="mark">body</text></Card></template>
<script lang="luau">local Card = require("./card.mesh")</script>
<style>
    .mark { background-color: #ff0000; }
    .title { background-color: #00ff00; }
</style>
"##,
        &[("Card", CARD)],
    );
    paint(&mut component);
    rebuild(&mut component);
    let tree = component.last_tree.as_ref().unwrap();
    let mark = first_node_by_class(tree, "mark").unwrap();
    let card = first_node_by_class(tree, "card").unwrap();
    assert_eq!(mark.module_id(), Some(PARENT_ID));
    assert_eq!(
        mark.computed_style.background_color,
        rgb(255, 0, 0)
    );
    assert_eq!(mark.computed_style.color, card.computed_style.color);
    assert_eq!(mark.computed_style.font_size, card.computed_style.font_size);
}

#[test]
fn module_scoped_parent_styles_reach_content_projected_into_another_module() {
    const FRAME_ID: &str = "@mesh/frame";
    let mut frame = compiled(
        FRAME_ID,
        r##"<template><column class="frame"><text class="mark">frame</text><slot /></column></template>
<style>.mark { background-color: #0000ff; }</style>"##,
        &[],
        &[],
    );
    frame.manifest.package.module_type = mesh_core_module::ModuleType::Component;
    let parent = compiled(
        PARENT_ID,
        r##"<template><Frame><text class="mark">mine</text></Frame></template>
<script lang="luau">local Frame = require("@mesh/frame")</script>
<style>.mark { background-color: #ff0000; }</style>"##,
        &[],
        &[("Frame", FRAME_ID)],
    );
    let mut component = surface_with(parent, vec![frame]);
    paint(&mut component);
    rebuild(&mut component);
    let tree = component.last_tree.as_ref().unwrap();
    let frame = first_node_by_class(tree, "frame").unwrap();
    let marks: Vec<_> = frame
        .children
        .iter()
        .map(|node| (node.module_id(), node.computed_style.background_color))
        .collect();
    assert_eq!(
        marks,
        [
            (Some(FRAME_ID), rgb(0, 0, 255)),
            (Some(PARENT_ID), rgb(255, 0, 0)),
        ]
    );
}

#[test]
fn component_instances_inside_projected_content_belong_to_the_parent() {
    let mut component = surface(
        r#"<template><Card title="Host"><Pill slot="detail" label={body} /></Card></template>
<script lang="luau">
local Card = require("./card.mesh")
local Pill = require("./pill.mesh")
body = "one"
function change() body = "two" end
</script>"#,
        &[
            ("Card", CARD),
            (
                "Pill",
                r#"<template><text class="pill">{label}</text></template>
<script lang="luau">label = ""</script>"#,
            ),
        ],
    );
    paint(&mut component);
    assert_eq!(texts(&component), ["Host", "one", "0"]);
    assert!(
        component
            .runtimes
            .lock()
            .unwrap()
            .contains_key(format!("{PARENT_ID}/local:Pill").as_str())
    );
    component.call_namespaced_handler("change", &[]).unwrap();
    paint(&mut component);
    assert_eq!(texts(&component), ["Host", "two", "0"]);
}

#[test]
fn slot_hosting_component_with_dynamic_props_in_nested_keyed_child_refreshes() {
    const GROUP_CARD: &str = r#"
<template>
    <column class="card">
        <row class="card-head" hidden={title == "" and not has_actions()}>
            <text class="card-title" hidden={title == ""}>{title}</text>
            <row class="card-actions" hidden={not has_actions()}>
                <slot name="actions" />
            </row>
        </row>
        <column class="card-body">
            <slot />
        </column>
    </column>
</template>
<script lang="luau">
title = ""
show_actions = nil
function has_actions()
    if show_actions ~= nil then return show_actions == true end
    return slots.actions == true
end
</script>
"#;
    const ITEM_ROW: &str = r#"
<template>
    <column class="item-row">
        <text class="row-title">{title}</text>
        <slot />
    </column>
</template>
<script lang="luau">
title = ""
</script>
"#;
    const CHILD: &str = r#"
<template>
    <column class="child">
        <text class="summary">{sel_name}</text>
        <Card title={sel_name} show_actions={flag}>
            <button slot="actions" class="act" onclick={update}><text>Act</text></button>
            <ItemRow title={row_title}><text class="inner">{inner}</text></ItemRow>
        </Card>
    </column>
</template>
<script lang="luau">
local Card = require("./card.mesh")
local ItemRow = require("./item-row.mesh")
sel_name = "Monitor A"
flag = false
row_title = "Row A"
inner = "Inner A"
function update()
    sel_name = "Monitor B"
    flag = true
    row_title = "Row B"
    inner = "Inner B"
end
function update_again()
    sel_name = "Monitor C"
    flag = false
    row_title = "Row C"
    inner = "Inner C"
end
</script>
"#;
    const PAGE: &str = r#"
<template>
    <column class="page">
        {#for section in sections key={section.id}}
            <Child />
        {/for}
    </column>
</template>
<script lang="luau">
local Child = require("./child.mesh")
sections = { { id = "main" } }
</script>
"#;
    const ROOT: &str = r#"
<template>
    <column class="root" style="width: 240px; height: 200px">
        <Page />
    </column>
</template>
<script lang="luau">
local Page = require("./page.mesh")
</script>
"#;

    let mut component = surface(
        ROOT,
        &[
            ("Page", PAGE),
            ("Child", CHILD),
            ("Card", GROUP_CARD),
            ("ItemRow", ITEM_ROW),
        ],
    );
    paint(&mut component);
    rebuild(&mut component);
    assert_eq!(
        texts(&component),
        ["Monitor A", "Monitor A", "Row A", "Inner A"]
    );
    let child_key = format!("{PARENT_ID}/local:Page/local:Child@0@key:\"main\"");
    let actions = first_node_by_class(component.last_tree.as_ref().unwrap(), "card-actions")
        .expect("card-actions");
    assert_eq!(actions.attributes.get(Prop::Hidden).map(String::as_str), Some("true"));

    let update_handler = format!("__mesh_embed__::{child_key}::update");
    component.call_namespaced_handler(&update_handler, &[]).unwrap();
    let live_b = paint(&mut component);
    component
        .retained_tree
        .assert_complete(component.last_tree.as_ref().unwrap());
    assert_eq!(
        texts(&component),
        ["Monitor B", "Monitor B", "Act", "Row B", "Inner B"]
    );
    let actions = first_node_by_class(component.last_tree.as_ref().unwrap(), "card-actions")
        .expect("card-actions");
    assert_eq!(actions.attributes.get(Prop::Hidden).map(String::as_str), Some("false"));
    let fresh_b = rebuild(&mut component);
    assert!(live_b == fresh_b, "first update must match a full rebuild");

    // An unchanged rebuild must reuse both the nested projected Card and
    // ItemRow via settled projection stamps.
    let hits_before = component.component_memo_hit_count();
    let settled_b = rebuild(&mut component);
    assert!(settled_b == fresh_b);
    assert!(
        component.component_memo_hit_count() > hits_before,
        "unchanged rebuild after projected prop sync must hit component memo"
    );

    let update_again = format!("__mesh_embed__::{child_key}::update_again");
    component.call_namespaced_handler(&update_again, &[]).unwrap();
    let live_c = paint(&mut component);
    component
        .retained_tree
        .assert_complete(component.last_tree.as_ref().unwrap());
    assert_eq!(
        texts(&component),
        ["Monitor C", "Monitor C", "Row C", "Inner C"]
    );
    let actions = first_node_by_class(component.last_tree.as_ref().unwrap(), "card-actions")
        .expect("card-actions");
    assert_eq!(actions.attributes.get(Prop::Hidden).map(String::as_str), Some("true"));
    let fresh_c = rebuild(&mut component);
    assert!(live_c == fresh_c, "second update must match a full rebuild");
}

// cargo test -p mesh-core-frontend-runtime --release --features test-support -- projected_content_rebuild_cost --ignored --nocapture
#[test]
#[ignore = "release-only projected-content measurement"]
fn projected_content_rebuild_cost() {
    const ITEMS: usize = 200;
    const RUNS: usize = 40;
    let items = (0..ITEMS)
        .map(|index| format!("{{ id = \"{index}\", name = \"Item {index}\" }}"))
        .collect::<Vec<_>>()
        .join(", ");
    let script = format!(
        "local Card = require(\"./card.mesh\")\nitems = {{ {items} }}\ntick = 0\n\
         function bump() tick += 1 end"
    );
    let rows = r#"{#for item in items key={item.id}}<row class="item"><text>{item.name}</text><text>{tick}</text></row>{/for}"#;
    let inline = format!(
        r#"<template><column class="card"><text>Inline</text>{rows}<text class="empty">nothing here</text></column></template>
<script lang="luau">{script}</script>"#
    );
    let projected = format!(
        r#"<template><Card title="Projected">{rows}</Card></template>
<script lang="luau">{script}</script>"#
    );
    let measure = |source: &str| {
        let mut component = surface(source, &[("Card", CARD)]);
        paint(&mut component);
        rebuild(&mut component);
        let mut rebuilds = Vec::with_capacity(RUNS);
        let mut patches = Vec::with_capacity(RUNS);
        for _ in 0..RUNS {
            let started = std::time::Instant::now();
            rebuild(&mut component);
            rebuilds.push(started.elapsed());
            component.call_namespaced_handler("bump", &[]).unwrap();
            let started = std::time::Instant::now();
            paint(&mut component);
            patches.push(started.elapsed());
        }
        rebuilds.sort();
        patches.sort();
        (
            (rebuilds[0], rebuilds[RUNS / 2], rebuilds[RUNS - 1]),
            (patches[0], patches[RUNS / 2], patches[RUNS - 1]),
        )
    };
    let (inline_rebuild, inline_patch) = measure(&inline);
    let (projected_rebuild, projected_patch) = measure(&projected);
    eprintln!(
        "projected content, {ITEMS} keyed rows, {RUNS} runs (min/median/max)\n\
         forced rebuild + paint: inline {inline_rebuild:?}; projected {projected_rebuild:?}\n\
         one member write + paint: inline {inline_patch:?}; projected {projected_patch:?}"
    );
}

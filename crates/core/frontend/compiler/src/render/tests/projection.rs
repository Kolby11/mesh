use super::super::*;
use super::common::*;
use crate::TemplateExpressionResult;
use crate::test_support::LuauExpressions;
use mesh_core_component::ComponentFile;
use mesh_core_elements::{ComponentCompositionProps, EventHandlerCall, Prop};
use std::collections::{BTreeMap, HashMap};

/// Renders local components from a table, each with its own state, the way
/// the component host does for one surface.
struct Components {
    files: HashMap<&'static str, ComponentFile>,
    states: HashMap<String, MapStore>,
}

impl Components {
    fn new(root_state: serde_json::Value, children: &[(&'static str, &str)]) -> Self {
        Self {
            files: children
                .iter()
                .map(|(alias, source)| {
                    (*alias, mesh_core_component::parse_component(source).unwrap())
                })
                .collect(),
            states: HashMap::from([("root".to_string(), store(root_state))]),
        }
    }

    fn render(&self, source: &str) -> WidgetNode {
        let root = mesh_core_component::parse_component(source).unwrap();
        build_embedded_widget_tree_from_component(
            &root,
            &test_manifest(),
            &mesh_core_theme::default_theme(),
            200.0,
            100.0,
            Some(self),
            "root",
            Some(&self.states["root"]),
            &[],
        )
    }
}

fn store(value: serde_json::Value) -> MapStore {
    MapStore(
        value
            .as_object()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect(),
    )
}

impl FrontendCompositionResolver for Components {
    fn bind_handler_expression(
        &self,
        instance_key: &str,
        _expression: &mesh_core_expression::CompiledExpression,
        _locals: &serde_json::Map<String, serde_json::Value>,
        source: &str,
        _call_binding: bool,
    ) -> Option<mesh_core_elements::HandlerTarget> {
        Some(mesh_core_elements::HandlerTarget::Function {
            instance_key: Some(instance_key.into()),
            source: source.into(),
            callback: mesh_core_elements::CallbackHandle::new(1, std::sync::Arc::new(())),
        })
    }

    fn evaluate_template_expression(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<TemplateExpressionResult> {
        let empty = MapStore(HashMap::new());
        let state = self.states.get(instance_key).unwrap_or(&empty);
        let slots = state.0.get("slots").cloned();
        let mut locals = locals.clone();
        // The host seeds `slots` on every instance; an unfilled instance
        // reads an empty table instead of an undefined global.
        locals
            .entry("slots")
            .or_insert_with(|| slots.unwrap_or_else(|| serde_json::json!({})));
        LuauExpressions(state).evaluate_template_expression(instance_key, expression, &locals)
    }

    fn render_import(
        &self,
        host: &Manifest,
        host_instance_key: &str,
        _owner_source_path: Option<&std::path::Path>,
        alias: &str,
        _source_ordinal: usize,
        _duplicate_ordinal: Option<usize>,
        _repeated_by_loop: bool,
        loop_identity: Option<&str>,
        props: &ComponentCompositionProps,
        _prop_handler_calls: &BTreeMap<String, EventHandlerCall>,
        projection: Option<&dyn crate::ProjectedContent>,
        container_width: f32,
        container_height: f32,
    ) -> Option<WidgetNode> {
        let file = self.files.get(alias)?;
        let instance_key = format!(
            "{host_instance_key}/{alias}{}",
            loop_identity.map(|key| format!("@{key}")).unwrap_or_default()
        );
        let mut state: HashMap<String, serde_json::Value> = props
            .values
            .iter()
            .map(|(key, value)| (key.to_string(), serde_json::Value::String(value.clone())))
            .collect();
        state.insert(
            "slots".into(),
            props
                .slots
                .iter()
                .map(|slot| (slot.to_string(), serde_json::Value::Bool(true)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
        );
        // A resolver cannot keep a per-call store alive behind `&self`, so
        // each child evaluates against a resolver scoped to its own state.
        let scoped = Components {
            files: self
                .files
                .iter()
                .map(|(alias, file)| (*alias, file.clone()))
                .collect(),
            states: HashMap::from([(instance_key.clone(), MapStore(state))]),
        };
        let child_state = &scoped.states[&instance_key];
        let resolver = Scoped {
            child: &scoped,
            parent: self,
            child_key: &instance_key,
        };
        Some(
            build_embedded_widget_tree_from_component_with_prepared_styles_and_owner(
                file,
                host,
                &mesh_core_theme::default_theme(),
                container_width,
                container_height,
                Some(&resolver),
                &instance_key,
                Some(child_state),
                &PreparedComponentStyleRules::new(file, &[]),
                std::path::Path::new("child.mesh"),
                projection,
            ),
        )
    }
}

/// Routes expression evaluation by instance key: the child's own key reads
/// the child's state, every other key belongs to an enclosing component.
struct Scoped<'a> {
    child: &'a Components,
    parent: &'a dyn FrontendCompositionResolver,
    child_key: &'a str,
}

impl FrontendCompositionResolver for Scoped<'_> {
    fn evaluate_template_expression(
        &self,
        instance_key: &str,
        expression: &mesh_core_expression::CompiledExpression,
        locals: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<TemplateExpressionResult> {
        if instance_key == self.child_key {
            self.child
                .evaluate_template_expression(instance_key, expression, locals)
        } else {
            self.parent
                .evaluate_template_expression(instance_key, expression, locals)
        }
    }

    fn render_import(
        &self,
        host: &Manifest,
        host_instance_key: &str,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
        source_ordinal: usize,
        duplicate_ordinal: Option<usize>,
        repeated_by_loop: bool,
        loop_identity: Option<&str>,
        props: &ComponentCompositionProps,
        prop_handler_calls: &BTreeMap<String, EventHandlerCall>,
        projection: Option<&dyn crate::ProjectedContent>,
        container_width: f32,
        container_height: f32,
    ) -> Option<WidgetNode> {
        let target: &dyn FrontendCompositionResolver = if host_instance_key == self.child_key {
            self.child
        } else {
            self.parent
        };
        target.render_import(
            host,
            host_instance_key,
            owner_source_path,
            alias,
            source_ordinal,
            duplicate_ordinal,
            repeated_by_loop,
            loop_identity,
            props,
            prop_handler_calls,
            projection,
            container_width,
            container_height,
        )
    }
}

/// The tree as nested `tag.class[text]` lines, skipping the wrapper boxes a
/// component instance adds.
fn outline(node: &WidgetNode) -> String {
    fn visit(node: &WidgetNode, depth: usize, out: &mut String) {
        let mut depth = depth;
        if !node.is_component_wrapper() {
            out.push_str(&"  ".repeat(depth));
            out.push_str(&node.tag);
            if let Some(class) = node.attributes.get(Prop::Class) {
                out.push('.');
                out.push_str(class);
            }
            if let Some(content) = node.attributes.get(Prop::Content) {
                out.push_str(&format!("[{content}]"));
            }
            out.push('\n');
            depth += 1;
        }
        for child in &node.children {
            visit(child, depth, out);
        }
    }
    let mut out = String::new();
    visit(node, 0, &mut out);
    out
}

const CARD: &str = r#"<template>
<column class="card">
  <text>{title}</text>
  <slot />
  {#if slots.actions}<row class="bar"><slot name="actions" /></row>{/if}
  <slot name="detail"><text>no detail</text></slot>
</column>
</template>"#;

#[test]
fn default_and_named_content_lands_in_the_matching_outlets() {
    let components = Components::new(serde_json::json!({ "body": "hello" }), &[("Card", CARD)]);
    let tree = components.render(
        r#"<template>
<Card title="Sound">
  <text>{body}</text>
  <button slot="actions" class="save" />
  <text>tail</text>
</Card>
</template>
<script lang="luau">local Card = require("./card.mesh")
body = ""</script>"#,
    );
    assert_eq!(
        outline(&tree),
        "column.card\n  text[Sound]\n  text[hello]\n  text[tail]\n  row.bar\n    button.save\n  text[no detail]\n"
    );
}

#[test]
fn unfilled_slots_read_false_and_render_fallback() {
    let components = Components::new(serde_json::json!({}), &[("Card", CARD)]);
    let tree = components.render(
        r#"<template><Card title="Bare"><text slot="detail">filled</text></Card></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
    );
    assert_eq!(outline(&tree), "column.card\n  text[Bare]\n  text[filled]\n");

    let tree = components.render(
        r#"<template><Card title="Bare" /></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
    );
    assert_eq!(outline(&tree), "column.card\n  text[Bare]\n  text[no detail]\n");
}

#[test]
fn keyed_loop_in_the_parent_projects_with_its_locals() {
    let components = Components::new(
        serde_json::json!({ "items": [{ "id": "a", "name": "Alpha" }, { "id": "b", "name": "Beta" }] }),
        &[("Card", CARD)],
    );
    let tree = components.render(
        r#"<template>
<Card title="List">
  {#for item in items key={item.id}}<text class="item">{item.name}</text>{/for}
</Card>
</template>
<script lang="luau">local Card = require("./card.mesh")
items = {}</script>"#,
    );
    assert_eq!(
        outline(&tree),
        "column.card\n  text[List]\n  text.item[Alpha]\n  text.item[Beta]\n  text[no detail]\n"
    );

    // A loop of instances gives each one the content of its own iteration.
    let tree = components.render(
        r#"<template>
<column>
  {#for item in items key={item.id}}<Card title="Row"><text>{item.name}</text></Card>{/for}
</column>
</template>
<script lang="luau">local Card = require("./card.mesh")
items = {}</script>"#,
    );
    assert_eq!(
        outline(&tree),
        "column\n  column.card\n    text[Row]\n    text[Alpha]\n    text[no detail]\n  column.card\n    text[Row]\n    text[Beta]\n    text[no detail]\n"
    );
}

#[test]
fn content_is_forwarded_through_nested_components() {
    let components = Components::new(
        serde_json::json!({ "body": "from the top" }),
        &[
            (
                "Outer",
                r#"<template><column class="outer"><Inner><slot /><text slot="side">outer side</text></Inner></column></template>
<script lang="luau">local Inner = require("./inner.mesh")</script>"#,
            ),
            (
                "Inner",
                r#"<template><row class="inner"><slot name="side" /><slot /></row></template>"#,
            ),
        ],
    );
    let tree = components.render(
        r#"<template><Outer><text>{body}</text></Outer></template>
<script lang="luau">local Outer = require("./outer.mesh")
body = ""</script>"#,
    );
    assert_eq!(
        outline(&tree),
        "column.outer\n  row.inner\n    text[outer side]\n    text[from the top]\n"
    );
}

#[test]
fn projected_nodes_keep_the_parent_as_their_binding_and_handler_instance() {
    let components = Components::new(serde_json::json!({ "body": "hello" }), &[("Card", CARD)]);
    let tree = components.render(
        r#"<template><Card title="Sound"><button class="go" label={body} onclick={save} /></Card></template>
<script lang="luau">local Card = require("./card.mesh")
body = ""
function save() end</script>"#,
    );
    fn find<'a>(node: &'a WidgetNode, class: &str) -> Option<&'a WidgetNode> {
        if node.attributes.get(Prop::Class).is_some_and(|value| value == class) {
            return Some(node);
        }
        node.children.iter().find_map(|child| find(child, class))
    }
    let button = find(&tree, "go").unwrap();
    assert_eq!(
        button.event_handlers.get("click").unwrap().instance_key(),
        Some("root")
    );
    assert_eq!(
        button.template_bindings().unwrap().instance_key.as_ref(),
        "root"
    );
}

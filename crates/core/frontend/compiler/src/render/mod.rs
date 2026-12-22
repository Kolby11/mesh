use crate::style::{
    child_style_context, inherit_text_style, inherited_style_mask, slot_style,
    synthetic_wrapper_style,
};
use crate::tags::lower_source_tag;
use crate::{FrontendCompositionResolver, LayeredStore};
use mesh_core_elements::{KeyedTemplateItem, KeyedTemplateList, Prop, TemplateLocals, VirtualRange};
use std::sync::Arc;

use mesh_core_component::template::{Attribute, AttributeValue, ElementNode, ForNode, TemplateNode};
use mesh_core_elements::style::{FlexDirection, FlexWrap, StylePropertyMask};
use mesh_core_elements::{
    ComputedStyle, NodeId, StyleContext, StyleResolver, VariableStore, WidgetNode,
    authored_element_state, normalize_accessibility_before_finalization as normalize_accessibility,
};
use mesh_core_module::Manifest;
use mesh_core_theme::Theme;
use serde_json;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

mod elements;
mod expr_eval;
mod rows;
mod style_context;

#[cfg(test)]
pub(crate) use elements::parse_attributes;
pub(crate) use elements::template_has_dynamic_structure;
pub(crate) use expr_eval::collect_component_tags;
pub(crate) use style_context::BuildStyleContext;
pub use style_context::{
    PreparedComponentStyleRules, declare_instance_css_props, props_settings_schema,
    resolve_css_props,
};

thread_local! {
    static CURRENT_COMPONENT_SOURCE_PATH: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

pub(crate) fn current_component_source_path() -> Option<PathBuf> {
    CURRENT_COMPONENT_SOURCE_PATH.with(|path| path.borrow().clone())
}

pub(crate) struct ComponentSourcePathGuard(Option<PathBuf>);

impl ComponentSourcePathGuard {
    pub(crate) fn enter(path: Option<&Path>) -> Self {
        Self(
            CURRENT_COMPONENT_SOURCE_PATH
                .with(|current| current.replace(path.map(Path::to_path_buf))),
        )
    }
}

impl Drop for ComponentSourcePathGuard {
    fn drop(&mut self) {
        CURRENT_COMPONENT_SOURCE_PATH.with(|current| {
            current.replace(self.0.take());
        });
    }
}

use elements::*;
use expr_eval::*;
use rows::RowReuse;
pub use rows::BuiltRows;
use style_context::*;

/// Build a WidgetNode subtree from a parsed local ComponentFile.
/// This is a public helper so other crates (core) can render local
/// component templates without duplicating the template->widget logic.
///
/// `host_rules` are the parent module's CSS rules. They are merged before the
/// component's own rules so that parent-defined classes (e.g. `.battery-widget`)
pub fn build_widget_tree_from_component(
    component: &mesh_core_component::ComponentFile,
    host_manifest: &Manifest,
    theme: &Theme,
    container_width: f32,
    container_height: f32,
    composition: Option<&dyn FrontendCompositionResolver>,
    instance_key: &str,
    state: Option<&dyn VariableStore>,
    host_rules: &[mesh_core_component::style::StyleRule],
) -> WidgetNode {
    build_widget_tree_from_component_inner(
        component,
        host_manifest,
        theme,
        container_width,
        container_height,
        composition,
        instance_key,
        state,
        host_rules,
        None,
        false,
        None,        None,
    )
}

/// Build a local component subtree for insertion into a composed surface.
///
/// Unlike the generic helper, event handlers are namespaced as they are
/// created so the shell does not need a second recursive tree pass.
pub fn build_embedded_widget_tree_from_component(
    component: &mesh_core_component::ComponentFile,
    host_manifest: &Manifest,
    theme: &Theme,
    container_width: f32,
    container_height: f32,
    composition: Option<&dyn FrontendCompositionResolver>,
    instance_key: &str,
    state: Option<&dyn VariableStore>,
    host_rules: &[mesh_core_component::style::StyleRule],
) -> WidgetNode {
    build_widget_tree_from_component_inner(
        component,
        host_manifest,
        theme,
        container_width,
        container_height,
        composition,
        instance_key,
        state,
        host_rules,
        None,
        true,
        None,        None,
    )
}

/// Build an embedded component using an already merged and indexed host/local
/// style-rule set.
#[allow(clippy::too_many_arguments)]
pub fn build_embedded_widget_tree_from_component_with_prepared_styles(
    component: &mesh_core_component::ComponentFile,
    host_manifest: &Manifest,
    theme: &Theme,
    container_width: f32,
    container_height: f32,
    composition: Option<&dyn FrontendCompositionResolver>,
    instance_key: &str,
    state: Option<&dyn VariableStore>,
    prepared_styles: &PreparedComponentStyleRules,
) -> WidgetNode {
    build_widget_tree_from_component_inner(
        component,
        host_manifest,
        theme,
        container_width,
        container_height,
        composition,
        instance_key,
        state,
        &[],
        Some(prepared_styles),
        true,
        None,        None,
    )
}

/// Build a local component while retaining its canonical source identity for
/// recursive owner-scoped import resolution.
#[allow(clippy::too_many_arguments)]
pub fn build_embedded_widget_tree_from_component_with_prepared_styles_and_owner(
    component: &mesh_core_component::ComponentFile,
    host_manifest: &Manifest,
    theme: &Theme,
    container_width: f32,
    container_height: f32,
    composition: Option<&dyn FrontendCompositionResolver>,
    instance_key: &str,
    state: Option<&dyn VariableStore>,
    prepared_styles: &PreparedComponentStyleRules,
    owner_source_path: &Path,
    projection: Option<&dyn crate::ProjectedContent>,
) -> WidgetNode {
    build_widget_tree_from_component_inner(
        component,
        host_manifest,
        theme,
        container_width,
        container_height,
        composition,
        instance_key,
        state,
        &[],
        Some(prepared_styles),
        true,
        Some(owner_source_path),
        projection,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_widget_tree_from_component_inner(
    component: &mesh_core_component::ComponentFile,
    host_manifest: &Manifest,
    theme: &Theme,
    container_width: f32,
    container_height: f32,
    composition: Option<&dyn FrontendCompositionResolver>,
    instance_key: &str,
    state: Option<&dyn VariableStore>,
    host_rules: &[mesh_core_component::style::StyleRule],
    prepared_styles: Option<&PreparedComponentStyleRules>,
    namespace_handlers: bool,
    owner_source_path: Option<&Path>,
    projection: Option<&dyn crate::ProjectedContent>,
) -> WidgetNode {
    let _source_path_guard = ComponentSourcePathGuard::enter(owner_source_path);
    let css_props = resolve_css_props(component.props.as_ref(), state);
    let resolver = StyleResolver::new(theme).with_props(css_props.clone());
    let component_rules = component
        .style
        .as_ref()
        .map(|style| style.rules.as_slice())
        .unwrap_or(&[]);
    let merged: Vec<mesh_core_component::style::StyleRule>;
    let rules: &[mesh_core_component::style::StyleRule] = if host_rules.is_empty() {
        component_rules
    } else if component_rules.is_empty() {
        host_rules
    } else {
        merged = host_rules
            .iter()
            .chain(component_rules.iter())
            .cloned()
            .collect();
        &merged
    };

    if let Some(template) = &component.template {
        let child_context = StyleContext {
            container_width,
            container_height,
        };
        let build_style = match prepared_styles {
            Some(prepared) => BuildStyleContext::from_prepared(prepared, &resolver),
            None => BuildStyleContext::new(rules, &resolver),
        }
        .with_handler_namespacing(namespace_handlers)
        .with_projection(projection);
        let mut children = Vec::with_capacity(fixed_child_count(&template.root));
        append_template_children(&mut children, &template.root, |output, _, node| {
            append_widget_nodes(
                output,
                node,
                host_manifest,
                &build_style,
                None,
                child_context,
                state,
                instance_key,
                composition,
                None,
            );
        });
        for child in &mut children {
            unwrap_root_popover(child);
        }
        let mut container = WidgetNode::new("box");
        container.mark_component_wrapper();
        attach_module_id(&mut container, &host_manifest.package.id);
        style_context::declare_instance_css_props(&mut container, &css_props);
        container.children = children.into();
        normalize_accessibility(&mut container);
        container
    } else {
        let mut container = WidgetNode::new("box");
        container.mark_component_wrapper();
        attach_module_id(&mut container, &host_manifest.package.id);
        normalize_accessibility(&mut container);
        container
    }
}

pub(crate) fn build_widget_node(
    node: &TemplateNode,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    container_context: StyleContext,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
) -> WidgetNode {
    build_widget_node_inner(
        node,
        manifest,
        build_style,
        parent_style,
        container_context,
        state,
        instance_key,
        composition,
        None,
    )
}

// A conditional inside a loop can emit nothing for every item. Reserve
// only guaranteed children so an empty result retains no per-item storage.
pub(crate) fn fixed_child_count(nodes: &[TemplateNode]) -> usize {
    fn unconditional(node: &TemplateNode) -> bool {
        match node {
            TemplateNode::If(_) | TemplateNode::For(_) => false,
            TemplateNode::Slot(slot) => !slot.customizable && slot.extension_point.is_some(),
            _ => true,
        }
    }

    // Only inspect direct children so nested conditions are never scanned recursively.
    nodes
        .iter()
        .filter(|node| match node {
            TemplateNode::If(branch) => {
                branch.then_children.iter().any(unconditional)
                    && branch.else_children.iter().any(unconditional)
            }
            _ => unconditional(node),
        })
        .count()
}

/// Gives every node in `nodes` that has no identity one derived from where it
/// was authored, so a conditional block that changes how many siblings it
/// emits does not renumber the nodes after it.
fn assign_missing_identities(nodes: &mut [WidgetNode], identity: impl Fn(usize) -> String) {
    for (ordinal, node) in nodes.iter_mut().enumerate() {
        if node.loop_identity().is_none() {
            node.set_loop_identity(identity(ordinal));
        }
    }
}

/// Appends `template_children` to `output`. When one of them is an `{#if}`, the
/// rest are tagged with their authored position: node keys are otherwise
/// positional, and an `{#if}` that switches branch would move every later
/// sibling (an `<input>` after it) onto a different key and drop its focus.
pub(crate) fn append_template_children(
    output: &mut Vec<WidgetNode>,
    template_children: &[TemplateNode],
    mut append: impl FnMut(&mut Vec<WidgetNode>, usize, &TemplateNode),
) {
    let has_conditional = template_children
        .iter()
        .any(|child| matches!(child, TemplateNode::If(_)));
    for (index, child) in template_children.iter().enumerate() {
        let start = output.len();
        append(output, index, child);
        if has_conditional {
            assign_missing_identities(&mut output[start..], |ordinal| {
                format!("@child{index}/{ordinal}")
            });
        }
    }
}

/// Build a template node as zero or more layout children. Control-flow nodes
/// are fragments: their active children join the surrounding parent instead of
/// introducing an author-invisible flex container.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_widget_nodes(
    output: &mut Vec<WidgetNode>,
    node: &TemplateNode,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    container_context: StyleContext,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    selective: Option<(&WidgetNode, &HashSet<NodeId>)>,
) {
    match node {
        TemplateNode::If(if_node) => {
            let show_then = state.is_none_or(|store| {
                !matches!(
                    evaluate_template_expression(
                        &if_node.condition,
                        Some(store),
                        instance_key,
                        composition,
                    ),
                    serde_json::Value::Null | serde_json::Value::Bool(false)
                )
            });
            let children = if show_then {
                &if_node.then_children
            } else {
                &if_node.else_children
            };
            let start = output.len();
            for child in children {
                append_widget_nodes(
                    output,
                    child,
                    manifest,
                    build_style,
                    parent_style,
                    container_context,
                    state,
                    instance_key,
                    composition,
                    None,
                );
            }
            let branch = if show_then { "then" } else { "else" };
            assign_missing_identities(&mut output[start..], |ordinal| {
                format!("@if{}:{branch}/{ordinal}", if_node.span.start)
            });
        }
        TemplateNode::For(for_node) => {
            let Some(store) = state else { return };
            let iterations = store
                .keyed_template_item()
                .and_then(|item| item.inner_iterations);
            let record = |items: &[serde_json::Value]| {
                if let Some(iterations) = &iterations {
                    iterations
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(items.into());
                }
            };
            let mut append = |items: &[serde_json::Value]| {
                record(items);
                append_for_children(
                    output,
                    items,
                    for_node,
                    manifest,
                    build_style,
                    parent_style,
                    container_context,
                    store,
                    instance_key,
                    composition,
                );
            };
            if let Some(composition) = composition {
                let iterable = evaluate_template_iterable(
                    &for_node.iterable,
                    store,
                    instance_key,
                    composition,
                );
                if let Some(serde_json::Value::Array(items)) = iterable.as_deref() {
                    append(items);
                } else {
                    record(&[]);
                }
            } else if let Some(serde_json::Value::Array(items)) = store.get_ref(&for_node.iterable) {
                append(items);
            } else if let Some(serde_json::Value::Array(items)) = store.get(&for_node.iterable) {
                append(&items);
            } else {
                record(&[]);
            }
        }
        TemplateNode::Slot(slot) if slot.customizable => {
            let Some(composition) = composition else {
                return;
            };
            let mut children = composition.render_slot(
                manifest,
                instance_key,
                slot.extension_point.as_deref(),
                slot.name.as_deref(),
                true,
                container_context.container_width,
                container_context.container_height,
            );
            if let Some(max) = slot
                .extension_point
                .as_ref()
                .and_then(|point| manifest.hosted_extension_points.get(point))
                .and_then(|hosted| hosted.max)
            {
                children.truncate(max as usize);
            }
            output.extend(children);
        }
        TemplateNode::Slot(slot) if slot.extension_point.is_none() => {
            let name = slot
                .name
                .as_deref()
                .unwrap_or(mesh_core_component::template::DEFAULT_SLOT);
            let projected = build_style.projection.is_some_and(|projection| {
                projection.render_slot(name, parent_style, container_context, output)
            });
            if !projected {
                for child in &slot.children {
                    append_widget_nodes(
                        output,
                        child,
                        manifest,
                        build_style,
                        parent_style,
                        container_context,
                        state,
                        instance_key,
                        composition,
                        None,
                    );
                }
            }
        }
        _ => output.push(build_widget_node_inner(
            node,
            manifest,
            build_style,
            parent_style,
            container_context,
            state,
            instance_key,
            composition,
            selective,
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_widget_node_inner(
    node: &TemplateNode,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    container_context: StyleContext,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    selective: Option<(&WidgetNode, &HashSet<NodeId>)>,
) -> WidgetNode {
    if let Some((previous, rebuild_node_ids)) = selective
        && !rebuild_node_ids.contains(&previous.id)
        && template_subtree_is_native(node)
    {
        return previous.clone();
    }
    match node {
        TemplateNode::Element(element) => build_element_node(
            element,
            manifest,
            build_style,
            parent_style,
            container_context,
            state,
            instance_key,
            composition,
            selective,
        ),
        TemplateNode::Component(component) => build_component_ref(
            component,
            manifest,
            build_style,
            parent_style,
            container_context,
            state,
            instance_key,
            composition,
        ),
        TemplateNode::Text(text) => {
            let mut node = WidgetNode::new("text");
            attach_module_id(&mut node, &manifest.package.id);
            node.attributes.insert(Prop::Content, text.content.clone());
            node.computed_style = build_style
                .resolver
                .resolve_node_style_for_module_indexed_with_parent_style(
                    build_style.rules,
                    build_style.index.as_ref(),
                    "text",
                    &[],
                    None,
                    container_context,
                    Default::default(),
                    Some(&manifest.package.id),
                    parent_style,
                );
            if let Some(parent_style) = parent_style {
                let explicit = node.computed_style.explicit_properties;
                inherit_text_style(&mut node.computed_style, parent_style, explicit);
            }
            node
        }
        TemplateNode::Expr(expr) => {
            let mut node = WidgetNode::new("text");
            attach_module_id(&mut node, &manifest.package.id);
            if let Some(state) = state
                && (!state.in_loop() || state.loop_identity().is_some())
            {
                node.set_template_bindings(std::sync::Arc::new(
                    mesh_core_elements::TemplateBindings {
                        instance_key: instance_key.into(),
                        keyed_item: state.keyed_template_item(),
                        locals: state.template_locals().cloned(),
                        attributes: Vec::new(),
                        inline_content: Some(vec![TemplateNode::Expr(expr.clone())].into()),
                        handlers: Vec::new(),
                    },
                ));
            }
            let tracking_store: Option<TrackingVariableStore> =
                state.map(TrackingVariableStore::new);
            let effective = tracking_store.as_ref().map(|t| t as &dyn VariableStore);
            let content = effective
                .or(state)
                .map(|store| {
                    template_value_to_string(evaluate_template_expression(
                        &expr.expression,
                        Some(store),
                        instance_key,
                        composition,
                    ))
                })
                .unwrap_or_else(|| format!("{{ {} }}", expr.expression));
            node.attributes.insert(Prop::Content, content);
            node.service_field_reads = tracking_store.map(|t| t.into_reads()).unwrap_or_default();
            node.computed_style = build_style
                .resolver
                .resolve_node_style_for_module_indexed_with_parent_style(
                    build_style.rules,
                    build_style.index.as_ref(),
                    "text",
                    &[],
                    None,
                    container_context,
                    Default::default(),
                    Some(&manifest.package.id),
                    parent_style,
                );
            if let Some(parent_style) = parent_style {
                let explicit = node.computed_style.explicit_properties;
                inherit_text_style(&mut node.computed_style, parent_style, explicit);
            }
            node
        }
        TemplateNode::If(if_node) => {
            let show_then = match state {
                Some(store) => !matches!(
                    evaluate_template_expression(
                        &if_node.condition,
                        Some(store),
                        instance_key,
                        composition,
                    ),
                    serde_json::Value::Null | serde_json::Value::Bool(false)
                ),
                None => true,
            };
            let active_children = if show_then {
                &if_node.then_children
            } else {
                &if_node.else_children
            };
            let mut node = WidgetNode::new("column");
            attach_module_id(&mut node, &manifest.package.id);
            node.computed_style = synthetic_wrapper_style();
            let child_context = child_style_context(&node.computed_style, container_context);
            node.children = active_children
                .iter()
                .map(|child| {
                    build_widget_node(
                        child,
                        manifest,
                        build_style,
                        Some(&node.computed_style),
                        child_context,
                        state,
                        instance_key,
                        composition,
                    )
                })
                .collect();
            if let Some(parent_style) = parent_style {
                inherit_text_style(
                    &mut node.computed_style,
                    parent_style,
                    StylePropertyMask::default(),
                );
            }
            node
        }
        fragment @ (TemplateNode::For(_)
        | TemplateNode::Slot(mesh_core_component::template::SlotNode {
            extension_point: None,
            ..
        })) => {
            let mut node = WidgetNode::new("column");
            attach_module_id(&mut node, &manifest.package.id);
            node.computed_style = synthetic_wrapper_style();
            let child_context = child_style_context(&node.computed_style, container_context);

            append_widget_nodes(
                &mut node.children,
                fragment,
                manifest,
                build_style,
                Some(&node.computed_style),
                child_context,
                state,
                instance_key,
                composition,
                None,
            );

            if let Some(parent_style) = parent_style {
                inherit_text_style(
                    &mut node.computed_style,
                    parent_style,
                    StylePropertyMask::default(),
                );
            }
            node
        }
        TemplateNode::Slot(slot) => {
            let hosted = slot
                .extension_point
                .as_ref()
                .and_then(|point| manifest.hosted_extension_points.get(point));
            let layout = hosted
                .and_then(|hosted| hosted.layout.as_deref())
                .unwrap_or("row");
            let tag = match layout {
                "column" => "column",
                "stack" => "box",
                _ => "row",
            };

            let mut node = WidgetNode::new(tag);
            attach_module_id(&mut node, &manifest.package.id);
            node.attributes.insert(
                Prop::Slot,
                slot.extension_point
                    .clone()
                    .unwrap_or_else(|| "default".into()),
            );
            node.computed_style = slot_style(tag);
            let child_context = child_style_context(&node.computed_style, container_context);
            if let Some(composition) = composition {
                let mut children = composition.render_slot(
                    manifest,
                    instance_key,
                    slot.extension_point.as_deref(),
                    slot.name.as_deref(),
                    slot.customizable,
                    child_context.container_width,
                    child_context.container_height,
                );
                if let Some(max) = hosted.and_then(|hosted| hosted.max) {
                    children.truncate(max as usize);
                }
                node.children = children.into();
            }
            if let Some(parent_style) = parent_style {
                inherit_text_style(
                    &mut node.computed_style,
                    parent_style,
                    StylePropertyMask::default(),
                );
            }
            node
        }
    }
}

fn append_for_children(
    children: &mut Vec<WidgetNode>,
    items: &[serde_json::Value],
    for_node: &ForNode,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    child_context: StyleContext,
    store: &dyn VariableStore,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
) {
    let total = items.len();
    // In a wrapping row the window covers whole lines: each spacer is a line of
    // its own, and its height comes from the host because only layout knows how
    // many items share a line.
    let grid = parent_style.is_some_and(|style| {
        style.direction == FlexDirection::Row && style.flex_wrap != FlexWrap::NoWrap
    });
    let windowing = virtual_windowing(for_node, store, instance_key, total, grid);
    let (first, last) = windowing.map_or((0, total), |windowing| windowing.range);
    let spacers = usize::from(first > 0) + usize::from(last < total);
    let fixed = fixed_child_count(&for_node.children);
    children.reserve((last - first).saturating_mul(fixed).saturating_add(spacers));
    let mut seen_keyed_identities = HashSet::new();
    // Keyed patches assume a fixed item shape; a window moves with the scroll.
    let patchable =
        !store.in_loop() && windowing.is_none() && crate::patchable_keyed_loop(for_node);
    let list_id = windowing.map(|_| virtual_list_id(for_node, instance_key));
    let spacer_axis = parent_style.map_or(FlexDirection::Column, |style| style.direction);
    let main_axis_gap = parent_style.map_or(0.0, ComputedStyle::main_axis_gap);
    let line_gap = parent_style.map_or(0.0, |style| style.row_gap.unwrap_or(style.gap));
    let spacer = |skipped: usize, leading: bool| {
        let windowing = windowing.expect("spacers exist only for windowed loops");
        // Layout adds one `gap` between the spacer and its neighbouring item
        // that the skipped items would not have had after their last one.
        let skipped_extent = match windowing.spacers {
            Some((lead, trail)) => {
                if leading {
                    lead
                } else {
                    trail
                }
            }
            None if grid => {
                // The window starts and ends on line boundaries, except that
                // the last line may be partly filled.
                let columns = windowing.columns.max(1);
                let lines = if leading {
                    first / columns
                } else {
                    total.div_ceil(columns) - last.div_ceil(columns)
                };
                if windowing.extent > 0.0 && lines > 0 {
                    lines as f32 * (windowing.extent + line_gap) - line_gap
                } else {
                    0.0
                }
            }
            None => (skipped as f32 * (windowing.extent + main_axis_gap) - main_axis_gap).max(0.0),
        };
        virtual_spacer(
            skipped_extent,
            if grid { SpacerShape::Line } else { SpacerShape::Axis(spacer_axis) },
            &format!(
                "{} {first} {last} {total} {} {} {} {}",
                list_id.as_deref().unwrap_or_default(),
                windowing.extent,
                windowing.overscan,
                u8::from(windowing.auto),
                windowing.columns,
            ),
            format!("{}:spacer:{leading}", list_id.as_deref().unwrap_or_default()),
            manifest,
            build_style,
            parent_style,
            child_context,
        )
    };
    if first > 0 {
        children.push(spacer(first, true));
    }
    let keyed_list = patchable.then(|| {
        let mut valid_keys = true;
        let mut keys = Vec::with_capacity(total);
        let mut unique = HashSet::with_capacity(total);
        for item in items {
            let item_store = LayeredStore {
                base: store,
                item_name: &for_node.item_name,
                item_value: item,
                locals: Default::default(),
                loop_identity: None,
                keyed_item: None,
                origin: None,
            };
            let value = evaluate_template_expression(
                for_node.key.as_deref().unwrap(),
                Some(&item_store),
                instance_key,
                composition,
            );
            valid_keys &= matches!(
                value,
                serde_json::Value::String(_) | serde_json::Value::Number(_)
            ) && unique.insert(value.to_string());
            keys.push(value);
        }
        Arc::new(KeyedTemplateList {
            source: for_node.iterable.trim().to_owned(),
            item_name: for_node.item_name.clone(),
            key: for_node.key.clone().unwrap(),
            keys: keys.into(),
            valid_keys,
            nested: crate::keyed_loop_has_nested_loops(for_node),
            inner_loops: crate::nested_keyed_loops(for_node),
            key_path: mesh_core_expression::compile_expression(for_node.key.as_deref().unwrap())
                .ok()
                .and_then(|expression| {
                    expression
                        .reference_path()
                        .filter(|path| path.first() == Some(&for_node.item_name))
                        .map(|path| Arc::from(&path[1..]))
                }),
        })
    });
    let mut reuse = RowReuse::begin(
        for_node,
        build_style,
        parent_style,
        child_context,
        store,
        instance_key,
        composition,
    );
    for (item_ordinal, item_val) in items.iter().enumerate().skip(first).take(last - first) {
        append_for_item(
            children,
            for_node,
            item_ordinal,
            item_val,
            keyed_list.as_ref(),
            windowing.map(|_| total),
            &mut seen_keyed_identities,
            reuse.as_mut(),
            manifest,
            build_style,
            parent_style,
            child_context,
            store,
            instance_key,
            composition,
        );
    }
    if let Some(reuse) = reuse {
        reuse.finish();
    }
    if last < total {
        children.push(spacer(total - last, false));
    }
}

/// Build one iteration of `for_node`. `keyed_list` is set when the loop itself
/// is patchable, and `windowed_total` holds the list's length when only a
/// window of it is built.
#[allow(clippy::too_many_arguments)]
fn append_for_item(
    children: &mut Vec<WidgetNode>,
    for_node: &ForNode,
    item_ordinal: usize,
    item_val: &serde_json::Value,
    keyed_list: Option<&Arc<KeyedTemplateList>>,
    windowed_total: Option<usize>,
    seen_keyed_identities: &mut HashSet<String>,
    mut reuse: Option<&mut RowReuse<'_>>,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    child_context: StyleContext,
    store: &dyn VariableStore,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
) {
    let mut item_store = LayeredStore {
        base: store,
        item_name: &for_node.item_name,
        item_value: item_val,
        locals: Default::default(),
        loop_identity: store.loop_identity().map(str::to_owned),
        // A nested loop's nodes belong to the enclosing keyed item, so a
        // patch of that item reaches them too.
        keyed_item: match keyed_list {
            Some(list) => Some(KeyedTemplateItem {
                list: Arc::clone(list),
                index: item_ordinal,
                inner_iterations: list
                    .state_reading_loops()
                    .next()
                    .is_some()
                    .then(Default::default),
            }),
            None => store.keyed_template_item(),
        },
        origin: Some(mesh_core_elements::LoopOrigin {
            loop_start: for_node.span.start,
            ordinal: item_ordinal,
        }),
    };
    item_store.loop_identity = for_node
        .key
        .as_ref()
        .map(|key| {
            let evaluated;
            let key_value = if let Some(list) = keyed_list {
                &list.keys[item_ordinal]
            } else {
                evaluated =
                    evaluate_template_expression(key, Some(&item_store), instance_key, composition);
                &evaluated
            };
            let key = serde_json::to_string(key_value).unwrap_or_else(|_| item_ordinal.to_string());
            match store.loop_identity() {
                Some(parent) => format!("{parent}/{key}"),
                None => key,
            }
        })
        // A window moves, so an unkeyed item is identified by its ordinal
        // rather than by its position among the built siblings.
        .or_else(|| windowed_total.map(|_| format!("@{item_ordinal}")))
        .or_else(|| store.loop_identity().map(str::to_owned));
    let kept = reuse.as_mut().and_then(|reuse| {
        reuse.row(
            item_store.loop_identity()?,
            item_val,
            item_ordinal,
            &item_store,
        )
    });
    let body = kept.unwrap_or_else(|| {
        mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::RowBuild);
        let row_store = TrackingVariableStore::new(&item_store);
        let body: Vec<_> = for_node
            .children
            .iter()
            .map(|child| {
                let mut nodes = Vec::new();
                append_widget_nodes(
                    &mut nodes,
                    child,
                    manifest,
                    build_style,
                    parent_style,
                    child_context,
                    Some(&row_store as &dyn VariableStore),
                    instance_key,
                    composition,
                    None,
                );
                nodes
            })
            .collect();
        if let Some(reuse) = reuse
            && let Some(key) = item_store.loop_identity()
            && row_store.into_reads().is_empty()
        {
            reuse.keep(key, item_val, item_ordinal, &body);
        }
        body
    });
    for (child_index, nodes) in body.into_iter().enumerate() {
        let start = children.len();
        children.extend(nodes);
        for (fragment_index, child) in children[start..].iter_mut().enumerate() {
            if let Some(total) = windowed_total {
                // The set is larger than what is built; tell assistive
                // technology where this item sits in all of it.
                child
                    .attributes
                    .insert(Prop::AriaPosinset, (item_ordinal + 1).to_string());
                child
                    .attributes
                    .insert(Prop::AriaSetsize, total.to_string());
            }
            if let Some(identity) = item_store.loop_identity() {
                // Sibling loops under one parent may yield equal keys; the
                // block's source offset keeps their node identities apart.
                let identity = format!(
                    "{}:{identity}/{child_index}/{fragment_index}",
                    for_node.span.start
                );
                if seen_keyed_identities.insert(identity.clone()) {
                    child.set_loop_identity(identity);
                } else {
                    tracing::warn!(key = %for_node.key.as_deref().unwrap_or_default(), identity, "duplicate keyed loop value; retaining positional identity for this occurrence");
                    if child.loop_identity().is_some() {
                        child.set_loop_identity(format!("{identity}#{item_ordinal}"));
                    }
                }
            } else if let Some(existing) = child.loop_identity() {
                // Identities from a block inside the body are the same for
                // every iteration; the ordinal keeps them apart.
                let unique = format!("{existing}#{item_ordinal}");
                child.set_loop_identity(unique);
            }
        }
    }
}

/// The `{#for}` block starting at source offset `loop_start`, with the number
/// of sibling nodes each of its items builds, when every item builds the same
/// number and holds no popover. Such an item can be replaced on its own.
fn replaceable_keyed_loop(
    component: &mesh_core_component::ComponentFile,
    loop_start: usize,
) -> Option<(&ForNode, usize)> {
    fn find(nodes: &[TemplateNode], loop_start: usize) -> Option<&ForNode> {
        nodes.iter().find_map(|node| match node {
            TemplateNode::For(for_node) if for_node.span.start == loop_start => Some(for_node),
            TemplateNode::For(for_node) => find(&for_node.children, loop_start),
            TemplateNode::Element(element) => find(&element.children, loop_start),
            TemplateNode::Component(component) => find(&component.children, loop_start),
            TemplateNode::If(branch) => find(&branch.then_children, loop_start)
                .or_else(|| find(&branch.else_children, loop_start)),
            TemplateNode::Slot(slot) => find(&slot.children, loop_start),
            TemplateNode::Text(_) | TemplateNode::Expr(_) => None,
        })
    }
    fn has_popover(nodes: &[TemplateNode]) -> bool {
        nodes.iter().any(|node| match node {
            TemplateNode::Element(element) => {
                element.tag == "popover" || has_popover(&element.children)
            }
            TemplateNode::For(for_node) => has_popover(&for_node.children),
            _ => false,
        })
    }
    let for_node = find(&component.template.as_ref()?.root, loop_start)?;
    let fixed = crate::patchable_keyed_loop(for_node)
        && for_node
            .children
            .iter()
            .all(|node| matches!(node, TemplateNode::Element(_) | TemplateNode::Expr(_)));
    (fixed && !has_popover(&for_node.children)).then_some((for_node, for_node.children.len()))
}

/// How many sibling nodes an item of the keyed loop at `loop_start` builds,
/// when [`build_keyed_template_item`] can replace one.
pub fn replaceable_keyed_item_len(
    component: &mesh_core_component::ComponentFile,
    loop_start: usize,
) -> Option<usize> {
    replaceable_keyed_loop(component, loop_start).map(|(_, len)| len)
}

/// Build item `index` of the keyed loop at `loop_start` as a build of the
/// whole template would, for a host that restyles and lays out the result.
/// The nodes keep `list`, so they patch together with their siblings.
#[allow(clippy::too_many_arguments)]
pub fn build_keyed_template_item(
    component: &mesh_core_component::ComponentFile,
    manifest: &Manifest,
    theme: &Theme,
    container: (f32, f32),
    list: &Arc<KeyedTemplateList>,
    loop_start: usize,
    index: usize,
    item: &serde_json::Value,
    state: &dyn VariableStore,
    instance_key: &str,
    composition: &dyn FrontendCompositionResolver,
    namespace_handlers: bool,
) -> Option<Vec<WidgetNode>> {
    let (for_node, len) = replaceable_keyed_loop(component, loop_start)?;
    let resolver = StyleResolver::new(theme)
        .with_props(resolve_css_props(component.props.as_ref(), Some(state)));
    let rules = component
        .style
        .as_ref()
        .map_or(&[][..], |style| style.rules.as_slice());
    let build_style =
        BuildStyleContext::new(rules, &resolver).with_handler_namespacing(namespace_handlers);
    let mut nodes = Vec::with_capacity(len);
    append_for_item(
        &mut nodes,
        for_node,
        index,
        item,
        Some(list),
        None,
        &mut HashSet::new(),
        None,
        manifest,
        &build_style,
        None,
        StyleContext {
            container_width: container.0,
            container_height: container.1,
        },
        state,
        instance_key,
        Some(composition),
    );
    (nodes.len() == len).then_some(nodes)
}

/// Items built before any host measurement exists, so the first frame has
/// content to lay out and measure.
const INITIAL_VIRTUAL_ITEMS: usize = 24;

/// The most items built before measurement, however large the surface.
const MAX_INITIAL_VIRTUAL_ITEMS: usize = 240;

/// Smallest item assumed when sizing the first build to the surface, in px.
const MIN_ASSUMED_ITEM_EXTENT: f32 = 16.0;

/// Cover the surface using the declared size when known, with a minimum
/// initial batch for hosts without a viewport hint.
fn initial_virtual_items(viewport_hint: Option<f32>, item_extent: f32) -> usize {
    let covering = viewport_hint
        .filter(|hint| hint.is_finite() && *hint > 0.0)
        .map_or(0, |hint| {
            (hint / item_extent.max(MIN_ASSUMED_ITEM_EXTENT)).ceil() as usize
        });
    covering.clamp(INITIAL_VIRTUAL_ITEMS, MAX_INITIAL_VIRTUAL_ITEMS)
}

#[test]
fn initial_window_uses_declared_extent_and_bounds_unknown_sizes() {
    assert_eq!(initial_virtual_items(Some(1920.0), 60.0), 32);
    assert_eq!(initial_virtual_items(Some(1920.0), 0.0), 120);
    assert_eq!(initial_virtual_items(None, 60.0), INITIAL_VIRTUAL_ITEMS);
    assert_eq!(initial_virtual_items(Some(8192.0), 0.0), MAX_INITIAL_VIRTUAL_ITEMS);
}

/// Unannotated `{#for}` lists at least this long are windowed automatically
/// when a host drives windows and their items prove to be uniform.
const AUTO_WINDOW_MIN_ITEMS: usize = 100;

/// How one `{#for}` block is windowed for this build.
#[derive(Clone, Copy)]
struct Windowing {
    /// Built items `[first, last)`, clamped to the list.
    range: (usize, usize),
    /// Item size along the scroll axis, gap excluded; zero until measured.
    extent: f32,
    overscan: usize,
    /// Spacer sizes chosen by the host for items of unequal size.
    spacers: Option<(f32, f32)>,
    /// Items per line of a wrapping grid, as last measured; 1 otherwise.
    columns: usize,
    /// Inferred from measurement rather than declared with `window=`.
    auto: bool,
}

fn virtual_list_id(for_node: &ForNode, instance_key: &str) -> String {
    format!("{instance_key}#{}", for_node.span.start)
}

/// Whether the body is one element or component, so every item is one node.
fn for_body_is_single_root(for_node: &ForNode) -> bool {
    matches!(
        for_node.children.as_slice(),
        [TemplateNode::Element(_) | TemplateNode::Component(_)]
    )
}

/// The windowing for a loop over `total` items, or `None` to build every item.
/// A nested loop has no scroll viewport of its own, so only top-level loops are
/// windowed, and a list the host has marked [`VirtualRange::FULL`] is built whole.
fn virtual_windowing(
    for_node: &ForNode,
    store: &dyn VariableStore,
    instance_key: &str,
    total: usize,
    grid: bool,
) -> Option<Windowing> {
    if store.in_loop() {
        return None;
    }
    let declared = for_node.window;
    if declared.is_none()
        && !(store.supports_virtual_windows()
            && total >= AUTO_WINDOW_MIN_ITEMS
            && for_body_is_single_root(for_node))
    {
        return None;
    }
    let chosen = store.virtual_window(&virtual_list_id(for_node, instance_key));
    if chosen.is_some_and(VirtualRange::is_full) {
        return None;
    }
    let overscan = declared.map_or(mesh_core_component::DEFAULT_VIRTUAL_OVERSCAN, |window| {
        window.overscan
    });
    let extent = declared.map_or_else(
        || chosen.map_or(0.0, |chosen| chosen.extent),
        |window| window.item_extent,
    );
    // A wrapping row's item width does not tell us how many fit on each line.
    let estimate = if grid { 0.0 } else { extent };
    let initial = initial_virtual_items(store.virtual_viewport_hint(), estimate) + overscan;
    let (first, last) = chosen.map_or((0, initial), |chosen| (chosen.first, chosen.last));
    let last = last.min(total);
    Some(Windowing {
        range: (first.min(last), last),
        extent,
        overscan,
        spacers: chosen.and_then(|chosen| chosen.spacers),
        columns: chosen.map_or(1, |chosen| chosen.columns.max(1)),
        auto: declared.is_none(),
    })
}

/// How a spacer stands in for skipped items.
#[derive(Clone, Copy)]
enum SpacerShape {
    /// `extent` px along the parent's main axis.
    Axis(FlexDirection),
    /// A full-width line of a wrapping row, `extent` px tall.
    Line,
}

/// Empty box standing in for `extent` px of skipped items. `meta` is the list
/// identity, range and window the host reads back from the laid-out tree.
fn virtual_spacer(
    extent: f32,
    shape: SpacerShape,
    meta: &str,
    identity: String,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    container_context: StyleContext,
) -> WidgetNode {
    let inline_style = match shape {
        SpacerShape::Axis(FlexDirection::Column) => format!("height: {extent}px; flex-shrink: 0"),
        SpacerShape::Axis(FlexDirection::Row) => format!("width: {extent}px; flex-shrink: 0"),
        SpacerShape::Line => format!("width: 100%; height: {extent}px; flex-shrink: 0"),
    };
    let mut node = WidgetNode::new("box");
    attach_module_id(&mut node, &manifest.package.id);
    node.attributes
        .insert(Prop::DataMeshElement, "box".into());
    node.attributes
        .insert(Prop::DataMeshVirtualList, meta.to_owned());
    node.attributes.insert(Prop::AriaHidden, "true".into());
    node.set_loop_identity(identity);
    node.attributes.insert(Prop::Style, inline_style.clone());
    node.computed_style = build_style
        .resolver
        .resolve_node_style_for_module_indexed_with_inline_style_and_parent_style(
            build_style.rules,
            build_style.index.as_ref(),
            "box",
            &[],
            None,
            Some(&inline_style),
            None,
            container_context,
            authored_element_state(&node.attributes),
            Some(&manifest.package.id),
            parent_style,
        );
    node
}

/// Record which script variable an element's `open={variable}` reads, so the
/// core disclosure controller can write its open/close decisions back to the
/// owning instance. Only a bare identifier is writable; any other expression
/// leaves `openchange` as the only channel.
fn open_binding(
    source: &[Attribute],
    owner_instance: Option<&str>,
) -> Option<mesh_core_elements::OpenBinding> {
    let variable = source.iter().find_map(|attribute| match &attribute.value {
        AttributeValue::Binding(binding) | AttributeValue::TwoWayBinding(binding)
            if attribute.name == "open" =>
        {
            let binding = binding.trim();
            let identifier = !binding.is_empty()
                && !binding.starts_with(|ch: char| ch.is_ascii_digit())
                && binding
                    .chars()
                    .all(|ch| ch == '_' || ch.is_ascii_alphanumeric());
            identifier.then_some(binding)
        }
        _ => None,
    })?;
    Some(mesh_core_elements::OpenBinding {
        variable: variable.into(),
        owner: owner_instance.map(Into::into),
    })
}

/// A `<popover>` below the template root paints in a compositor popup, not
/// in its parent's flow ([elements guide](../../../../../../docs/frontend/elements.md#containers-and-collections)).
/// It is built inside a hidden, promoted wrapper, the same shape a component
/// whose root is a popover gets from composition; the template root itself is
/// unwrapped again by [`unwrap_root_popover`].
#[allow(clippy::too_many_arguments)]
fn build_element_node(
    element: &ElementNode,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    container_context: StyleContext,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    selective: Option<(&WidgetNode, &HashSet<NodeId>)>,
) -> WidgetNode {
    if element.tag != "popover" {
        return build_unwrapped_element_node(
            element,
            manifest,
            build_style,
            parent_style,
            container_context,
            state,
            instance_key,
            composition,
            selective,
        );
    }
    let selective = selective.map(|(previous, ids)| {
        (
            promoted_popover_content(previous).unwrap_or(previous),
            ids,
        )
    });
    let popover = build_unwrapped_element_node(
        element,
        manifest,
        build_style,
        parent_style,
        container_context,
        state,
        instance_key,
        composition,
        selective,
    );
    let mut wrapper = WidgetNode::new("box");
    attach_module_id(&mut wrapper, &manifest.package.id);
    wrapper.attributes.insert(Prop::Hidden, "true".into());
    wrapper.mark_promoted_popover();
    wrapper.children = vec![popover].into();
    wrapper
}

/// The popover inside a wrapper built by [`build_element_node`].
fn promoted_popover_content(node: &WidgetNode) -> Option<&WidgetNode> {
    (node.tag == "box" && node.is_promoted_popover() && node.children.len() == 1)
        .then(|| node.children.first())
        .flatten()
        .filter(|child| {
            child.attributes.get(Prop::DataMeshElement).map(String::as_str) == Some("popover")
        })
}

/// A popover that is the template root keeps its own surface (or, embedded,
/// the composition wrapper), so it is not wrapped.
pub(crate) fn unwrap_root_popover(node: &mut WidgetNode) {
    if promoted_popover_content(node).is_some() {
        let popover = node.children.first().expect("checked above").clone();
        *node = popover;
    }
}

#[allow(clippy::too_many_arguments)]
fn build_unwrapped_element_node(
    element: &ElementNode,
    manifest: &Manifest,
    build_style: &BuildStyleContext<'_, '_>,
    parent_style: Option<&ComputedStyle>,
    container_context: StyleContext,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    selective: Option<(&WidgetNode, &HashSet<NodeId>)>,
) -> WidgetNode {
    let lowered = crate::bindings::lower_value_bindings(element)
        .ok()
        .flatten();
    let element = lowered.as_ref().unwrap_or(element);
    let source_tag = element.tag.as_str();
    // Runtime tags are static strings; keep them borrowed and let the node own
    // the single allocation instead of building an owned copy to clone from.
    let tag: &str = lower_source_tag(&element.tag_kind).as_str();

    // Per-node tracking: intercept service field reads for THIS node's attribute evaluation only.
    // Children each get their own tracker via the original `state` parameter below.
    let tracking_store: Option<TrackingVariableStore> = state.map(TrackingVariableStore::new);
    let tracking_state: Option<&dyn VariableStore> =
        tracking_store.as_ref().map(|t| t as &dyn VariableStore);
    let effective_state = tracking_state.or(state);

    let (classes, id, mut attributes, event_handlers, event_handler_calls) =
        parse_attributes_runtime(
            &element.attributes,
            effective_state,
            instance_key,
            composition,
            build_style.namespace_handlers,
        );
    let bind_this = element.attributes.iter().find_map(|attribute| {
        if let AttributeValue::InstanceBinding(binding) = &attribute.value {
            Some(binding.as_str())
        } else {
            None
        }
    });
    let open_binding = matches!(
        source_tag,
        "popover" | "dialog" | "sheet" | "menu" | "details" | "accordion"
    )
    .then(|| {
        open_binding(
            &element.attributes,
            build_style.namespace_handlers.then_some(instance_key),
        )
    })
    .flatten();
    attributes
        .entry(Prop::DataMeshElement)
        .or_insert_with(|| source_tag.to_string());
    if tag == "input" && !attributes.contains_key(Prop::Type) {
        if let Some(input_type) = default_input_type(&element.tag_kind) {
            attributes.insert(Prop::Type, input_type.into());
        }
    }
    apply_source_tag_defaults(&element.tag_kind, &mut attributes);
    let resolved_classes = attributes.get(Prop::Class).map(|value| {
        value
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    });
    let style_classes = resolved_classes.as_deref().unwrap_or(&classes);
    let style_id = id
        .as_deref()
        .or_else(|| attributes.get(Prop::Id).map(String::as_str));
    let element_state = authored_element_state(&attributes);
    let inherited_mask = inherited_style_mask(
        build_style.rules,
        build_style.index.as_ref(),
        tag,
        style_classes,
        style_id,
        element_state,
        container_context,
    );

    let computed_style = build_style
        .resolver
        .resolve_node_style_for_module_indexed_with_inline_style_and_parent_style(
            build_style.rules,
            build_style.index.as_ref(),
            tag,
            style_classes,
            style_id,
            attributes.get(Prop::Style).map(String::as_str),
            attributes.get(Prop::Part).map(String::as_str),
            container_context,
            element_state,
            Some(&manifest.package.id),
            parent_style,
        );

    let mut node = WidgetNode::new(tag);
    attach_module_id(&mut node, &manifest.package.id);
    if element.attributes.iter().any(|attribute| {
        matches!(attribute.name.as_str(), "render-source" | "material-source")
    }) {
        node.set_render_source_scope(instance_key.into());
    }
    node.attributes = attributes;
    if let Some(bind_this) = bind_this {
        node.set_bind_this(bind_this);
    }
    if let Some(open_binding) = open_binding {
        node.set_open_binding(open_binding);
    }
    node.event_handlers = event_handlers;
    node.event_handler_calls = event_handler_calls;
    node.computed_style = computed_style;
    if let Some(parent_style) = parent_style {
        let explicit = node.computed_style.explicit_properties;
        let mask = StylePropertyMask {
            color: inherited_mask.color || explicit.color,
            font_family: inherited_mask.font_family || explicit.font_family,
            font_size: inherited_mask.font_size || explicit.font_size,
            font_weight: inherited_mask.font_weight || explicit.font_weight,
            line_height: inherited_mask.line_height || explicit.line_height,
            font_style: inherited_mask.font_style || explicit.font_style,
            letter_spacing: inherited_mask.letter_spacing || explicit.letter_spacing,
            text_align: inherited_mask.text_align || explicit.text_align,
            text_direction: inherited_mask.text_direction || explicit.text_direction,
            text_shadow: inherited_mask.text_shadow || explicit.text_shadow,
            text_transform: inherited_mask.text_transform || explicit.text_transform,
            font_feature_settings: inherited_mask.font_feature_settings
                || explicit.font_feature_settings,
            font_size_adjust: inherited_mask.font_size_adjust || explicit.font_size_adjust,
        };
        inherit_text_style(&mut node.computed_style, parent_style, mask);
    }
    node.accessibility = accessibility_for_element(source_tag, tag, &node.attributes);
    let mut accessibility_baseline = mesh_core_elements::AccessibilityInfo::default();
    accessibility_baseline.role = node.accessibility.role.clone();
    accessibility_baseline.focusable = node.accessibility.focusable;
    node.set_accessibility_baseline(accessibility_baseline);

    if let Some(id) = id {
        node.attributes.insert(Prop::Id, id);
    }
    if !classes.is_empty() && !node.attributes.contains_key(Prop::Class) {
        node.attributes.insert(Prop::Class, classes.join(" "));
    }

    let inline_text = tag == "text"
        && !element.children.is_empty()
        && element.children.iter().all(is_inline_template_node);
    if let Some(state) = state
        && (!state.in_loop() || state.loop_identity().is_some())
    {
        record_template_bindings(
            &mut node,
            element,
            inline_text,
            instance_key,
            state,
            build_style.namespace_handlers,
        );
    }

    if inline_text {
        let content: String = element
            .children
            .iter()
            .map(|child| resolve_inline_content(child, effective_state, instance_key, composition))
            .collect();
        node.attributes.insert(Prop::Content, content);
        node.service_field_reads = tracking_store.map(|t| t.into_reads()).unwrap_or_default();
        return node;
    }

    node.service_field_reads = tracking_store.map(|t| t.into_reads()).unwrap_or_default();

    let child_context = child_style_context(&node.computed_style, container_context);
    let selective = selective.filter(|(previous, _)| {
        previous.children.len() == element.children.len()
    });
    let children = &mut *node.children;
    children.reserve(fixed_child_count(&element.children));
    append_template_children(children, &element.children, |output, index, child| {
        let previous = selective.map(|(parent, ids)| (&parent.children[index], ids));
        append_widget_nodes(
            output,
            child,
            manifest,
            build_style,
            Some(&node.computed_style),
            child_context,
            state,
            instance_key,
            composition,
            previous,
        );
    });
    children.extend(mesh_core_elements::control_part_nodes(tag));

    node
}

/// Record where this element's bound properties come from, so a later script
/// write can re-evaluate just them (see [`patch_template_bindings`]).
fn record_template_bindings(
    node: &mut WidgetNode,
    element: &ElementNode,
    inline_text: bool,
    instance_key: &str,
    state: &dyn VariableStore,
    namespace_handlers: bool,
) {
    let attributes: Vec<(mesh_core_elements::AttrKey, String)> = element
        .attributes
        .iter()
        .filter_map(|attribute| match &attribute.value {
            AttributeValue::Binding(expression) | AttributeValue::TwoWayBinding(expression)
                if !elements::is_event_handler_attribute(&attribute.name) =>
            {
                Some((
                    mesh_core_elements::AttrKey::new(&attribute.name),
                    expression.clone(),
                ))
            }
            _ => None,
        })
        .collect();
    let keyed_item = state.keyed_template_item();
    let inline_content = (inline_text
        && element
            .children
            .iter()
            .any(|child| matches!(child, TemplateNode::Expr(_))))
    .then(|| element.children.clone().into());
    if attributes.is_empty() && inline_content.is_none() && keyed_item.is_none() {
        return;
    }
    let locals = state.template_locals();
    let handlers = if let Some(locals) = locals {
        element
            .attributes
            .iter()
            .filter_map(|attribute| match &attribute.value {
                AttributeValue::EventHandlerExpression {
                    source,
                    expression,
                    call_binding,
                } if expression
                    .referenced_identifiers()
                    .iter()
                    .any(|name| locals.contains_key(name.as_str())) =>
                {
                    Some(mesh_core_elements::TemplateHandlerBinding {
                        event: elements::normalize_event_handler_name(&attribute.name),
                        source: source.clone(),
                        expression: expression.clone(),
                        call_binding: *call_binding,
                        namespaced: namespace_handlers,
                    })
                }
                _ => None,
            })
            .collect()
    } else {
        Vec::new()
    };
    node.set_template_bindings(std::sync::Arc::new(mesh_core_elements::TemplateBindings {
        instance_key: instance_key.into(),
        keyed_item,
        locals: locals.cloned(),
        attributes,
        inline_content,
        handlers,
    }));
}

/// Bind the node's loop-local handlers to its current locals, as a rebuild
/// would; a handler bound to stale locals would act on the old item.
fn rebind_template_handlers(
    node: &mut WidgetNode,
    bindings: &mesh_core_elements::TemplateBindings,
    composition: &dyn FrontendCompositionResolver,
) {
    for handler in &bindings.handlers {
        let locals = expr_eval::handler_locals(bindings.locals.as_deref(), &handler.expression);
        let Some(mut target) = composition.bind_handler_expression(
            &bindings.instance_key,
            &handler.expression,
            &locals,
            &handler.source,
            handler.call_binding,
        ) else {
            continue;
        };
        if handler.namespaced {
            target.namespace(&bindings.instance_key);
        }
        node.event_handlers
            .insert(handler.event.clone(), target.clone());
        node.event_handler_calls.insert(
            handler.event.clone(),
            mesh_core_elements::EventHandlerCall {
                handler: target,
                args: Vec::new(),
            },
        );
    }
}

/// Resolve a retained native list through the normal expression runtime.
/// Returns `None` when its ordered, unique keys no longer match; callers must
/// rebuild before publishing any item patches in that case.
pub fn refresh_keyed_template_list(
    list: &KeyedTemplateList,
    state: &dyn VariableStore,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    previous_items: &[serde_json::Value],
) -> Option<Vec<serde_json::Value>> {
    if !list.valid_keys {
        return None;
    }
    let serde_json::Value::Array(items) =
        evaluate_template_expression(&list.source, Some(state), instance_key, composition)
    else {
        return None;
    };
    if items.len() != list.keys.len() || items.len() != previous_items.len() {
        return None;
    }
    for ((item, previous), previous_key) in items.iter().zip(previous_items).zip(list.keys.iter()) {
        if !keyed_item_keeps_key(
            list,
            state,
            instance_key,
            composition,
            item,
            previous,
            previous_key,
        ) {
            return None;
        }
    }
    Some(items)
}

/// [`refresh_keyed_template_list`] for a list whose source is a plain state
/// member with a write-time item delta: only `changed` items are read and
/// key-checked. Returns each changed index with its new item.
pub fn refresh_keyed_template_items(
    list: &KeyedTemplateList,
    state: &dyn VariableStore,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    previous_items: &[serde_json::Value],
    changed: &[usize],
) -> Option<Vec<(usize, serde_json::Value)>> {
    if !list.valid_keys {
        return None;
    }
    let serde_json::Value::Array(items) = state.get_ref(list.source.trim())? else {
        return None;
    };
    if items.len() != list.keys.len() || items.len() != previous_items.len() {
        return None;
    }
    changed
        .iter()
        .map(|&index| {
            let item = items.get(index)?;
            keyed_item_keeps_key(
                list,
                state,
                instance_key,
                composition,
                item,
                &previous_items[index],
                &list.keys[index],
            )
            .then(|| (index, item.clone()))
        })
        .collect()
}

/// Whether `list.source` names a state member directly, so the member's
/// value is the list without evaluating an expression.
pub fn keyed_template_list_member(list: &KeyedTemplateList) -> Option<&str> {
    let source = list.source.trim();
    let mut chars = source.chars();
    (chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|next| next.is_ascii_alphanumeric() || next == '_'))
    .then_some(source)
}

fn keyed_item_keeps_key(
    list: &KeyedTemplateList,
    state: &dyn VariableStore,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    item: &serde_json::Value,
    previous: &serde_json::Value,
    previous_key: &serde_json::Value,
) -> bool {
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::KeyedItemCompare);
    // Only plain item-field keys have a complete local dependency proof.
    // Calls and dynamic keys continue through the real runtime every time.
    if let Some(path) = &list.key_path {
        fn field<'a>(
            mut value: &'a serde_json::Value,
            path: &[String],
        ) -> Option<&'a serde_json::Value> {
            for name in path {
                value = value.as_object()?.get(name)?;
            }
            Some(value)
        }
        if let (Some(next), Some(old)) = (field(item, path), field(previous, path))
            && next == old
        {
            return true;
        }
    }
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::KeyedKeyValidation);
    let item_store = LayeredStore {
        base: state,
        item_name: &list.item_name,
        item_value: item,
        locals: Default::default(),
        loop_identity: None,
        keyed_item: None,
        origin: None,
    };
    let key = evaluate_template_expression(&list.key, Some(&item_store), instance_key, composition);
    &key == previous_key
}

/// The iteration locals of a changed item of a nested keyed list, keyed by
/// the iteration path below the item (empty for the item itself).
pub type NestedItemLocals =
    std::collections::HashMap<Vec<mesh_core_elements::LoopOrigin>, Arc<TemplateLocals>>;

/// What [`rebind_nested_keyed_item`] found.
pub enum NestedItemRebind {
    /// The item and everything its inner loops iterate are as built.
    Unchanged,
    /// The shape held; these are the new locals, and the arrays the inner
    /// loops iterated to produce them.
    Rebound(NestedItemLocals, Option<mesh_core_elements::InnerIterations>),
}

/// Bind an item of a nested keyed list and every iteration of its inner loops
/// from `item` and the current state. `built` holds what the inner loops
/// iterated when the item's nodes were built from `previous`; it is required
/// when one of them reads state. Returns `None` when an inner loop repeats a
/// different key sequence than it did then, or the list's inner loops cannot
/// be followed: only a rebuild can produce that shape.
#[allow(clippy::too_many_arguments)]
pub fn rebind_nested_keyed_item(
    list: &KeyedTemplateList,
    state: &dyn VariableStore,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
    origin: mesh_core_elements::LoopOrigin,
    previous: &serde_json::Value,
    built: Option<&mesh_core_elements::InnerIterations>,
    item: &serde_json::Value,
) -> Option<NestedItemRebind> {
    struct Expansion<'a> {
        loops: &'a [mesh_core_elements::InnerKeyedLoop],
        state: &'a dyn VariableStore,
        instance_key: &'a str,
        composition: Option<&'a dyn FrontendCompositionResolver>,
        /// Arrays to iterate instead of evaluating the loops' iterables.
        replay: Option<std::vec::IntoIter<serde_json::Value>>,
        /// The replay ended before the loops did.
        short_replay: bool,
        path: Vec<mesh_core_elements::LoopOrigin>,
        /// Each inner loop instance's length and keys, in build order.
        shape: Vec<serde_json::Value>,
        iterations: Option<Vec<serde_json::Value>>,
    }
    impl Expansion<'_> {
        fn items(
            &mut self,
            iterable: &str,
            locals: &Arc<TemplateLocals>,
        ) -> Vec<serde_json::Value> {
            let array = |value: &serde_json::Value| match value {
                serde_json::Value::Array(items) => Some(items.clone()),
                _ => None,
            };
            if let Some(replay) = &mut self.replay {
                let next = replay.next();
                self.short_replay |= next.is_none();
                return next.as_ref().and_then(array).unwrap_or_default();
            }
            let store = BoundTemplateStore {
                base: self.state,
                locals: Some(locals),
            };
            match self.composition {
                Some(composition) => {
                    evaluate_template_iterable(iterable, &store, self.instance_key, composition)
                        .and_then(|items| array(&items))
                }
                None => store.get(iterable).as_ref().and_then(array),
            }
            .unwrap_or_default()
        }

        fn expand(
            &mut self,
            parent: Option<usize>,
            locals: &Arc<TemplateLocals>,
            out: &mut Option<NestedItemLocals>,
        ) {
            for (index, inner) in self.loops.iter().enumerate() {
                if inner.parent != parent {
                    continue;
                }
                let items = self.items(&inner.iterable, locals);
                self.shape.push(items.len().into());
                if let Some(iterations) = &mut self.iterations {
                    iterations.push(items.as_slice().into());
                }
                for (ordinal, value) in items.into_iter().enumerate() {
                    let origin = mesh_core_elements::LoopOrigin {
                        loop_start: inner.loop_start,
                        ordinal,
                    };
                    let layer = Arc::new(TemplateLocals::bind_at(
                        Some(Arc::clone(locals)),
                        inner.item_name.clone(),
                        value,
                        origin,
                    ));
                    let key = evaluate_template_expression(
                        &inner.key,
                        Some(&BoundTemplateStore {
                            base: self.state,
                            locals: Some(&layer),
                        }),
                        self.instance_key,
                        self.composition,
                    );
                    self.shape.push(key);
                    self.path.push(origin);
                    self.expand(Some(index), &layer, out);
                    if let Some(out) = out {
                        out.insert(self.path.clone(), layer);
                    }
                    self.path.pop();
                }
            }
        }
    }
    let loops = list.inner_loops.as_deref()?;
    let records = list.state_reading_loops().next().is_some();
    let built = match built.filter(|_| records) {
        Some(built) => Some(
            built
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        ),
        None if records => return None,
        None => None,
    };
    let bind = |value: &serde_json::Value| {
        Arc::new(TemplateLocals::bind_at(
            None,
            list.item_name.clone(),
            value.clone(),
            origin,
        ))
    };
    let mut current = Expansion {
        loops,
        state,
        instance_key,
        composition,
        replay: None,
        short_replay: false,
        path: Vec::new(),
        shape: Vec::new(),
        iterations: records.then(Vec::new),
    };
    let outer = bind(item);
    let mut out = Some(NestedItemLocals::new());
    current.expand(None, &outer, &mut out);
    if previous == item && current.iterations == built {
        return Some(NestedItemRebind::Unchanged);
    }
    let mut before = Expansion {
        loops,
        state,
        instance_key,
        composition,
        replay: built.map(Vec::into_iter),
        short_replay: false,
        path: Vec::new(),
        shape: Vec::new(),
        iterations: None,
    };
    before.expand(None, &bind(previous), &mut None);
    let replayed = !before.short_replay
        && before.replay.is_none_or(|mut replay| replay.next().is_none());
    if !replayed || current.shape != before.shape {
        return None;
    }
    let mut out = out.expect("collected above");
    out.insert(Vec::new(), outer);
    Some(NestedItemRebind::Rebound(
        out,
        current
            .iterations
            .map(|iterations| Arc::new(std::sync::Mutex::new(iterations))),
    ))
}

/// What [`patch_template_bindings`] changed on a node.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TemplateBindingPatch {
    /// The stages the patched properties reach; empty when nothing changed.
    pub change: mesh_core_elements::ChangeClass,
    pub dependencies_changed: bool,
}

impl TemplateBindingPatch {
    pub fn changed(&self) -> bool {
        !self.change.is_empty()
    }
}

/// Re-evaluate a node's recorded bindings against `state` and write the
/// results into it, exactly as a template rebuild would. Accessibility is
/// re-derived from the patched attributes.
pub fn patch_template_bindings(
    node: &mut WidgetNode,
    state: &dyn VariableStore,
    composition: Option<&dyn FrontendCompositionResolver>,
) -> TemplateBindingPatch {
    let Some(bindings) = node.template_bindings().cloned() else {
        return TemplateBindingPatch::default();
    };
    let bound_state = BoundTemplateStore {
        base: state,
        locals: bindings.locals.as_ref(),
    };
    let tracking_state = TrackingVariableStore::new(&bound_state);
    let state = &tracking_state as &dyn VariableStore;
    let mut patch = TemplateBindingPatch::default();
    let mut any_failed = false;
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::BindingPatch);
    for (target, expression) in &bindings.attributes {
        let (value, failed) = expr_eval::evaluate_template_expression_checked(
            expression,
            Some(state),
            &bindings.instance_key,
            composition,
        );
        if failed {
            any_failed = true;
            continue;
        }
        // Slider annotation canonicalizes numeric values to text. JSON's
        // equivalent floating-point spelling must not manufacture a layout write.
        let normalized_slider_value = node.tag == "slider"
            && target.prop() == Some(Prop::Value)
            && value.as_f64().is_some_and(|value| {
                node.attributes
                    .text(Prop::Value)
                    .and_then(|stored| stored.parse::<f64>().ok())
                    == Some(value)
            });
        if !normalized_slider_value && !node.attributes.matches_value(target, &value) {
            patch.change |= node.attributes.set_value(target.clone(), value);
        }
    }
    if let Some(parts) = bindings.inline_content.as_deref() {
        let mut content = String::new();
        let mut inline_failed = false;
        for part in parts {
            let (text, failed) = elements::resolve_inline_content_checked(
                part,
                Some(state),
                &bindings.instance_key,
                composition,
            );
            if failed {
                inline_failed = true;
            } else if !inline_failed {
                content.push_str(&text);
            }
        }
        if inline_failed {
            any_failed = true;
        } else if node.attributes.text(Prop::Content) != Some(content.as_str()) {
            patch.change |= node.attributes.set(Prop::Content, content);
        }
    }
    if let Some(composition) = composition {
        rebind_template_handlers(node, &bindings, composition);
    }
    if patch
        .change
        .intersects(mesh_core_elements::ChangeClass::A11Y)
    {
        let source_tag = node
            .attributes
            .get(Prop::DataMeshElement)
            .cloned()
            .unwrap_or_else(|| node.tag.clone());
        let tag = node.tag.clone();
        node.accessibility =
            elements::accessibility_for_element(&source_tag, &tag, &node.attributes);
    }
    let mut reads = tracking_state.into_reads();
    if any_failed {
        // Keep prior service dependencies on a node whose expression errored so
        // a later service update still re-evaluates it to recover.
        for previous in &node.service_field_reads {
            if !reads.contains(previous) {
                reads.push(previous.clone());
            }
        }
    }
    patch.dependencies_changed = reads
        .iter()
        .any(|read| !node.service_field_reads.contains(read))
        || node
            .service_field_reads
            .iter()
            .any(|read| !reads.contains(read));
    node.service_field_reads = reads;
    patch
}

#[cfg(test)]
mod tests;

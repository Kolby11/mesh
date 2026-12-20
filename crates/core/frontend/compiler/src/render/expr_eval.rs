use crate::FrontendCompositionResolver;

use mesh_core_component::template::TemplateNode;
use mesh_core_elements::VariableStore;
use mesh_core_expression::compile_expression;
use serde_json;

use super::*;

pub(super) fn evaluate_template_expression_checked(
    expression: &str,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
) -> (serde_json::Value, bool) {
    let Some(state) = state else {
        return (serde_json::Value::Null, false);
    };
    let Ok(compiled) = compile_expression(expression) else {
        return (serde_json::Value::Null, true);
    };

    // Expressions are Luau; only a resolver backed by the script runtime can
    // evaluate them, so a build without one has no values.
    let Some(composition) = composition else {
        return (serde_json::Value::Null, false);
    };
    let Some(result) =
        composition.evaluate_template_expression_in(instance_key, &compiled, state.template_locals())
    else {
        return (serde_json::Value::Null, false);
    };
    state.record_template_service_reads(&result.service_reads);
    (result.value, result.failed)
}

pub(super) fn evaluate_template_expression(
    expression: &str,
    state: Option<&dyn VariableStore>,
    instance_key: &str,
    composition: Option<&dyn FrontendCompositionResolver>,
) -> serde_json::Value {
    evaluate_template_expression_checked(expression, state, instance_key, composition).0
}

pub(super) fn evaluate_template_iterable(
    expression: &str,
    store: &dyn VariableStore,
    instance_key: &str,
    composition: &dyn FrontendCompositionResolver,
) -> Option<Arc<serde_json::Value>> {
    let compiled = compile_expression(expression).ok()?;
    let result =
        composition.evaluate_template_iterable(instance_key, &compiled, store.template_locals())?;
    if result.failed {
        return None;
    }
    store.record_template_service_reads(&result.service_reads);
    Some(result.value)
}

pub(super) fn template_value_to_string(value: serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(value) => value,
        other => other.to_string(),
    }
}

pub(super) fn handler_locals(
    locals: Option<&mesh_core_elements::TemplateLocals>,
    expression: &mesh_core_expression::CompiledExpression,
) -> serde_json::Map<String, serde_json::Value> {
    locals
        .map(|locals| locals.select(expression.referenced_identifiers()))
        .unwrap_or_default()
}

pub(crate) fn collect_component_tags(nodes: &[TemplateNode], tags: &mut Vec<String>) {
    for node in nodes {
        match node {
            TemplateNode::Component(component) => {
                tags.push(component.name.clone());
                collect_component_tags(&component.children, tags);
            }
            TemplateNode::Element(element) => collect_component_tags(&element.children, tags),
            TemplateNode::If(if_node) => {
                collect_component_tags(&if_node.then_children, tags);
                collect_component_tags(&if_node.else_children, tags);
            }
            TemplateNode::For(for_node) => collect_component_tags(&for_node.children, tags),
            TemplateNode::Slot(slot) => collect_component_tags(&slot.children, tags),
            TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
}

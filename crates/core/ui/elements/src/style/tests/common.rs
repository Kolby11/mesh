use super::super::*;
use crate::tree::NodeState;
use mesh_core_component::{
    parser::parse_component,
    style::{Selector, StyleRule},
};

pub(super) fn parse_fixture_style(source: &str) -> Vec<StyleRule> {
    let source = if source.contains("<template>") {
        source.to_owned()
    } else {
        format!("<template><box /></template>\n{source}")
    };
    parse_component(&source)
        .expect("fixture parses")
        .style
        .expect("fixture has style")
        .rules
}

pub(super) fn selector_has_class(selector: &Selector, class: &str) -> bool {
    match selector {
        Selector::Class(name) => name == class,
        Selector::Compound(parts) => parts.iter().any(|part| selector_has_class(part, class)),
        Selector::PseudoElement(host, _) => selector_has_class(host, class),
        Selector::Complex(ancestor, _, subject) => {
            selector_has_class(ancestor, class) || selector_has_class(subject, class)
        }
        Selector::Tag(_)
        | Selector::Id(_)
        | Selector::State(_, _)
        | Selector::Universal
        | Selector::Module(_) => false,
    }
}

pub(super) fn resolve_class(
    resolver: &StyleResolver<'_>,
    rules: &[StyleRule],
    class: &str,
) -> (ComputedStyle, Vec<StyleDiagnostic>) {
    resolver.resolve_node_style_with_diagnostics(
        rules,
        "box",
        &[class.to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    )
}

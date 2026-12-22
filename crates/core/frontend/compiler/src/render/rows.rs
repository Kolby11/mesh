//! Reuse of the built rows of a keyed `{#for}`.
//!
//! A list whose items are added, removed or filtered is built again. A row
//! depends on its item, on the script members and handlers its body names, and
//! on the style it is resolved in. While those are equal the nodes the last
//! build produced for the key are what building the row again would produce.

use super::*;
use mesh_core_elements::{HandlerTarget, TemplateBindings};
use mesh_core_expression::compile_expression;
use std::collections::HashMap;

/// What the rows of one `{#for}` were built from besides their items.
#[derive(Debug, PartialEq)]
pub struct RowScope {
    /// The container's size, when a rule queries it.
    container: Option<(f32, f32)>,
    ambient: mesh_core_theme::ContextSetId,
    props_fingerprint: u64,
    parent_style: Option<ComputedStyle>,
    members: Vec<(String, serde_json::Value)>,
    handlers: Vec<Option<HandlerTarget>>,
}

/// The rows of one `{#for}`, by item key.
#[derive(Debug)]
pub struct BuiltRows {
    scope: RowScope,
    rows: HashMap<String, BuiltRow>,
}

#[derive(Debug)]
struct BuiltRow {
    item: serde_json::Value,
    ordinal: usize,
    /// The nodes of each body child.
    nodes: Vec<Vec<WidgetNode>>,
}

/// Functions and libraries whose results depend on their arguments and the
/// locale alone.
const PURE_FUNCTIONS: [&str; 4] = ["t", "tostring", "math", "string"];

struct ScopeBuilder<'a> {
    item_name: &'a str,
    store: &'a dyn VariableStore,
    instance_key: &'a str,
    composition: &'a dyn FrontendCompositionResolver,
    members: Vec<(String, serde_json::Value)>,
    handlers: Vec<Option<HandlerTarget>>,
}

impl ScopeBuilder<'_> {
    fn expression(&mut self, source: &str) -> Option<()> {
        let expression = compile_expression(source).ok()?;
        for name in expression.referenced_identifiers() {
            if name == self.item_name {
                continue;
            }
            let Some(value) = self.store.get_ref(name) else {
                // Anything else the script does not publish, such as one of
                // its functions or a private local, can change unseen.
                if PURE_FUNCTIONS.contains(&name.as_str()) {
                    continue;
                }
                return None;
            };
            // A table can hold functions, which its published value omits.
            if expression.calls_function() && (value.is_object() || value.is_array()) {
                return None;
            }
            if self.members.iter().all(|(known, _)| known != name) {
                self.members.push((name.clone(), value.clone()));
            }
        }
        Some(())
    }

    fn body(&mut self, nodes: &[TemplateNode]) -> Option<()> {
        for node in nodes {
            match node {
                TemplateNode::Text(_) => {}
                TemplateNode::Expr(expression) => self.expression(&expression.expression)?,
                TemplateNode::If(branch) => {
                    self.expression(&branch.condition)?;
                    self.body(&branch.then_children)?;
                    self.body(&branch.else_children)?;
                }
                TemplateNode::Element(element) if element.tag != "popover" => {
                    for attribute in &element.attributes {
                        self.attribute(&attribute.value)?;
                    }
                    self.body(&element.children)?;
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn attribute(&mut self, value: &AttributeValue) -> Option<()> {
        match value {
            AttributeValue::Static(_) | AttributeValue::EventHandler(_) => {}
            AttributeValue::Binding(source) => self.expression(source)?,
            // The arguments of a call are evaluated when the event arrives.
            AttributeValue::EventHandlerExpression {
                expression,
                call_binding: true,
                ..
            } if !expression.is_reference() => {}
            AttributeValue::EventHandlerExpression {
                source,
                expression,
                call_binding,
            } => {
                if expression
                    .referenced_identifiers()
                    .iter()
                    .any(|name| name == self.item_name)
                {
                    return None;
                }
                self.handlers.push(self.composition.bind_handler_expression(
                    self.instance_key,
                    expression,
                    &serde_json::Map::new(),
                    source,
                    *call_binding,
                ));
            }
            _ => return None,
        }
        Some(())
    }
}

/// The reusable rows of one build of a `{#for}`: those the last build kept and
/// those this build will keep.
pub(super) struct RowReuse<'a> {
    previous: HashMap<String, BuiltRow>,
    next: BuiltRows,
    loop_start: usize,
    instance_key: &'a str,
    composition: &'a dyn FrontendCompositionResolver,
}

impl<'a> RowReuse<'a> {
    /// `None` when a row could depend on something a [`RowScope`] does not hold.
    pub(super) fn begin(
        for_node: &ForNode,
        build_style: &BuildStyleContext<'_, '_>,
        parent_style: Option<&ComputedStyle>,
        container: StyleContext,
        store: &'a dyn VariableStore,
        instance_key: &'a str,
        composition: Option<&'a dyn FrontendCompositionResolver>,
    ) -> Option<Self> {
        let composition = composition?;
        if for_node.key.is_none() || store.in_loop() {
            return None;
        }
        let mut builder = ScopeBuilder {
            item_name: &for_node.item_name,
            store,
            instance_key,
            composition,
            members: Vec::new(),
            handlers: Vec::new(),
        };
        builder.body(&for_node.children)?;
        let scope = RowScope {
            container: build_style
                .rules
                .iter()
                .any(|rule| rule.container_query.is_some())
                .then_some((container.container_width, container.container_height)),
            ambient: mesh_core_elements::style::ambient_context(),
            props_fingerprint: build_style.resolver.props_fingerprint(),
            parent_style: parent_style.cloned(),
            members: builder.members,
            handlers: builder.handlers,
        };
        let loop_start = for_node.span.start;
        let previous = composition
            .take_built_rows(instance_key, loop_start)
            .filter(|previous| previous.scope == scope)
            .map(|previous| previous.rows)
            .unwrap_or_default();
        Some(Self {
            previous,
            next: BuiltRows {
                scope,
                rows: HashMap::new(),
            },
            loop_start,
            instance_key,
            composition,
        })
    }

    /// The nodes the last build produced for `key`, if its item is unchanged.
    /// `store` holds the row's place in the list, which the nodes record for
    /// later patches.
    pub(super) fn row(
        &mut self,
        key: &str,
        item: &serde_json::Value,
        ordinal: usize,
        store: &dyn VariableStore,
    ) -> Option<Vec<Vec<WidgetNode>>> {
        let mut row = self.previous.remove(key).filter(|row| row.item == *item)?;
        let keyed_item = store.keyed_template_item();
        if keyed_item.is_some() || row.ordinal != ordinal {
            for node in row.nodes.iter_mut().flatten() {
                assign_place(node, &keyed_item, store);
            }
            row.ordinal = ordinal;
        }
        let nodes = row.nodes.clone();
        self.next.rows.insert(key.to_owned(), row);
        Some(nodes)
    }

    pub(super) fn keep(
        &mut self,
        key: &str,
        item: &serde_json::Value,
        ordinal: usize,
        nodes: &[Vec<WidgetNode>],
    ) {
        fn reads_service(node: &WidgetNode) -> bool {
            !node.service_field_reads.is_empty() || node.children.iter().any(reads_service)
        }
        if self.next.rows.contains_key(key) || nodes.iter().flatten().any(reads_service) {
            return;
        }
        self.next.rows.insert(
            key.to_owned(),
            BuiltRow {
                item: item.clone(),
                ordinal,
                nodes: nodes.to_vec(),
            },
        );
    }

    pub(super) fn finish(self) {
        self.composition
            .keep_built_rows(self.instance_key, self.loop_start, self.next);
    }
}

fn assign_place(
    node: &mut WidgetNode,
    keyed_item: &Option<KeyedTemplateItem>,
    store: &dyn VariableStore,
) {
    if let Some(bindings) = node.template_bindings() {
        let bindings = Arc::new(TemplateBindings {
            keyed_item: keyed_item.clone(),
            locals: store.template_locals().cloned(),
            ..TemplateBindings::clone(bindings)
        });
        node.set_template_bindings(bindings);
    }
    for child in node.children.iter_mut() {
        assign_place(child, keyed_item, store);
    }
}

use mesh_core_elements::style::Display;
use mesh_core_elements::{AccessibilityRole, AccessibilityTree, NodeId, Prop, WidgetNode};
use std::collections::HashMap;

/// Which elements a test addresses. Every given field must match; an empty
/// query matches every element.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementQuery {
    /// The element's `ref` attribute.
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// Semantic role, e.g. `button`, `slider`, `text-input`.
    pub role: Option<String>,
    /// Exact accessible name: the element's label, else its text.
    pub name: Option<String>,
    /// A substring of a `<text>` element's content.
    pub text: Option<String>,
    /// One of the element's classes.
    pub class: Option<String>,
    /// The element's tag, e.g. `button`.
    pub tag: Option<String>,
    /// The element's stable runtime key (`ElementSnapshot::key`).
    pub key: Option<String>,
    /// Include elements that are hidden or not displayed.
    #[serde(default)]
    pub hidden: bool,
}

/// What a test can read about one element.
/// An element's box in surface coordinates (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ElementSnapshot {
    #[serde(skip)]
    pub(super) node: NodeId,
    pub key: String,
    pub tag: String,
    pub role: String,
    pub name: String,
    pub text: String,
    pub classes: Vec<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub rect: Rect,
    /// The child surface the element is in, when it is not in the mounted
    /// one; `rect` is then in that surface's coordinates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    pub visible: bool,
    pub focusable: bool,
    pub focused: bool,
    pub disabled: bool,
    pub checked: Option<bool>,
    pub expanded: Option<bool>,
    pub selected: bool,
    pub pressed: bool,
    pub value: Option<String>,
    pub attrs: std::collections::BTreeMap<String, String>,
}

impl ElementQuery {
    fn matches(&self, node: &WidgetNode, name: &str) -> bool {
        let attribute = |prop: Prop| node.attributes.get(prop).map(String::as_str);
        self.reference
            .as_deref()
            .is_none_or(|wanted| attribute(Prop::Ref) == Some(wanted))
            && self.role.as_deref().is_none_or(|wanted| {
                AccessibilityRole::from_name(wanted) == node.accessibility.role
            })
            && self.name.as_deref().is_none_or(|wanted| name == wanted)
            && self.text.as_deref().is_none_or(|wanted| {
                node.tag == "text"
                    && attribute(Prop::Content).is_some_and(|text| text.contains(wanted))
            })
            && self
                .class
                .as_deref()
                .is_none_or(|wanted| classes(node).any(|class| class == wanted))
            && self.tag.as_deref().is_none_or(|wanted| node.tag == wanted)
            && self
                .key
                .as_deref()
                .is_none_or(|wanted| node.mesh_key() == Some(wanted))
    }
}

/// Every element under `root` that `query` matches, in document order.
pub(super) fn query_all(root: &WidgetNode, query: &ElementQuery) -> Vec<ElementSnapshot> {
    let mut found = Vec::new();
    collect(root, query, true, &mut found);
    if !found.is_empty() {
        apply_published_expansion(root, &mut found);
    }
    found
}

/// A popover's trigger is expanded or collapsed only in the published
/// semantic tree, which relates the two; the widget node does not carry it.
fn apply_published_expansion(root: &WidgetNode, found: &mut [ElementSnapshot]) {
    let published = AccessibilityTree::publish(root);
    let expanded: HashMap<NodeId, bool> = published
        .nodes
        .iter()
        .filter_map(|node| Some((node.id, node.info.state.expanded?)))
        .collect();
    for element in found {
        if let Some(&open) = expanded.get(&element.node) {
            element.expanded = Some(open);
        }
    }
}

fn promoted_surface_is_open(node: &WidgetNode) -> bool {
    if node.is_promoted_window() {
        return true;
    }
    if node.is_popover_open() {
        return true;
    }
    node.children
        .iter()
        .any(|child| !child.is_promoted_popover() && promoted_surface_is_open(child))
}

fn collect(node: &WidgetNode, query: &ElementQuery, shown: bool, found: &mut Vec<ElementSnapshot>) {
    if (node.is_promoted_popover() || node.is_promoted_window()) && promoted_surface_is_open(node) {
        // The parent surface marks this subtree hidden because it is
        // presented on a surface of its own; judge it as that surface does
        // while the child surface is open.
        let mut surface_root = node.clone();
        surface_root.attributes.remove(Prop::Hidden);
        mesh_core_elements::normalize_accessibility(&mut surface_root);
        collect_node(&surface_root, query, shown, found);
        return;
    }
    collect_node(node, query, shown, found);
}

fn collect_node(node: &WidgetNode, query: &ElementQuery, shown: bool, found: &mut Vec<ElementSnapshot>) {
    let shown = shown && node.computed_style.display != Display::None && !node.accessibility.hidden;
    if !shown && !query.hidden {
        return;
    }
    let name = accessible_name(node);
    if node.mesh_key().is_some() && query.matches(node, &name) {
        found.push(snapshot(node, name, shown));
    }
    for child in node.children.iter() {
        collect(child, query, shown, found);
    }
}

fn snapshot(node: &WidgetNode, name: String, shown: bool) -> ElementSnapshot {
    let accessibility = &node.accessibility;
    ElementSnapshot {
        node: node.id,
        key: node.mesh_key().unwrap_or_default().to_string(),
        tag: node.tag.clone(),
        role: role_name(node),
        name,
        text: visible_text(node).join(" "),
        classes: classes(node).map(str::to_string).collect(),
        reference: node.attributes.get(Prop::Ref).cloned(),
        rect: Rect {
            x: node.layout.x,
            y: node.layout.y,
            width: node.layout.width,
            height: node.layout.height,
        },
        surface: None,
        visible: shown && accessibility.visible,
        focusable: accessibility.focusable,
        focused: accessibility.focused,
        disabled: accessibility.state.disabled,
        checked: accessibility.state.checked,
        expanded: accessibility.state.expanded,
        selected: accessibility.state.selected,
        pressed: accessibility.state.pressed,
        value: accessibility.state.value.clone(),
        attrs: node
            .attributes
            .iter()
            .filter(|(key, _)| !key.as_str().starts_with('_'))
            .map(|(key, value)| (key.as_str().to_string(), value.clone()))
            .collect(),
    }
}

/// The node's classes as its attribute lists them. `class_tokens` is the style
/// resolver's cache, which stays empty on a node whose style was reused.
fn classes(node: &WidgetNode) -> impl Iterator<Item = &str> {
    node.attributes
        .get(Prop::Class)
        .map(String::as_str)
        .unwrap_or_default()
        .split_whitespace()
}

fn role_name(node: &WidgetNode) -> String {
    match serde_json::to_value(&node.accessibility.role) {
        Ok(serde_json::Value::String(role)) => role,
        Ok(serde_json::Value::Object(custom)) => custom
            .values()
            .next()
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        _ => String::new(),
    }
}

fn accessible_name(node: &WidgetNode) -> String {
    node.accessibility
        .label
        .clone()
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| visible_text(node).join(" "))
}

/// The content of every displayed `<text>` element under `node`.
pub(super) fn visible_text(node: &WidgetNode) -> Vec<String> {
    let mut texts = Vec::new();
    push_text(node, &mut texts);
    texts
}

fn push_text(node: &WidgetNode, texts: &mut Vec<String>) {
    if node.computed_style.display == Display::None || node.accessibility.hidden {
        return;
    }
    if node.tag == "text"
        && let Some(content) = node.attributes.get(Prop::Content)
        && !content.is_empty()
    {
        texts.push(content.clone());
    }
    for child in node.children.iter() {
        push_text(child, texts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_the_style_resolver_never_visited_is_found_by_class() {
        let mut node = WidgetNode::new("box");
        node.attributes.insert(Prop::Class, "day ruler".into());
        node.set_mesh_key("root/0");
        assert!(node.class_tokens().is_empty());
        let found = query_all(
            &node,
            &ElementQuery {
                class: Some("ruler".into()),
                ..ElementQuery::default()
            },
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].classes, ["day", "ruler"]);
    }
}

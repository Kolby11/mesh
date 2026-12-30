use mesh_core_elements::style::Display;
use mesh_core_elements::{
    AccessibilityInfo, AccessibilityRole, AccessibilityTree, NodeId, Prop, WidgetNode,
};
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
    /// Exact accessible name after resolving references and popup triggers.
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
    /// How opaque the element is painted, 0 to 1: its own `opacity` times
    /// that of every ancestor.
    pub opacity: f32,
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

#[cfg(test)]
pub(super) fn query_all(root: &WidgetNode, query: &ElementQuery) -> Vec<ElementSnapshot> {
    query_surfaces(root, query, &[])
}

/// Every match in document order, with bounds in its own surface's
/// coordinates. Each pair names a child surface and its root element.
pub(super) fn query_surfaces(
    root: &WidgetNode,
    query: &ElementQuery,
    surfaces: &[(String, String)],
) -> Vec<ElementSnapshot> {
    // Widget-local labels do not resolve aria-labelledby or popover anchors.
    // Match and report the same name the published tree exposes.
    let tree = AccessibilityTree::publish(root);
    let published = tree
        .nodes
        .iter()
        .map(|node| (node.id, &node.info))
        .collect();
    let mut found = Vec::new();
    let space = QuerySpace {
        surfaces,
        surface: None,
        scroll: (0.0, 0.0),
        opacity: 1.0,
    };
    collect(root, query, &published, true, space, &mut found);
    found
}

#[derive(Clone, Copy)]
struct QuerySpace<'a> {
    surfaces: &'a [(String, String)],
    surface: Option<&'a str>,
    scroll: (f32, f32),
    opacity: f32,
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

fn collect(
    node: &WidgetNode,
    query: &ElementQuery,
    published: &HashMap<NodeId, &AccessibilityInfo>,
    shown: bool,
    mut space: QuerySpace<'_>,
    found: &mut Vec<ElementSnapshot>,
) {
    let mut surface_root;
    let node = if (node.is_promoted_popover() || node.is_promoted_window())
        && promoted_surface_is_open(node)
    {
        // The parent surface marks this subtree hidden because it is
        // presented on a surface of its own; judge it as that surface does
        // while the child surface is open.
        surface_root = node.clone();
        surface_root.attributes.remove(Prop::Hidden);
        mesh_core_elements::normalize_accessibility(&mut surface_root);
        &surface_root
    } else {
        node
    };
    let shown = shown && node.computed_style.display != Display::None && !node.accessibility.hidden;
    if !shown && !query.hidden {
        return;
    }
    let info = published
        .get(&node.id)
        .copied()
        .unwrap_or(&node.accessibility);
    let name = info.label.as_deref().unwrap_or_default();
    if let Some(key) = node.mesh_key()
        && let Some((id, _)) = space.surfaces.iter().find(|(_, root)| key == root.as_str())
    {
        space.surface = Some(id);
        space.scroll = (0.0, 0.0);
    }
    space.opacity *= node.computed_style.opacity.clamp(0.0, 1.0);
    if node.mesh_key().is_some() && query.matches(node, name) {
        found.push(snapshot(node, info, shown, space));
    }
    if let Some(scroll) = node.scroll_metrics {
        space.scroll.0 += scroll.x;
        space.scroll.1 += scroll.y;
    }
    for child in node.children.iter() {
        collect(child, query, published, shown, space, found);
    }
}

fn snapshot(
    node: &WidgetNode,
    info: &AccessibilityInfo,
    shown: bool,
    space: QuerySpace<'_>,
) -> ElementSnapshot {
    let accessibility = &node.accessibility;
    let masked = node.is_masked_input();
    ElementSnapshot {
        key: node.mesh_key().unwrap_or_default().to_string(),
        tag: node.tag.clone(),
        role: role_name(node),
        name: info.label.clone().unwrap_or_default(),
        text: visible_text(node).join(" "),
        classes: classes(node).map(str::to_string).collect(),
        reference: node.attributes.get(Prop::Ref).cloned(),
        rect: Rect {
            x: node.layout.x - space.scroll.0,
            y: node.layout.y - space.scroll.1,
            width: node.layout.width,
            height: node.layout.height,
        },
        surface: space.surface.map(str::to_owned),
        visible: shown && accessibility.visible,
        opacity: (space.opacity * 1000.0).round() / 1000.0,
        focusable: accessibility.focusable,
        focused: accessibility.focused,
        disabled: accessibility.state.disabled,
        checked: accessibility.state.checked,
        expanded: info.state.expanded.or(accessibility.state.expanded),
        selected: accessibility.state.selected,
        pressed: accessibility.state.pressed,
        value: if masked {
            None
        } else {
            accessibility.state.value.clone()
        },
        attrs: node
            .attributes
            .iter()
            .filter(|(key, _)| {
                let name = key.as_str();
                !name.starts_with('_')
                    && !(masked && matches!(name, "value" | "aria-valuenow" | "aria-valuetext"))
            })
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
    fn scrolled_queries_reset_offsets_at_each_promoted_surface() {
        let element = |key: &str, x, y| {
            let mut node = WidgetNode::new("box");
            node.set_mesh_key(key);
            node.layout.x = 100.0;
            node.layout.y = 200.0;
            node.layout.width = 100.0;
            node.layout.height = 100.0;
            node.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
                x,
                y,
                ..Default::default()
            });
            node
        };
        let mut root = element("outer", 5.0, 90.0);
        let mut middle = element("middle", 3.5, 5.0);
        middle.children.push(element("content", 0.0, 0.0));
        let mut popup = element("popup", 0.0, 30.0);
        popup.children.push(element("inside", 0.0, 0.0));
        middle.children.push(popup);
        root.children.push(middle);
        mesh_core_elements::normalize_accessibility(&mut root);
        let surfaces = [("child".into(), "popup".into())];
        let found = query_surfaces(&root, &ElementQuery::default(), &surfaces);
        let position = |index: usize| {
            let item = &found[index];
            (item.surface.as_deref(), item.rect.x, item.rect.y)
        };
        assert_eq!(position(0), (None, 100.0, 200.0));
        assert_eq!(position(1), (None, 95.0, 110.0));
        assert_eq!(position(2), (None, 91.5, 105.0));
        assert_eq!(position(3), (Some("child"), 100.0, 200.0));
        assert_eq!(position(4), (Some("child"), 100.0, 170.0));
    }

    #[test]
    fn an_element_reports_its_opacity_through_its_ancestors() {
        let element = |key: &str, opacity| {
            let mut node = WidgetNode::new("box");
            node.set_mesh_key(key);
            node.computed_style.opacity = opacity;
            node
        };
        let mut root = element("panel", 0.5);
        let mut control = element("control", 0.4);
        control.children.push(element("glyph", 1.0));
        root.children.push(control);
        root.children.push(element("sibling", 1.0));
        mesh_core_elements::normalize_accessibility(&mut root);
        let found = query_all(&root, &ElementQuery::default());
        let opacity: Vec<_> = found.iter().map(|item| item.opacity).collect();
        assert_eq!(opacity, [0.5, 0.2, 0.2, 0.5]);
    }

    #[test]
    fn queries_resolve_label_and_trigger_references_without_reading_container_children() {
        let mut root = WidgetNode::new("column");
        let mut heading = WidgetNode::new("text");
        heading.attributes.insert(Prop::Content, "Files".into());
        heading.attributes.insert(Prop::Ref, "heading".into());
        root.children.push(heading);
        let mut trigger = WidgetNode::new("button");
        trigger.attributes.insert(Prop::AriaLabel, "Tools".into());
        trigger.attributes.insert(Prop::Ref, "tools".into());
        root.children.push(trigger);
        for (tag, name) in [("dialog", ""), ("menu", "Files"), ("popover", "Tools")] {
            let mut parent = WidgetNode::new(tag);
            parent.set_mesh_key(tag);
            if tag == "menu" {
                parent
                    .attributes
                    .insert(Prop::AriaLabelledby, "heading".into());
            }
            if tag == "popover" {
                parent.attributes.insert(Prop::Open, "true".into());
                parent.attributes.insert(Prop::AnchorRef, "tools".into());
            }
            let mut child = WidgetNode::new("text");
            child
                .attributes
                .insert(Prop::Content, "Inner content".into());
            parent.children.push(child);
            root.children.push(parent);
            mesh_core_elements::normalize_accessibility(&mut root);
            let found = query_all(
                &root,
                &ElementQuery {
                    tag: Some(tag.into()),
                    name: Some(name.into()),
                    ..ElementQuery::default()
                },
            );
            assert_eq!(found.len(), 1, "{tag}");
            assert_eq!(found[0].name, name);
            assert_eq!(found[0].text, "Inner content");
        }
    }

    #[test]
    fn masked_fields_omit_both_semantic_and_raw_values() {
        let mut node = WidgetNode::new("input");
        node.set_mesh_key("root/0");
        node.attributes.insert(Prop::Value, "sample".into());
        node.attributes.insert(Prop::AriaValuenow, "42".into());
        node.attributes
            .insert(Prop::AriaLabel, "Access code".into());
        node.accessibility.state.value = Some("sample".into());
        let public = query_all(&node, &ElementQuery::default());
        assert_eq!(public[0].value.as_deref(), Some("sample"));
        assert_eq!(public[0].attrs["value"], "sample");
        for (prop, value) in [(Prop::Type, "password"), (Prop::Masked, "true")] {
            node.attributes.insert(prop, value.into());
            let private = query_all(&node, &ElementQuery::default());
            assert_eq!(private[0].value, None);
            assert!(!private[0].attrs.contains_key("value"));
            assert!(!private[0].attrs.contains_key("aria-valuenow"));
            assert_eq!(private[0].attrs["aria-label"], "Access code");
            node.attributes.remove(prop);
        }
    }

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

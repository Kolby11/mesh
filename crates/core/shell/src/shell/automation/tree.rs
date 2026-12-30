//! JSON projection of a surface's semantic tree
//! (docs/spec/11-automation-ipc.md §3.1).

use super::protocol::RpcError;
use mesh_core_elements::{
    AccessibilityInfo, AccessibilityRole, AccessibilityTree, AccessibilityTreeNode, NodeId, Prop,
    WidgetNode, normalize_accessibility,
};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// Nodes one answer may hold; the rest is cut and reported as `truncated`.
pub(super) const MAX_NODES: usize = 4000;
const MAX_MATCHES: usize = 200;
const REF_SEPARATOR: &str = "::";

pub(super) fn node_ref(surface: &str, key: &str) -> String {
    format!("{surface}{REF_SEPARATOR}{key}")
}

pub(super) fn split_node_ref(node_ref: &str) -> Option<(&str, &str)> {
    node_ref
        .split_once(REF_SEPARATOR)
        .filter(|(surface, key)| !surface.is_empty() && !key.is_empty())
}

pub(super) fn is_masked(node: &WidgetNode) -> bool {
    node.is_masked_input()
}

/// One semantic node as a client sees it.
pub(super) struct SemanticNode {
    /// Stable for the node's retained lifetime; a node without one cannot be
    /// acted on.
    pub(super) key: Option<String>,
    pub(super) info: AccessibilityInfo,
    pub(super) name: String,
    pub(super) masked: bool,
    pub(super) editable: bool,
    bounds: [f32; 4],
    children: Vec<usize>,
}

impl SemanticNode {
    /// Whether the node carries something a compact tree must keep.
    fn is_significant(&self) -> bool {
        !matches!(self.info.role, AccessibilityRole::Region)
            || !self.name.is_empty()
            || self.info.activatable
            || self.info.focusable
            || !self.states().is_empty()
    }

    fn states(&self) -> Vec<&'static str> {
        let state = &self.info.state;
        [
            (self.info.focused, "focused"),
            (state.disabled, "disabled"),
            (state.checked == Some(true), "checked"),
            (state.checked == Some(false), "unchecked"),
            (state.expanded == Some(true), "expanded"),
            (state.expanded == Some(false), "collapsed"),
            (state.selected, "selected"),
            (state.pressed, "pressed"),
            (state.busy, "busy"),
            (state.invalid, "invalid"),
            (state.required, "required"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect()
    }

    pub(super) fn offers_click(&self) -> bool {
        self.info.activatable && !self.info.state.disabled
    }

    fn actions(&self) -> Vec<&'static str> {
        if self.key.is_none() || self.info.state.disabled {
            return Vec::new();
        }
        [
            (self.info.activatable, "click"),
            (self.info.focusable, "focus"),
            (self.editable && !self.masked, "set_value"),
        ]
        .into_iter()
        .filter_map(|(offered, name)| offered.then_some(name))
        .collect()
    }

    fn fields(&self, surface: &str, geometry: bool) -> Map<String, Value> {
        let mut fields = Map::new();
        if let Some(key) = &self.key {
            fields.insert("node_ref".into(), node_ref(surface, key).into());
        }
        fields.insert("role".into(), self.info.role.as_str().into());
        if !self.name.is_empty() {
            fields.insert("name".into(), self.name.clone().into());
        }
        if let Some(description) = self
            .info
            .description
            .as_ref()
            .filter(|text| !text.is_empty())
        {
            fields.insert("description".into(), description.clone().into());
        }
        if self.masked {
            fields.insert("masked".into(), true.into());
        } else if let Some(value) = &self.info.state.value {
            fields.insert("value".into(), value.clone().into());
            for (name, bound) in [
                ("value_min", self.info.state.value_min),
                ("value_max", self.info.state.value_max),
            ] {
                if let Some(bound) = bound {
                    fields.insert(name.into(), bound.into());
                }
            }
        }
        for (name, list) in [("states", self.states()), ("actions", self.actions())] {
            if !list.is_empty() {
                fields.insert(name.into(), json!(list));
            }
        }
        if let Some(shortcut) = &self.info.keyboard_shortcut {
            fields.insert("shortcut".into(), shortcut.clone().into());
        }
        if geometry {
            let [x, y, width, height] = self.bounds;
            fields.insert(
                "geometry".into(),
                json!({ "x": x, "y": y, "width": width, "height": height }),
            );
        }
        fields
    }
}

/// The semantic nodes of one surface, its open popovers and promoted windows.
pub(super) struct SurfaceTree {
    pub(super) surface: String,
    pub(super) module: String,
    nodes: Vec<SemanticNode>,
    roots: Vec<usize>,
}

impl SurfaceTree {
    /// `promoted` are subtrees presented on surfaces of their own, which the
    /// owner's semantic tree leaves out. `masked` names keys that must stay
    /// masked whatever the tree says now.
    pub(super) fn build(
        surface: &str,
        module: &str,
        root: &WidgetNode,
        promoted: &[&WidgetNode],
        masked: impl Fn(&str) -> bool,
    ) -> Self {
        let mut tree = Self {
            surface: surface.to_string(),
            module: module.to_string(),
            nodes: Vec::new(),
            roots: Vec::new(),
        };
        let mut published = HashSet::new();
        tree.append(root, &masked, &mut published);
        for subtree in promoted {
            if published.contains(&subtree.id) {
                continue;
            }
            let mut subtree = (*subtree).clone();
            subtree.attributes.remove(Prop::Hidden);
            normalize_accessibility(&mut subtree);
            tree.append(&subtree, &masked, &mut published);
        }
        tree
    }

    fn append(
        &mut self,
        root: &WidgetNode,
        masked: &impl Fn(&str) -> bool,
        published: &mut HashSet<NodeId>,
    ) {
        let mut widgets = HashMap::new();
        index_widgets(root, &mut widgets);
        let nodes = AccessibilityTree::publish(root).nodes;
        let offset = self.nodes.len();
        let positions: HashMap<NodeId, usize> = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id, offset + index))
            .collect();
        for node in &nodes {
            published.insert(node.id);
            if node.parent.is_none() {
                self.roots.push(positions[&node.id]);
            }
            let widget = widgets.get(&node.id).copied();
            let key = widget.and_then(WidgetNode::mesh_key).map(str::to_string);
            let mut info = node.info.clone();
            // A container that declares no name carries all the text inside it,
            // which its children say already. A root with a role may hold the
            // surface's own name.
            if is_container(&info.role)
                && (node.parent.is_some() || info.role == AccessibilityRole::Region)
                && !widget.is_some_and(declares_name)
            {
                info.label = None;
            }
            let children = node
                .children
                .iter()
                .filter_map(|child| positions.get(child).copied())
                .collect();
            self.nodes.push(SemanticNode {
                masked: widget.is_some_and(is_masked) || key.as_deref().is_some_and(masked),
                editable: matches!(
                    node.info.role,
                    AccessibilityRole::Slider
                        | AccessibilityRole::TextInput
                        | AccessibilityRole::Combobox
                ),
                name: accessible_name(node.id, &info, &nodes),
                key,
                info,
                bounds: [
                    node.bounds.x,
                    node.bounds.y,
                    node.bounds.width,
                    node.bounds.height,
                ],
                children,
            });
        }
    }

    pub(super) fn node(&self, key: &str) -> Option<&SemanticNode> {
        self.nodes
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
    }

    /// The nested tree. `budget` counts down across surfaces; compact trees
    /// replace an anonymous container by its children.
    pub(super) fn to_json(&self, geometry: bool, compact: bool, budget: &mut usize) -> Value {
        let mut children = Vec::new();
        for root in &self.roots {
            self.push_json(*root, geometry, compact, budget, &mut children);
        }
        json!({ "surface": self.surface, "module": self.module, "children": children })
    }

    fn push_json(
        &self,
        index: usize,
        geometry: bool,
        compact: bool,
        budget: &mut usize,
        out: &mut Vec<Value>,
    ) {
        let node = &self.nodes[index];
        if compact && !node.is_significant() {
            for child in &node.children {
                self.push_json(*child, geometry, compact, budget, out);
            }
            return;
        }
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let mut fields = node.fields(&self.surface, geometry);
        let mut children = Vec::new();
        for child in &node.children {
            // A control named by its own text repeats it in a label child.
            let repeats = compact
                && self.nodes[*child].children.is_empty()
                && matches!(self.nodes[*child].info.role, AccessibilityRole::Label)
                && self.nodes[*child].name == node.name;
            if !repeats {
                self.push_json(*child, geometry, compact, budget, &mut children);
            }
        }
        if !children.is_empty() {
            fields.insert("children".into(), children.into());
        }
        out.push(Value::Object(fields));
    }
}

fn index_widgets<'a>(node: &'a WidgetNode, out: &mut HashMap<NodeId, &'a WidgetNode>) {
    out.insert(node.id, node);
    for child in node.children.iter() {
        index_widgets(child, out);
    }
}

fn is_container(role: &AccessibilityRole) -> bool {
    matches!(
        role,
        AccessibilityRole::Region
            | AccessibilityRole::Dialog
            | AccessibilityRole::Toolbar
            | AccessibilityRole::TabList
            | AccessibilityRole::TabPanel
            | AccessibilityRole::List
            | AccessibilityRole::ListBox
            | AccessibilityRole::Menu
    )
}

fn declares_name(widget: &WidgetNode) -> bool {
    [Prop::Label, Prop::AriaLabel, Prop::AriaLabelledby]
        .into_iter()
        .any(|name| {
            widget
                .attributes
                .get(name)
                .is_some_and(|text| !text.is_empty())
        })
}

/// The node's label, else the text a control shows.
fn accessible_name(
    id: NodeId,
    info: &AccessibilityInfo,
    nodes: &[AccessibilityTreeNode],
) -> String {
    if let Some(label) = info.label.as_ref().filter(|label| !label.is_empty()) {
        return label.clone();
    }
    let names_itself_by_content = info.activatable
        || matches!(
            info.role,
            AccessibilityRole::Button
                | AccessibilityRole::MenuItem
                | AccessibilityRole::Tab
                | AccessibilityRole::Option
                | AccessibilityRole::Heading
        );
    if !names_itself_by_content {
        return String::new();
    }
    let mut texts = Vec::new();
    let mut open = vec![id];
    while let Some(id) = open.pop() {
        let Some(found) = nodes.iter().find(|node| node.id == id) else {
            continue;
        };
        if matches!(found.info.role, AccessibilityRole::Label)
            && let Some(label) = &found.info.label
        {
            texts.push(label.as_str());
        }
        open.extend(found.children.iter().rev());
    }
    texts.join(" ")
}

/// A `tree.find` query: space-separated conditions that must all hold.
#[derive(Debug, Default)]
pub(super) struct Query {
    conditions: Vec<Condition>,
}

#[derive(Debug)]
struct Condition {
    field: Field,
    contains: bool,
    value: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Field {
    Role,
    Name,
    Description,
    Value,
    State,
    Surface,
}

impl Query {
    pub(super) fn parse(text: &str) -> Result<Self, RpcError> {
        let mut conditions = Vec::new();
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let end = rest
                .find(|character: char| !character.is_ascii_alphabetic())
                .unwrap_or(rest.len());
            let (name, tail) = rest.split_at(end);
            let field = match name {
                "role" => Field::Role,
                "name" => Field::Name,
                "description" => Field::Description,
                "value" => Field::Value,
                "state" => Field::State,
                "surface" => Field::Surface,
                _ => {
                    return Err(RpcError::params(format!(
                        "query: expected role, name, description, value, state or surface at \"{rest}\""
                    )));
                }
            };
            let (contains, tail) = if let Some(tail) = tail.strip_prefix("~=") {
                (true, tail)
            } else if let Some(tail) = tail.strip_prefix('=') {
                (false, tail)
            } else {
                return Err(RpcError::params(format!(
                    "query: \"{name}\" needs \"=\" (exact) or \"~=\" (contains)"
                )));
            };
            let (value, tail) = if let Some(quoted) = tail.strip_prefix('"') {
                let Some((value, tail)) = quoted.split_once('"') else {
                    return Err(RpcError::params("query: a quoted value is not closed"));
                };
                (value, tail)
            } else {
                tail.split_at(tail.find(char::is_whitespace).unwrap_or(tail.len()))
            };
            conditions.push(Condition {
                field,
                contains,
                value: if contains {
                    value.to_lowercase()
                } else {
                    value.to_string()
                },
            });
            rest = tail.trim_start();
        }
        if conditions.is_empty() {
            return Err(RpcError::params("query must name at least one condition"));
        }
        Ok(Self { conditions })
    }

    pub(super) fn matches_surface(&self, surface: &str, module: &str) -> bool {
        self.conditions
            .iter()
            .filter(|condition| condition.field == Field::Surface)
            .all(|condition| condition.holds(surface) || condition.holds(module))
    }

    /// Append the matching nodes; `false` once the answer is full.
    pub(super) fn collect(&self, tree: &SurfaceTree, geometry: bool, out: &mut Vec<Value>) -> bool {
        for node in &tree.nodes {
            if !self
                .conditions
                .iter()
                .all(|condition| condition.matches(node))
            {
                continue;
            }
            if out.len() >= MAX_MATCHES {
                return false;
            }
            let mut fields = node.fields(&tree.surface, geometry);
            fields.insert("surface".into(), tree.surface.clone().into());
            out.push(Value::Object(fields));
        }
        true
    }
}

impl Condition {
    fn holds(&self, text: &str) -> bool {
        if self.contains {
            text.to_lowercase().contains(&self.value)
        } else {
            text == self.value
        }
    }

    fn matches(&self, node: &SemanticNode) -> bool {
        let optional = |text: &Option<String>| text.as_deref().is_some_and(|text| self.holds(text));
        match self.field {
            Field::Role => self.holds(node.info.role.as_str()),
            Field::Name => self.holds(&node.name),
            Field::Description => optional(&node.info.description),
            // Matching would reveal a masked value one guess at a time.
            Field::Value => !node.masked && optional(&node.info.state.value),
            Field::State => node.states().iter().any(|state| self.holds(state)),
            Field::Surface => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(tag: &str, id: NodeId, key: &str) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.id = id;
        node.set_mesh_key(key);
        node
    }

    fn panel() -> WidgetNode {
        let mut root = node("box", 1, "root");
        let mut row = node("row", 2, "root/0");
        let mut button = node("button", 3, "root/0/0");
        button.accessibility.activatable = true;
        button
            .event_handlers
            .insert("click".into(), "onClick".into());
        let mut text = node("text", 4, "root/0/0/0");
        text.attributes.insert(Prop::Content, "Volume up".into());
        button.children.push(text);
        row.children.push(button);
        let mut secret = node("input", 5, "root/0/1");
        secret.attributes.insert(Prop::Type, "password".into());
        secret.attributes.insert(Prop::Value, "hunter2".into());
        row.children.push(secret);
        root.children.push(row);
        normalize_accessibility(&mut root);
        root
    }

    fn tree(root: &WidgetNode, masked: impl Fn(&str) -> bool) -> SurfaceTree {
        SurfaceTree::build("@test/panel#main", "@test/panel", root, &[], masked)
    }

    #[test]
    fn a_password_never_leaves_in_a_tree_or_answers_a_query() {
        let tree = tree(&panel(), |_| false);
        for compact in [true, false] {
            let text = tree
                .to_json(true, compact, &mut MAX_NODES.clone())
                .to_string();
            assert!(!text.contains("hunter2"), "{text}");
            assert!(text.contains("\"masked\":true"), "{text}");
        }
        let mut found = Vec::new();
        Query::parse("value~=hunter")
            .unwrap()
            .collect(&tree, false, &mut found);
        assert!(found.is_empty());
        assert!(tree.node("root/0/1").unwrap().masked);
    }

    /// Every spelling the semantic tree treats as masked
    /// (docs/spec/09-accessibility.md §3) is masked here too.
    #[test]
    fn a_bare_masked_attribute_masks_like_a_password_type() {
        for spelling in ["", "true", "1"] {
            let mut root = panel();
            let field = &mut root.children[0].children[1];
            field.attributes.remove(Prop::Type);
            field.attributes.insert(Prop::Masked, spelling.into());
            normalize_accessibility(&mut root);
            let tree = tree(&root, |_| false);
            let node = tree.node("root/0/1").unwrap();
            assert!(node.masked, "masked={spelling:?}");
            assert!(!node.actions().contains(&"set_value"), "masked={spelling:?}");
            let text = tree
                .to_json(false, false, &mut MAX_NODES.clone())
                .to_string();
            assert!(text.contains("\"masked\":true"), "{text}");
            assert!(!text.contains("hunter2"), "{text}");
        }
        let mut root = panel();
        let field = &mut root.children[0].children[1];
        field.attributes.remove(Prop::Type);
        field.attributes.insert(Prop::Masked, "false".into());
        normalize_accessibility(&mut root);
        assert!(!tree(&root, |_| false).node("root/0/1").unwrap().masked);
    }

    #[test]
    fn a_field_once_masked_stays_masked_when_its_value_is_revealed() {
        let mut root = panel();
        root.children[0].children[1].attributes.remove(Prop::Type);
        let revealed = tree(&root, |key| key == "root/0/1");
        assert!(revealed.node("root/0/1").unwrap().masked);
        let text = revealed
            .to_json(false, false, &mut MAX_NODES.clone())
            .to_string();
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[test]
    fn a_compact_tree_keeps_controls_and_drops_anonymous_containers() {
        let tree = tree(&panel(), |_| false);
        let compact = tree.to_json(false, true, &mut MAX_NODES.clone());
        let first = &compact["children"][0];
        assert_eq!(first["role"], "button", "{compact}");
        assert_eq!(first["name"], "Volume up");
        assert_eq!(first["node_ref"], "@test/panel#main::root/0/0");
        assert!(first.get("children").is_none(), "{first}");
    }

    #[test]
    fn a_compact_tree_keeps_an_anonymous_container_that_has_a_state() {
        let mut root = panel();
        root.children[0]
            .attributes
            .insert(Prop::AriaBusy, "true".into());
        normalize_accessibility(&mut root);
        let compact = tree(&root, |_| false).to_json(false, true, &mut MAX_NODES.clone());
        let row = &compact["children"][0];
        assert_eq!(row["states"], json!(["busy"]), "{compact}");
        assert_eq!(row["children"][0]["role"], "button", "{compact}");
    }

    #[test]
    fn a_tree_stops_at_its_node_budget() {
        let mut budget = 2;
        tree(&panel(), |_| false).to_json(false, false, &mut budget);
        assert_eq!(budget, 0);
    }

    #[test]
    fn queries_combine_conditions_and_report_mistakes() {
        let tree = tree(&panel(), |_| false);
        let find = |query: &str| {
            let mut found = Vec::new();
            Query::parse(query)
                .unwrap()
                .collect(&tree, false, &mut found);
            found.len()
        };
        assert_eq!(find(r#"role=button name~="volume""#), 1);
        assert_eq!(find(r#"role=button name="Volume""#), 0);
        let query = Query::parse("surface=@test/panel role=button").unwrap();
        assert!(query.matches_surface("@test/panel#main", "@test/panel"));
        assert!(!query.matches_surface("@test/other", "@test/other"));
        for wrong in ["", "volume", "tag=button", "name", "name~=\"open"] {
            assert!(Query::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn node_refs_split_at_the_surface() {
        assert_eq!(
            split_node_ref("@mesh/a#b@DP-1::root/0::x"),
            Some(("@mesh/a#b@DP-1", "root/0::x"))
        );
        assert_eq!(split_node_ref("@mesh/a"), None);
        assert_eq!(split_node_ref("::x"), None);
    }
}

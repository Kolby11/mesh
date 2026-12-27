//! AccessKit projection of MESH semantic trees.
//!
//! [`AccessKitTreePublisher`] converts the semantic nodes of a surface's frame
//! snapshot, and of the subtrees that surface presents on promoted child
//! surfaces, into AccessKit nodes. It keeps a mirror of what the platform
//! adapter holds so each update names only the nodes that changed.
//!
//! A value that belongs to a masked input is never converted.

use accesskit::{
    Action, Invalid, Live, Node, NodeId as AccessKitNodeId, Orientation, Rect, Role, TextDirection,
    TextPosition, TextSelection, Toggled, Tree, TreeId, TreeUpdate,
};
use mesh_core_elements::{
    AccessibilityInfo, AccessibilityOrientation, AccessibilityRole, AccessibilityTree,
    AttributeMap, FrameNode, FrameSnapshot, LayoutRect, NodeId, Prop, SemanticChangeKind,
    SemanticField, StableNodeIdentity, WidgetNode, attributes_mask_text, normalize_accessibility,
};
use std::collections::{BTreeMap, HashMap};

/// Id of the window node that roots every published surface tree. Semantic
/// node ids are hashes of their keys, so the surface root keeps its own id
/// and sits below this one.
pub const ACCESSIBILITY_WINDOW_NODE: NodeId = NodeId::MAX;

/// Folded into a text input's id to name the run that carries its text.
const TEXT_RUN_ID_MIX: NodeId = 0x5445_5854_5F52_554E;

/// A subtree the owner presents on a child surface of its own. The owner's
/// semantic tree leaves it out; publishing it under the owner's window keeps
/// a popover part of the surface that opened it.
pub struct PromotedSubtree<'a> {
    /// The promoted node as it sits in the owner's live tree.
    pub root: &'a WidgetNode,
    /// Added to every bound in the subtree.
    pub offset: (f32, f32),
}

/// What one surface publishes: its frame, its open promoted subtrees and the
/// name of its window.
pub struct SemanticSource<'a> {
    pub snapshot: &'a FrameSnapshot,
    pub promoted: &'a [PromotedSubtree<'a>],
    pub window_label: &'a str,
}

/// Ids of the nodes one semantic node relates to.
#[derive(Default)]
struct Relations {
    labelled_by: Vec<NodeId>,
    described_by: Vec<NodeId>,
    controls: Vec<NodeId>,
    owns: Vec<NodeId>,
    details: Vec<NodeId>,
    error_message: Option<NodeId>,
    popup_for: Option<NodeId>,
    active_descendant: Option<NodeId>,
}

/// The mirror of one surface's published AccessKit tree.
#[derive(Debug, Default)]
pub struct AccessKitTreePublisher {
    main: HashMap<NodeId, Node>,
    promoted: HashMap<NodeId, Node>,
    /// Promoted subtree roots by the published node they hang under.
    attachments: BTreeMap<NodeId, Vec<NodeId>>,
    scroll_offsets: BTreeMap<NodeId, (f32, f32)>,
    window: Option<Node>,
    main_focus: Option<NodeId>,
    promoted_focus: Option<NodeId>,
    focus: NodeId,
    revision: Option<u64>,
    converted: usize,
}

enum MainStep {
    Unchanged,
    Changed,
    Rebuild,
}

impl AccessKitTreePublisher {
    pub fn new() -> Self {
        Self::default()
    }

    /// The complete tree, for an adapter that holds nothing.
    pub fn full_update(&mut self, source: &SemanticSource<'_>) -> TreeUpdate {
        *self = Self::default();
        self.update(source)
            .expect("an empty mirror always publishes its window")
    }

    /// The nodes that differ from the last update, or `None` when the
    /// published tree is current. A frame whose semantic diff holds only
    /// in-place changes converts those nodes and the descendants of any
    /// scroll viewport that moved. A structural frame, or one
    /// that skips a revision, converts the tree and still names only the
    /// nodes that differ. Promoted subtrees are converted on every call.
    pub fn incremental_update(&mut self, source: &SemanticSource<'_>) -> Option<TreeUpdate> {
        self.update(source)
    }

    /// Whether `id` is in the published tree, so a request naming it refers
    /// to something assistive technology was shown.
    pub fn contains(&self, id: NodeId) -> bool {
        self.main.contains_key(&id) || self.promoted.contains_key(&id)
    }

    /// Whether `id` was published offering `action`. A request for anything
    /// else names something assistive technology was never shown.
    pub fn offers(&self, id: NodeId, action: Action) -> bool {
        self.main
            .get(&id)
            .or_else(|| self.promoted.get(&id))
            .is_some_and(|node| node.supports_action(action))
    }

    /// The node holding focus in the published tree; the window when none does.
    pub fn focus(&self) -> NodeId {
        self.focus
    }

    /// Semantic nodes converted by the last update.
    pub fn converted_nodes(&self) -> usize {
        self.converted
    }

    fn update(&mut self, source: &SemanticSource<'_>) -> Option<TreeUpdate> {
        let snapshot = source.snapshot;
        let initial = self.window.is_none();
        self.converted = 0;
        let mut changed: Vec<(AccessKitNodeId, Node)> = Vec::new();

        let (promoted, attachments, promoted_focus) = if source.promoted.is_empty() {
            (HashMap::new(), BTreeMap::new(), None)
        } else {
            self.project_promoted(source)
        };
        let mut reproject: Vec<NodeId> = self
            .attachments
            .iter()
            .filter(|(parent, roots)| attachments.get(*parent) != Some(*roots))
            .map(|(parent, _)| *parent)
            .chain(
                attachments
                    .keys()
                    .filter(|parent| !self.attachments.contains_key(*parent))
                    .copied(),
            )
            .collect();

        for (id, node) in &promoted {
            if self.promoted.get(id) != Some(node) {
                changed.push((AccessKitNodeId(*id), node.clone()));
            }
        }
        // Relations of the owner's nodes may name promoted ones.
        self.promoted = promoted;
        self.promoted_focus = promoted_focus;

        let step = match self.revision {
            Some(previous) if previous == snapshot.revision() => MainStep::Unchanged,
            Some(previous)
                if previous.checked_add(1) == Some(snapshot.revision())
                    && diff_is_in_place(snapshot) =>
            {
                MainStep::Changed
            }
            _ => MainStep::Rebuild,
        };
        let offsets = snapshot.scroll_offsets();
        if self.scroll_offsets != *offsets {
            if matches!(step, MainStep::Changed) {
                let moved = self
                    .scroll_offsets
                    .iter()
                    .filter(|(id, offset)| offsets.get(*id) != Some(*offset))
                    .map(|(id, _)| id)
                    .chain(
                        offsets
                            .keys()
                            .filter(|id| !self.scroll_offsets.contains_key(*id)),
                    );
                for &owner in moved {
                    if let Some(node) = snapshot.node_by_id(owner) {
                        collect_scrolled_children(snapshot, node, &mut reproject);
                    }
                }
            }
            self.scroll_offsets.clone_from(offsets);
        }
        let in_place = match step {
            MainStep::Unchanged => true,
            MainStep::Changed => self.apply_in_place_changes(snapshot, &attachments, &mut changed),
            MainStep::Rebuild => false,
        };
        if in_place {
            reproject.sort_unstable();
            reproject.dedup();
            for id in reproject {
                if id != ACCESSIBILITY_WINDOW_NODE {
                    self.convert_main_into_mirror(snapshot, id, &attachments, &mut changed);
                }
            }
        } else {
            // Nodes an abandoned in-place pass already moved into the mirror
            // stay in `changed`; the rebuild finds them equal.
            self.rebuild_main(snapshot, &attachments, &mut changed);
        }

        self.attachments = attachments;
        self.revision = Some(snapshot.revision());

        let window = self.window_node(source);
        if self.window.as_ref() != Some(&window) {
            changed.push((AccessKitNodeId(ACCESSIBILITY_WINDOW_NODE), window.clone()));
            self.window = Some(window);
        }

        let focus = self
            .promoted_focus
            .or(self.main_focus)
            .filter(|id| self.contains(*id))
            .unwrap_or(ACCESSIBILITY_WINDOW_NODE);
        if changed.is_empty() && focus == self.focus && !initial {
            return None;
        }
        self.focus = focus;
        Some(TreeUpdate {
            nodes: changed,
            tree: initial.then(|| {
                let mut tree = Tree::new(AccessKitNodeId(ACCESSIBILITY_WINDOW_NODE));
                tree.toolkit_name = Some("MESH".to_string());
                tree.toolkit_version = Some(env!("CARGO_PKG_VERSION").to_string());
                tree
            }),
            tree_id: TreeId::ROOT,
            focus: AccessKitNodeId(focus),
        })
    }

    fn window_node(&self, source: &SemanticSource<'_>) -> Node {
        let mut window = Node::new(Role::Window);
        if !source.window_label.is_empty() {
            window.set_label(source.window_label);
        }
        let root = source.snapshot.root();
        let mut children = Vec::new();
        if root.semantic().is_some() {
            children.push(AccessKitNodeId(root.id()));
        }
        if let Some(roots) = self.attachments.get(&ACCESSIBILITY_WINDOW_NODE) {
            children.extend(roots.iter().copied().map(AccessKitNodeId));
        }
        window.set_children(children);
        window
    }

    /// Convert the nodes the frame's semantic diff names. Returns `false`
    /// when the diff does not describe the mirror after all.
    fn apply_in_place_changes(
        &mut self,
        snapshot: &FrameSnapshot,
        attachments: &BTreeMap<NodeId, Vec<NodeId>>,
        changed: &mut Vec<(AccessKitNodeId, Node)>,
    ) -> bool {
        for change in snapshot.semantic_diff().changes() {
            let Some(node) = snapshot.node(&change.identity) else {
                return false;
            };
            let id = node.id();
            let Some(semantic) = node.semantic() else {
                return false;
            };
            if !self.main.contains_key(&id) {
                return false;
            }
            if semantic.info.focused {
                self.main_focus = Some(id);
            } else if self.main_focus == Some(id) {
                self.main_focus = None;
            }
            self.convert_main_into_mirror(snapshot, id, attachments, changed);
        }
        true
    }

    fn rebuild_main(
        &mut self,
        snapshot: &FrameSnapshot,
        attachments: &BTreeMap<NodeId, Vec<NodeId>>,
        changed: &mut Vec<(AccessKitNodeId, Node)>,
    ) {
        let mut main = HashMap::with_capacity(self.main.len());
        self.main_focus = None;
        for node in snapshot.nodes() {
            let Some(semantic) = node.semantic() else {
                continue;
            };
            if semantic.info.focused {
                self.main_focus = Some(node.id());
            }
            self.converted += 1;
            for (id, converted) in
                convert_frame_node(snapshot, node.id(), attachments, &self.promoted)
            {
                if self.main.get(&id) != Some(&converted) {
                    changed.push((AccessKitNodeId(id), converted.clone()));
                }
                main.insert(id, converted);
            }
        }
        self.main = main;
    }

    fn convert_main_into_mirror(
        &mut self,
        snapshot: &FrameSnapshot,
        id: NodeId,
        attachments: &BTreeMap<NodeId, Vec<NodeId>>,
        changed: &mut Vec<(AccessKitNodeId, Node)>,
    ) {
        self.converted += 1;
        let converted = convert_frame_node(snapshot, id, attachments, &self.promoted);
        let run = id ^ TEXT_RUN_ID_MIX;
        if !converted.iter().any(|(converted_id, _)| *converted_id == run)
            && !snapshot_publishes(snapshot, run)
        {
            self.main.remove(&run);
        }
        for (id, node) in converted {
            if self.main.get(&id) != Some(&node) {
                changed.push((AccessKitNodeId(id), node.clone()));
                self.main.insert(id, node);
            }
        }
    }

    /// Project every promoted subtree afresh: nothing records which of its
    /// nodes changed, because the owner's semantic diff leaves the subtree out.
    fn project_promoted(
        &mut self,
        source: &SemanticSource<'_>,
    ) -> (
        HashMap<NodeId, Node>,
        BTreeMap<NodeId, Vec<NodeId>>,
        Option<NodeId>,
    ) {
        let snapshot = source.snapshot;
        let mut nodes = HashMap::new();
        let mut attachments: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
        let mut focus = None;
        for subtree in source.promoted {
            let root_id = subtree.root.id;
            let Some(frame_root) = snapshot.node_by_id(root_id) else {
                continue;
            };
            // Still part of the owner's own semantic tree, so already published.
            if frame_root.semantic().is_some() {
                continue;
            }
            let mut root = subtree.root.clone();
            root.attributes.remove(Prop::Hidden);
            normalize_accessibility(&mut root);
            let tree = AccessibilityTree::publish(&root);
            if tree.nodes.first().map(|node| node.id) != Some(root_id) {
                continue;
            }
            let trigger = snapshot.popover_trigger(root_id);
            let mut attributes = HashMap::new();
            collect_attributes(&root, &mut attributes);
            if tree
                .nodes
                .iter()
                .any(|node| nodes.contains_key(&node.id) || snapshot_publishes(snapshot, node.id))
            {
                continue;
            }
            for node in &tree.nodes {
                self.converted += 1;
                if node.info.focused {
                    focus = Some(node.id);
                }
                let relations = Relations {
                    labelled_by: node.relationships.labelled_by.clone(),
                    described_by: node.relationships.described_by.clone(),
                    controls: node.relationships.controls.clone(),
                    owns: node.relationships.owns.clone(),
                    details: node.relationships.details.clone(),
                    error_message: node.relationships.error_message.first().copied(),
                    popup_for: node.relationships.popover_trigger.or_else(|| {
                        (node.id == root_id)
                            .then(|| trigger.filter(|trigger| trigger.semantic().is_some()))
                            .flatten()
                            .map(FrameNode::id)
                    }),
                    active_descendant: node.relationships.active_descendant,
                };
                let mut info = node.info.clone();
                if node.id == root_id && info.label.is_none() {
                    info.label = trigger
                        .and_then(FrameNode::semantic)
                        .and_then(|trigger| trigger.info.label.clone());
                }
                let mut bounds = surface_bounds(snapshot, root_id, node.id, node.bounds);
                bounds.x += subtree.offset.0;
                bounds.y += subtree.offset.1;
                for (id, converted) in convert_node(
                    node.id,
                    &info,
                    bounds,
                    node.children.clone(),
                    &relations,
                    attributes.get(&node.id).copied(),
                ) {
                    nodes.insert(id, converted);
                }
            }
            let mut parent = frame_root.parent();
            let attach_to = loop {
                match parent.and_then(|identity| snapshot.node(identity)) {
                    Some(node) if node.semantic().is_some() => break node.id(),
                    Some(node) => parent = node.parent(),
                    None => break ACCESSIBILITY_WINDOW_NODE,
                }
            };
            attachments.entry(attach_to).or_default().push(root_id);
        }
        (nodes, attachments, focus)
    }
}

fn snapshot_publishes(snapshot: &FrameSnapshot, id: NodeId) -> bool {
    snapshot
        .node_by_id(id)
        .is_some_and(|node| node.semantic().is_some())
}

fn collect_attributes<'a>(node: &'a WidgetNode, out: &mut HashMap<NodeId, &'a AttributeMap>) {
    out.insert(node.id, &node.attributes);
    for child in node.children.iter() {
        collect_attributes(child, out);
    }
}

/// Whether every change in the frame's diff keeps the node set and the
/// parent/child lists of the previous frame.
fn diff_is_in_place(snapshot: &FrameSnapshot) -> bool {
    snapshot.semantic_diff().changes().iter().all(|change| {
        change.kind == SemanticChangeKind::Updated
            && !change
                .fields
                .iter()
                .any(|field| matches!(field, SemanticField::Tree | SemanticField::Visibility))
    })
}

fn collect_scrolled_children(snapshot: &FrameSnapshot, parent: &FrameNode, out: &mut Vec<NodeId>) {
    let Some(semantic) = parent.semantic() else {
        return;
    };
    for identity in &semantic.children {
        if let Some(child) = snapshot.node(identity) {
            out.push(child.id());
            collect_scrolled_children(snapshot, child, out);
        }
    }
}

// A viewport moves its content, never its own box. A promoted subtree starts
// a new coordinate space even when its trigger is inside a scrolling list.
fn surface_bounds(
    snapshot: &FrameSnapshot,
    root: NodeId,
    id: NodeId,
    mut bounds: LayoutRect,
) -> LayoutRect {
    let offsets = snapshot.scroll_offsets();
    if offsets.is_empty() || id == root {
        return bounds;
    }
    let mut node = snapshot.node_by_id(id);
    while let Some(parent) = node
        .and_then(FrameNode::parent)
        .and_then(|id| snapshot.node(id))
    {
        if let Some(&(x, y)) = offsets.get(&parent.id()) {
            bounds.x -= x;
            bounds.y -= y;
        }
        if parent.id() == root {
            break;
        }
        node = Some(parent);
    }
    bounds
}

fn convert_frame_node(
    snapshot: &FrameSnapshot,
    id: NodeId,
    attachments: &BTreeMap<NodeId, Vec<NodeId>>,
    promoted: &HashMap<NodeId, Node>,
) -> Vec<(NodeId, Node)> {
    let Some(node) = snapshot.node_by_id(id) else {
        return Vec::new();
    };
    let Some(semantic) = node.semantic() else {
        return Vec::new();
    };
    let published = |identity: &StableNodeIdentity| {
        snapshot
            .node(identity)
            .filter(|node| node.semantic().is_some())
            .map(|node| node.id())
    };
    let ids = |identities: &[StableNodeIdentity]| -> Vec<NodeId> {
        identities.iter().filter_map(published).collect()
    };
    let published_anywhere = |identity: &StableNodeIdentity| {
        let node = snapshot.node(identity)?;
        (node.semantic().is_some() || promoted.contains_key(&node.id())).then(|| node.id())
    };
    let mut children = ids(&semantic.children);
    if let Some(roots) = attachments.get(&id) {
        children.extend(roots.iter().copied());
    }
    let relationships = &semantic.relationships;
    let relations = Relations {
        labelled_by: ids(&relationships.labelled_by),
        described_by: ids(&relationships.described_by),
        controls: relationships
            .controls
            .iter()
            .filter_map(published_anywhere)
            .collect(),
        owns: ids(&relationships.owns),
        details: ids(&relationships.details),
        error_message: relationships.error_message.first().and_then(published),
        popup_for: relationships.popover_trigger.as_ref().and_then(published),
        active_descendant: relationships
            .active_descendant
            .as_ref()
            .and_then(published_anywhere),
    };
    convert_node(
        id,
        &semantic.info,
        surface_bounds(snapshot, snapshot.root().id(), id, semantic.bounds),
        children,
        &relations,
        Some(node.attributes()),
    )
}

fn attribute_is_true(attributes: Option<&AttributeMap>, prop: Prop) -> bool {
    attributes
        .and_then(|attributes| attributes.get(prop))
        .is_some_and(|value| value != "false")
}

fn holds_text(role: &AccessibilityRole) -> bool {
    matches!(
        role,
        AccessibilityRole::TextInput | AccessibilityRole::Combobox
    )
}

/// Convert one semantic node. A text input that may publish its text also
/// yields the text run that carries it.
fn convert_node(
    id: NodeId,
    info: &AccessibilityInfo,
    bounds: LayoutRect,
    mut children: Vec<NodeId>,
    relations: &Relations,
    attributes: Option<&AttributeMap>,
) -> Vec<(NodeId, Node)> {
    let text_input = holds_text(&info.role);
    let masked = text_input && attributes.is_some_and(attributes_mask_text);
    let mut node = Node::new(role_for(info, masked, attributes));
    apply_info(&mut node, info, masked, attributes);
    apply_relations(&mut node, relations);
    node.set_bounds(Rect {
        x0: bounds.x as f64,
        y0: bounds.y as f64,
        x1: (bounds.x + bounds.width) as f64,
        y1: (bounds.y + bounds.height) as f64,
    });

    let mut converted = Vec::with_capacity(2);
    let run_id = id ^ TEXT_RUN_ID_MIX;
    if text_input && !masked && !children.contains(&run_id) {
        children.push(run_id);
        let text = info.state.value.as_deref().unwrap_or_default();
        converted.push((run_id, text_run(text, bounds)));
        node.add_action(Action::SetTextSelection);
        if let Some(caret) = info.caret {
            let position = |byte: usize| TextPosition {
                node: AccessKitNodeId(run_id),
                character_index: text
                    .char_indices()
                    .take_while(|(start, _)| *start < byte)
                    .count(),
            };
            node.set_text_selection(TextSelection {
                anchor: position(caret.anchor),
                focus: position(caret.focus),
            });
        }
    }
    if !children.is_empty() {
        node.set_children(children.into_iter().map(AccessKitNodeId).collect::<Vec<_>>());
    }
    converted.push((id, node));
    converted
}

/// Names, values, states and actions. Semantic fields added to
/// `AccessibilityInfo` are published from here.
fn apply_info(
    node: &mut Node,
    info: &AccessibilityInfo,
    masked: bool,
    attributes: Option<&AttributeMap>,
) {
    let state = &info.state;
    if let Some(label) = info.label.as_deref() {
        node.set_label(label);
    }
    if let Some(description) = info.description.as_deref() {
        node.set_description(description);
    }
    if let Some(shortcut) = info.keyboard_shortcut.as_deref() {
        node.set_keyboard_shortcut(shortcut);
    }
    if let Some(size) = info.set_size {
        node.set_size_of_set(size as usize);
    }
    if let Some(position) = info.position_in_set {
        node.set_position_in_set(position as usize);
    }
    if let Some(orientation) = info.orientation {
        node.set_orientation(match orientation {
            AccessibilityOrientation::Horizontal => Orientation::Horizontal,
            AccessibilityOrientation::Vertical => Orientation::Vertical,
        });
    }
    if let Some(level) = info.level {
        node.set_level(usize::from(level));
    }
    match info.role {
        AccessibilityRole::Alert => node.set_live(Live::Assertive),
        AccessibilityRole::Status => node.set_live(Live::Polite),
        _ => {}
    }

    let ranged = matches!(
        info.role,
        AccessibilityRole::Slider | AccessibilityRole::ProgressBar
    );
    if !masked {
        if let Some(value) = state.value.as_deref() {
            node.set_value(value);
            if (ranged || state.value_min.is_some() || state.value_max.is_some())
                && let Ok(number) = value.trim().parse::<f64>()
                && number.is_finite()
            {
                node.set_numeric_value(number);
            }
        }
        if let Some(placeholder) = attributes
            .and_then(|attributes| attributes.get(Prop::Placeholder))
            .filter(|placeholder| !placeholder.is_empty())
        {
            node.set_placeholder(placeholder.as_str());
        }
    }
    if let Some(min) = state.value_min {
        node.set_min_numeric_value(f64::from(min));
    }
    if let Some(max) = state.value_max {
        node.set_max_numeric_value(f64::from(max));
    }
    if let Some(step) = attributes
        .and_then(|attributes| attributes.get(Prop::Step))
        .and_then(|step| step.trim().parse::<f64>().ok())
        .filter(|step| step.is_finite() && *step > 0.0)
    {
        node.set_numeric_value_step(step);
    }

    if state.disabled {
        node.set_disabled();
    }
    if state.busy {
        node.set_busy();
    }
    if state.invalid {
        node.set_invalid(Invalid::True);
    }
    if state.required {
        node.set_required();
    }
    if attribute_is_true(attributes, Prop::Readonly) {
        node.set_read_only();
    }
    let toggleable = attributes.is_some_and(|attributes| {
        attributes.contains_key(Prop::AriaPressed) || attributes.contains_key(Prop::Pressed)
    });
    if attribute_is_true(attributes, Prop::Indeterminate) {
        node.set_toggled(Toggled::Mixed);
    } else if let Some(checked) = state
        .checked
        .or((state.pressed || toggleable).then_some(state.pressed))
    {
        node.set_toggled(if checked { Toggled::True } else { Toggled::False });
    }
    if let Some(expanded) = state.expanded {
        node.set_expanded(expanded);
    }
    // AccessKit reads a present `selected` as "selectable", so only items of
    // a selection container say that they are not selected.
    if state.selected
        || matches!(
            info.role,
            AccessibilityRole::Tab
                | AccessibilityRole::ListItem
                | AccessibilityRole::MenuItem
                | AccessibilityRole::Option
        )
    {
        node.set_selected(state.selected);
    }

    if info.focusable {
        node.add_action(Action::Focus);
    }
    if state.disabled {
        return;
    }
    // Activation runs the node's own handler; without one a press would be
    // accepted and do nothing, so none is offered.
    if info.activatable {
        node.add_action(Action::Click);
        if let Some(expanded) = state.expanded {
            node.add_action(if expanded {
                Action::Collapse
            } else {
                Action::Expand
            });
        }
    }
    match info.role {
        AccessibilityRole::Slider => {
            node.add_action(Action::SetValue);
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
        }
        AccessibilityRole::TextInput | AccessibilityRole::Combobox
            if !attribute_is_true(attributes, Prop::Readonly) =>
        {
            node.add_action(Action::SetValue);
            node.add_action(Action::ReplaceSelectedText);
        }
        _ => {}
    }
    if info.focusable {
        node.add_action(Action::ScrollIntoView);
    }
}

fn apply_relations(node: &mut Node, relations: &Relations) {
    let ids = |ids: &[NodeId]| ids.iter().copied().map(AccessKitNodeId).collect::<Vec<_>>();
    if !relations.controls.is_empty() {
        node.set_controls(ids(&relations.controls));
    }
    if !relations.described_by.is_empty() {
        node.set_described_by(ids(&relations.described_by));
    }
    if !relations.labelled_by.is_empty() {
        node.set_labelled_by(ids(&relations.labelled_by));
    }
    if !relations.owns.is_empty() {
        node.set_owns(ids(&relations.owns));
    }
    if !relations.details.is_empty() {
        node.set_details(ids(&relations.details));
    }
    if let Some(error_message) = relations.error_message {
        node.set_error_message(AccessKitNodeId(error_message));
    }
    if let Some(trigger) = relations.popup_for {
        node.set_popup_for(AccessKitNodeId(trigger));
    }
    if let Some(active) = relations.active_descendant {
        node.set_active_descendant(AccessKitNodeId(active));
    }
}

/// The run AT-SPI's text interface reads an input's content from.
fn text_run(text: &str, bounds: LayoutRect) -> Node {
    let mut run = Node::new(Role::TextRun);
    run.set_value(text);
    run.set_text_direction(TextDirection::LeftToRight);
    run.set_character_lengths(
        text.chars()
            .map(|character| character.len_utf8() as u8)
            .collect::<Vec<_>>(),
    );
    // Word starts are `u8` character indices, so words past the 255th
    // character of a run read as one.
    let mut word_starts = Vec::new();
    let mut in_gap = false;
    for (index, character) in text.chars().enumerate() {
        let gap = character.is_whitespace();
        if in_gap && !gap && let Ok(index) = u8::try_from(index) {
            word_starts.push(index);
        }
        in_gap = gap;
    }
    run.set_word_starts(word_starts);
    run.set_bounds(Rect {
        x0: bounds.x as f64,
        y0: bounds.y as f64,
        x1: (bounds.x + bounds.width) as f64,
        y1: (bounds.y + bounds.height) as f64,
    });
    run
}

fn role_for(info: &AccessibilityInfo, masked: bool, attributes: Option<&AttributeMap>) -> Role {
    match &info.role {
        AccessibilityRole::Button => Role::Button,
        AccessibilityRole::Slider => Role::Slider,
        AccessibilityRole::Label => Role::Label,
        AccessibilityRole::TextInput if masked => Role::PasswordInput,
        AccessibilityRole::TextInput if attribute_is_true(attributes, Prop::Multiline) => {
            Role::MultilineTextInput
        }
        AccessibilityRole::TextInput => Role::TextInput,
        AccessibilityRole::Checkbox => Role::CheckBox,
        AccessibilityRole::Switch => Role::Switch,
        // Every layout box is a region; only a named one is a landmark worth
        // announcing.
        AccessibilityRole::Region if info.label.is_none() => Role::GenericContainer,
        AccessibilityRole::Region => Role::Region,
        AccessibilityRole::List => Role::List,
        AccessibilityRole::ListItem => Role::ListItem,
        // An image without a name is decoration; announcing it is noise.
        AccessibilityRole::Image if info.label.is_none() => Role::GenericContainer,
        AccessibilityRole::Image => Role::Image,
        AccessibilityRole::Toolbar => Role::Toolbar,
        AccessibilityRole::Menu => Role::Menu,
        AccessibilityRole::MenuItem => Role::MenuItem,
        AccessibilityRole::Dialog => Role::Dialog,
        AccessibilityRole::Alert => Role::Alert,
        AccessibilityRole::Status => Role::Status,
        AccessibilityRole::ProgressBar => Role::ProgressIndicator,
        AccessibilityRole::Tab => Role::Tab,
        AccessibilityRole::TabList => Role::TabList,
        AccessibilityRole::TabPanel => Role::TabPanel,
        AccessibilityRole::Separator => Role::Splitter,
        AccessibilityRole::Heading => Role::Heading,
        AccessibilityRole::Combobox => Role::EditableComboBox,
        AccessibilityRole::ListBox => Role::ListBox,
        AccessibilityRole::Option => Role::ListBoxOption,
        AccessibilityRole::Radio => Role::RadioButton,
        AccessibilityRole::RadioGroup => Role::RadioGroup,
        AccessibilityRole::Custom(name) => match name.as_str() {
            "group" => Role::Group,
            "link" => Role::Link,
            "tooltip" => Role::Tooltip,
            "navigation" => Role::Navigation,
            "main" => Role::Main,
            "banner" => Role::Banner,
            "search" => Role::Search,
            "form" => Role::Form,
            "note" => Role::Note,
            "complementary" => Role::Complementary,
            "contentinfo" => Role::ContentInfo,
            "log" => Role::Log,
            "timer" => Role::Timer,
            "grid" => Role::Grid,
            "row" => Role::Row,
            "cell" => Role::Cell,
            "gridcell" => Role::GridCell,
            "columnheader" => Role::ColumnHeader,
            "rowheader" => Role::RowHeader,
            "table" => Role::Table,
            "tree" => Role::Tree,
            "treeitem" => Role::TreeItem,
            "article" => Role::Article,
            "figure" => Role::Figure,
            _ => Role::GenericContainer,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit_consumer::Tree as ConsumerTree;
    use mesh_core_elements::style::Dimension;
    use mesh_core_elements::{LayoutRect, NodeState, Prop, WidgetNode};
    use std::collections::HashSet;

    fn node(tag: &str, id: NodeId) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        if matches!(tag, "button" | "checkbox") {
            node.event_handlers.insert(
                "click".into(),
                mesh_core_elements::HandlerTarget::Root("press".into()),
            );
        }
        node.id = id;
        node.set_mesh_key(format!("k{id}"));
        node.layout = LayoutRect {
            x: id as f32,
            y: 2.0,
            width: 30.0,
            height: 12.0,
        };
        node.computed_style.width = Dimension::Px(30.0);
        node.computed_style.height = Dimension::Px(12.0);
        node
    }

    fn text(id: NodeId, content: &str) -> WidgetNode {
        let mut text = node("text", id);
        text.attributes.insert(Prop::Content, content.into());
        text
    }

    fn source<'a>(snapshot: &'a FrameSnapshot) -> SemanticSource<'a> {
        SemanticSource {
            snapshot,
            promoted: &[],
            window_label: "Panel",
        }
    }

    /// What an assistive technology holds: the consumer tree every update is
    /// applied to. It panics on an update that names a missing node, a
    /// duplicate child or an unknown focus.
    struct Consumer(ConsumerTree);

    impl Consumer {
        fn new(update: TreeUpdate) -> Self {
            Self(ConsumerTree::new(update, true))
        }

        fn apply(&mut self, update: TreeUpdate) {
            self.0.update_and_process_changes(update, &mut NoChanges);
        }

        fn ids(&self) -> HashSet<u64> {
            fn walk(node: accesskit_consumer::Node<'_>, ids: &mut HashSet<u64>) {
                ids.insert(node.locate().0.0);
                for child in node.children() {
                    walk(child, ids);
                }
            }
            let mut ids = HashSet::new();
            walk(self.0.state().root(), &mut ids);
            ids
        }

        fn focus(&self) -> u64 {
            self.0.state().focus().map_or(0, |node| node.locate().0.0)
        }
    }

    struct NoChanges;
    impl accesskit_consumer::TreeChangeHandler for NoChanges {
        fn node_added(&mut self, _node: &accesskit_consumer::Node) {}
        fn node_updated(&mut self, _old: &accesskit_consumer::Node, _new: &accesskit_consumer::Node) {}
        fn focus_moved(
            &mut self,
            _old: Option<&accesskit_consumer::Node>,
            _new: Option<&accesskit_consumer::Node>,
        ) {
        }
        fn node_removed(&mut self, _node: &accesskit_consumer::Node) {}
    }

    fn find(update: &TreeUpdate, id: NodeId) -> &Node {
        update
            .nodes
            .iter()
            .find(|(node_id, _)| *node_id == AccessKitNodeId(id))
            .map(|(_, node)| node)
            .unwrap_or_else(|| panic!("node {id} is in the update"))
    }

    fn updated_ids(update: &TreeUpdate) -> HashSet<u64> {
        update.nodes.iter().map(|(id, _)| id.0).collect()
    }

    fn bar() -> WidgetNode {
        let mut root = node("box", 10);
        root.accessibility.role = AccessibilityRole::Toolbar;
        let mut button = node("button", 11);
        button.children.push(text(12, "Open audio controls"));
        root.children.push(button);
        let mut slider = node("slider", 13);
        slider.attributes.insert(Prop::Value, "42".into());
        slider.attributes.insert(Prop::Min, "0".into());
        slider.attributes.insert(Prop::Max, "100".into());
        root.children.push(slider);
        root
    }

    #[test]
    fn full_update_roots_the_surface_under_a_named_window() {
        let root = bar();
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();

        let update = publisher.full_update(&source(&snapshot));

        let tree = update.tree.as_ref().expect("a full update names its tree");
        assert_eq!(tree.root, AccessKitNodeId(ACCESSIBILITY_WINDOW_NODE));
        assert_eq!(tree.toolkit_name.as_deref(), Some("MESH"));
        assert_eq!(update.focus, AccessKitNodeId(ACCESSIBILITY_WINDOW_NODE));
        let window = find(&update, ACCESSIBILITY_WINDOW_NODE);
        assert_eq!(window.role(), Role::Window);
        assert_eq!(window.label(), Some("Panel"));
        assert_eq!(window.children(), &[AccessKitNodeId(10)]);
        assert_eq!(find(&update, 10).role(), Role::Toolbar);
        let button = find(&update, 11);
        assert_eq!(button.role(), Role::Button);
        assert_eq!(button.label(), Some("Open audio controls"));
        assert!(button.supports_action(Action::Focus));
        assert!(button.supports_action(Action::Click));
        let slider = find(&update, 13);
        assert_eq!(slider.role(), Role::Slider);
        assert_eq!(slider.numeric_value(), Some(42.0));
        assert_eq!(slider.min_numeric_value(), Some(0.0));
        assert_eq!(slider.max_numeric_value(), Some(100.0));
        assert!(slider.supports_action(Action::SetValue));
        assert!(slider.supports_action(Action::Increment));
        let bounds = button.bounds().expect("bounds");
        assert_eq!((bounds.x0, bounds.y0, bounds.x1, bounds.y1), (11.0, 2.0, 41.0, 14.0));

        let consumer = Consumer::new(update);
        assert_eq!(
            consumer.ids(),
            HashSet::from([ACCESSIBILITY_WINDOW_NODE, 10, 11, 12, 13])
        );
    }

    #[test]
    fn hidden_nodes_and_their_names_stay_out_of_the_tree() {
        let mut root = node("box", 20);
        let mut button = node("button", 21);
        let mut hidden = text(22, "Hidden name");
        hidden.attributes.insert(Prop::AriaHidden, "true".into());
        button.children.push(hidden);
        button.children.push(text(23, "Visible name"));
        root.children.push(button);
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();

        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));

        assert_eq!(find(&update, 21).label(), Some("Visible name"));
        assert_eq!(find(&update, 21).children(), &[AccessKitNodeId(23)]);
        assert!(!updated_ids(&update).contains(&22));
    }

    #[test]
    fn the_caret_and_selection_are_published_in_characters_and_never_for_a_password() {
        let mut root = node("box", 60);
        let mut input = node("input", 61);
        input.attributes.insert(Prop::AriaLabel, "Name".into());
        input.attributes.insert(Prop::Value, "žaba skáče".into());
        input.state.set(NodeState::FOCUSED, true);
        // Selected backwards from after "žaba" to after "ž".
        input.input_cursor = Some("ž".len());
        input.input_selection = Some(("ž".len(), "žaba".len()));
        root.children.push(input);
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));
        let input = find(&update, 61);
        let selection = input.text_selection().expect("the selection is published");
        assert_eq!(selection.anchor.character_index, 4);
        assert_eq!(selection.focus.character_index, 1);
        assert!(input.supports_action(Action::SetTextSelection));
        assert!(input.supports_action(Action::ReplaceSelectedText));
        Consumer::new(update);

        root.children[0]
            .attributes
            .insert(Prop::Type, "password".into());
        let snapshot = FrameSnapshot::complete(&root, 2, None).unwrap();
        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));
        assert!(find(&update, 61).text_selection().is_none());
        assert!(!format!("{update:?}").contains("skáče"));
    }

    #[test]
    fn a_choice_with_only_a_change_handler_offers_a_press() {
        let mut root = node("box", 65);
        root.children.push(node("switch", 66));
        root.children.push(node("checkbox", 67));
        let mut toggle = node("button", 68);
        toggle.attributes.insert(Prop::AriaPressed, "false".into());
        root.children.push(toggle);
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));
        assert!(find(&update, 66).supports_action(Action::Click));
        assert!(find(&update, 67).supports_action(Action::Click));
        assert_eq!(find(&update, 68).toggled(), Some(Toggled::False));
    }

    #[test]
    fn a_combobox_names_its_active_option() {
        let mut root = node("box", 70);
        let mut field = node("input", 71);
        field.attributes.insert(Prop::Listbox, "results".into());
        field
            .state
            .set(NodeState::FOCUSED | NodeState::FOCUS_VISIBLE, true);
        let mut list = node("list", 72);
        list.attributes.insert(Prop::Ref, "results".into());
        list.attributes.insert(Prop::Role, "listbox".into());
        let mut item = node("list-item", 73);
        item.state.set(NodeState::FOCUS_VISIBLE, true);
        list.children.push(item);
        root.children = vec![field, list].into();
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));
        assert_eq!(
            find(&update, 71).active_descendant(),
            Some(AccessKitNodeId(73))
        );
        assert_eq!(find(&update, 73).role(), Role::ListBoxOption);
        Consumer::new(update);
    }

    #[test]
    fn states_roles_and_set_positions_are_published() {
        let mut root = node("box", 30);
        let mut tabs = node("tabs", 31);
        tabs.attributes
            .insert(Prop::AriaOrientation, "vertical".into());
        for id in 32..34 {
            tabs.children.push(node("tab", id));
        }
        tabs.children[1].attributes.insert(Prop::Selected, "true".into());
        root.children.push(tabs);
        let mut heading = text(35, "Display");
        heading.attributes.insert(Prop::Role, "heading".into());
        heading.attributes.insert(Prop::AriaLevel, "2".into());
        root.children.push(heading);
        let mut checkbox = node("checkbox", 36);
        checkbox.attributes.insert(Prop::Checked, "true".into());
        checkbox.attributes.insert(Prop::Disabled, "true".into());
        root.children.push(checkbox);
        let mut trigger = node("button", 37);
        trigger.attributes.insert(Prop::AriaExpanded, "false".into());
        trigger
            .attributes
            .insert(Prop::AriaDescription, "Opens the menu".into());
        root.children.push(trigger);
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();

        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));

        assert_eq!(find(&update, 31).role(), Role::TabList);
        assert_eq!(find(&update, 31).orientation(), Some(Orientation::Vertical));
        assert_eq!(find(&update, 33).position_in_set(), Some(2));
        assert_eq!(find(&update, 33).size_of_set(), Some(2));
        assert_eq!(find(&update, 33).is_selected(), Some(true));
        assert_eq!(find(&update, 32).is_selected(), Some(false));
        assert_eq!(find(&update, 35).role(), Role::Heading);
        assert_eq!(find(&update, 35).level(), Some(2));
        let checkbox = find(&update, 36);
        assert_eq!(checkbox.toggled(), Some(Toggled::True));
        assert!(checkbox.is_disabled());
        assert!(!checkbox.supports_action(Action::Click));
        let trigger = find(&update, 37);
        assert_eq!(trigger.is_expanded(), Some(false));
        assert!(trigger.supports_action(Action::Expand));
        assert!(!trigger.supports_action(Action::Collapse));
        assert_eq!(trigger.description(), Some("Opens the menu"));
        assert_eq!(find(&update, 30).is_selected(), None);
        // A tab without a handler of its own offers no press.
        assert!(!find(&update, 33).supports_action(Action::Click));
    }

    #[test]
    fn a_text_input_publishes_its_text_and_a_password_never_does() {
        let mut root = node("box", 40);
        let mut search = node("input", 41);
        search.attributes.insert(Prop::Value, "hello world".into());
        search.attributes.insert(Prop::Placeholder, "Search".into());
        root.children.push(search);
        let mut password = node("input", 42);
        password.attributes.insert(Prop::Type, "password".into());
        password.attributes.insert(Prop::Value, "hunter2".into());
        password.attributes.insert(Prop::AriaLabel, "Password".into());
        root.children.push(password);
        let mut masked = node("input", 43);
        masked.attributes.insert(Prop::Masked, "true".into());
        masked.attributes.insert(Prop::Value, "s3cr3t-pin".into());
        root.children.push(masked);
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();

        let update = AccessKitTreePublisher::new().full_update(&source(&snapshot));

        let search = find(&update, 41);
        assert_eq!(search.role(), Role::TextInput);
        assert_eq!(search.value(), Some("hello world"));
        assert_eq!(search.placeholder(), Some("Search"));
        let run = find(&update, 41 ^ TEXT_RUN_ID_MIX);
        assert_eq!(run.role(), Role::TextRun);
        assert_eq!(run.value(), Some("hello world"));
        assert_eq!(run.character_lengths().len(), 11);
        assert_eq!(run.word_starts(), &[6]);

        for id in [42, 43] {
            let secret = find(&update, id);
            assert_eq!(secret.role(), Role::PasswordInput);
            assert_eq!(secret.value(), None);
            assert!(secret.children().is_empty());
        }
        assert_eq!(find(&update, 42).label(), Some("Password"));
        let published = format!("{update:?}");
        assert!(!published.contains("hunter2"), "{published}");
        assert!(!published.contains("s3cr3t-pin"), "{published}");
        Consumer::new(update);
    }

    #[test]
    fn an_in_place_change_converts_and_names_only_its_nodes() {
        let mut root = node("box", 50);
        for id in 0..40 {
            let mut button = node("button", 100 + id * 2);
            button.children.push(text(101 + id * 2, &format!("Item {id}")));
            root.children.push(button);
        }
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();
        let mut consumer = Consumer::new(publisher.full_update(&source(&first)));
        assert_eq!(publisher.converted_nodes(), 81);

        root.children[3].children[0]
            .attributes
            .insert(Prop::Content, "Renamed".into());
        let dirty = HashSet::from([107]);
        let second = FrameSnapshot::capture_dirty(
            &root,
            2,
            mesh_core_elements::FramePhaseStamps::complete(2),
            &first,
            &dirty,
        )
        .unwrap();
        let update = publisher
            .incremental_update(&source(&second))
            .expect("the rename is published");

        // The text and the button it names; a container is not named by its text.
        assert_eq!(updated_ids(&update), HashSet::from([106, 107]));
        assert!(publisher.converted_nodes() <= 3, "{}", publisher.converted_nodes());
        assert!(update.tree.is_none());
        assert_eq!(find(&update, 106).label(), Some("Renamed"));
        consumer.apply(update);

        assert!(publisher.incremental_update(&source(&second)).is_none());
        assert_eq!(publisher.converted_nodes(), 0);
    }

    #[test]
    fn a_skipped_revision_rebuilds_and_still_names_only_what_differs() {
        let mut root = bar();
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();
        let mut consumer = Consumer::new(publisher.full_update(&source(&first)));

        root.children[1].attributes.insert(Prop::Value, "50".into());
        let second = FrameSnapshot::complete(&root, 2, Some(&first)).unwrap();
        root.children[0].children[0]
            .attributes
            .insert(Prop::Content, "Mute".into());
        let third = FrameSnapshot::complete(&root, 3, Some(&second)).unwrap();

        let update = publisher
            .incremental_update(&source(&third))
            .expect("both changes are published");
        assert_eq!(updated_ids(&update), HashSet::from([11, 12, 13]));
        assert_eq!(find(&update, 13).numeric_value(), Some(50.0));
        assert_eq!(find(&update, 11).label(), Some("Mute"));
        consumer.apply(update);
    }

    #[test]
    fn added_and_removed_nodes_reach_the_consumer() {
        let mut root = bar();
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();
        let mut consumer = Consumer::new(publisher.full_update(&source(&first)));

        root.children.remove(1);
        let mut added = node("button", 14);
        added.children.push(text(15, "Settings"));
        root.children.push(added);
        let second = FrameSnapshot::complete(&root, 2, Some(&first)).unwrap();
        let update = publisher
            .incremental_update(&source(&second))
            .expect("the structure changed");

        assert_eq!(updated_ids(&update), HashSet::from([10, 14, 15]));
        consumer.apply(update);
        assert_eq!(
            consumer.ids(),
            HashSet::from([ACCESSIBILITY_WINDOW_NODE, 10, 11, 12, 14, 15])
        );
        assert!(!publisher.contains(13));
    }

    #[test]
    fn focus_follows_the_focused_node_and_falls_back_when_it_is_removed() {
        let mut root = bar();
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();
        let mut consumer = Consumer::new(publisher.full_update(&source(&first)));
        assert_eq!(consumer.focus(), ACCESSIBILITY_WINDOW_NODE);

        root.children[1].state.set(NodeState::FOCUSED, true);
        let second = FrameSnapshot::capture_dirty(
            &root,
            2,
            mesh_core_elements::FramePhaseStamps::complete(2),
            &first,
            &HashSet::from([13]),
        )
        .unwrap();
        let update = publisher
            .incremental_update(&source(&second))
            .expect("focus moved");
        assert_eq!(update.focus, AccessKitNodeId(13));
        consumer.apply(update);
        assert_eq!(consumer.focus(), 13);

        root.children.remove(1);
        let third = FrameSnapshot::complete(&root, 3, Some(&second)).unwrap();
        let update = publisher
            .incremental_update(&source(&third))
            .expect("the focused node left");
        assert_eq!(update.focus, AccessKitNodeId(ACCESSIBILITY_WINDOW_NODE));
        consumer.apply(update);
        assert_eq!(consumer.focus(), ACCESSIBILITY_WINDOW_NODE);
        assert_eq!(publisher.focus(), ACCESSIBILITY_WINDOW_NODE);
    }

    fn bar_with_popover() -> WidgetNode {
        let mut root = bar();
        let mut popover = node("popover", 60);
        popover.mark_promoted_popover();
        popover.attributes.insert(Prop::Hidden, "true".into());
        popover.attributes.insert(Prop::Open, "true".into());
        let mut item = node("button", 61);
        item.children.push(text(62, "Wi-Fi"));
        popover.children.push(item);
        let mut secret = node("input", 63);
        secret.attributes.insert(Prop::Type, "password".into());
        secret.attributes.insert(Prop::Value, "hunter2".into());
        popover.children.push(secret);
        root.children[0].children.push(popover);
        root
    }

    #[test]
    fn scrolled_content_moves_in_sparse_and_complete_accessibility_updates() {
        let mut root = bar();
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();
        let mut consumer = Consumer::new(publisher.full_update(&source(&first)));
        root.children[0].scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            x: 3.5,
            y: 1.0,
            ..Default::default()
        });
        let dirty = HashSet::from([11]);
        let second = FrameSnapshot::capture_dirty_split(
            &root,
            2,
            mesh_core_elements::FramePhaseStamps::complete(2),
            &first,
            &dirty,
            &dirty,
        )
        .unwrap();
        let update = publisher.incremental_update(&source(&second)).unwrap();
        assert_eq!(updated_ids(&update), HashSet::from([12]));
        let bounds = find(&update, 12).bounds().unwrap();
        assert_eq!((bounds.x0, bounds.y0), (8.5, 1.0));
        assert_eq!(publisher.converted_nodes(), 1);
        consumer.apply(update);
        assert!(publisher.incremental_update(&source(&second)).is_none());
        assert_eq!(publisher.converted_nodes(), 0);

        root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            y: 10.0,
            ..Default::default()
        });
        let third = FrameSnapshot::complete(&root, 3, Some(&second)).unwrap();
        let update = publisher.incremental_update(&source(&third)).unwrap();
        assert_eq!(find(&update, 11).bounds().unwrap().y0, -8.0);
        assert_eq!(find(&update, 12).bounds().unwrap().y0, -9.0);
        consumer.apply(update);
        root.children[0].scroll_metrics = None;
        let fourth = FrameSnapshot::capture_dirty(
            &root,
            4,
            mesh_core_elements::FramePhaseStamps::complete(4),
            &third,
            &dirty,
        )
        .unwrap();
        let update = publisher.incremental_update(&source(&fourth)).unwrap();
        assert_eq!(updated_ids(&update), HashSet::from([12]));
        assert_eq!(find(&update, 12).bounds().unwrap().x0, 12.0);
        assert_eq!(find(&update, 12).bounds().unwrap().y0, -8.0);
        consumer.apply(update);
    }

    #[test]
    fn scrolled_promoted_content_uses_only_the_child_surface_offsets() {
        let mut root = bar_with_popover();
        root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            y: 50.0,
            ..Default::default()
        });
        let popup = &mut root.children[0].children[1];
        popup.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            x: 5.0,
            y: 1.0,
            ..Default::default()
        });
        let frame = FrameSnapshot::complete(&root, 1, None).unwrap();
        let promoted = [PromotedSubtree {
            root: &root.children[0].children[1],
            offset: (100.0, 20.0),
        }];
        let update = AccessKitTreePublisher::new().full_update(&SemanticSource {
            promoted: &promoted,
            ..source(&frame)
        });
        let bounds = find(&update, 61).bounds().unwrap();
        assert_eq!((bounds.x0, bounds.y0), (156.0, 21.0));
        assert_eq!(find(&update, 60).bounds().unwrap().y0, 22.0);
        Consumer::new(update);
    }

    #[test]
    fn a_promoted_popover_is_published_under_the_node_that_holds_it() {
        let mut root = bar_with_popover();
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        assert!(first.node_by_id(60).unwrap().semantic().is_none());
        let mut publisher = AccessKitTreePublisher::new();

        let closed = publisher.full_update(&source(&first));
        assert!(!updated_ids(&closed).contains(&61));
        let mut consumer = Consumer::new(closed);

        let promoted = [PromotedSubtree {
            root: &root.children[0].children[1],
            offset: (100.0, 20.0),
        }];
        let update = publisher
            .incremental_update(&SemanticSource {
                snapshot: &first,
                promoted: &promoted,
                window_label: "Panel",
            })
            .expect("the popover opened");
        assert_eq!(
            updated_ids(&update),
            HashSet::from([11, 60, 61, 62, 63])
        );
        assert_eq!(
            find(&update, 11).children(),
            &[AccessKitNodeId(12), AccessKitNodeId(60)]
        );
        assert_eq!(find(&update, 61).label(), Some("Wi-Fi"));
        let bounds = find(&update, 61).bounds().expect("bounds");
        assert_eq!((bounds.x0, bounds.y0), (161.0, 22.0));
        assert_eq!(find(&update, 63).role(), Role::PasswordInput);
        assert!(!format!("{update:?}").contains("hunter2"));
        consumer.apply(update);
        assert!(consumer.ids().contains(&62));
        assert!(publisher.contains(61));

        // Focus inside the popover is the surface's focus.
        root.children[0].children[1].children[0]
            .state
            .set(NodeState::FOCUSED, true);
        let promoted = [PromotedSubtree {
            root: &root.children[0].children[1],
            offset: (100.0, 20.0),
        }];
        let update = publisher
            .incremental_update(&SemanticSource {
                snapshot: &first,
                promoted: &promoted,
                window_label: "Panel",
            })
            .expect("focus moved into the popover");
        assert_eq!(update.focus, AccessKitNodeId(61));
        consumer.apply(update);

        // Closing it removes the subtree and the focus it held.
        let update = publisher
            .incremental_update(&source(&first))
            .expect("the popover closed");
        assert_eq!(updated_ids(&update), HashSet::from([11]));
        assert_eq!(update.focus, AccessKitNodeId(ACCESSIBILITY_WINDOW_NODE));
        consumer.apply(update);
        assert!(!consumer.ids().contains(&61));
        assert!(!publisher.contains(61));
    }

    #[test]
    fn a_text_edit_republishes_the_input_and_its_run() {
        let mut root = node("box", 70);
        let mut input = node("input", 71);
        input.attributes.insert(Prop::Value, "a".into());
        root.children.push(input);
        let first = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut publisher = AccessKitTreePublisher::new();
        let mut consumer = Consumer::new(publisher.full_update(&source(&first)));

        root.children[0].attributes.insert(Prop::Value, "ab".into());
        let second = FrameSnapshot::capture_dirty(
            &root,
            2,
            mesh_core_elements::FramePhaseStamps::complete(2),
            &first,
            &HashSet::from([71]),
        )
        .unwrap();
        let update = publisher
            .incremental_update(&source(&second))
            .expect("the text changed");
        assert_eq!(
            updated_ids(&update),
            HashSet::from([71, 71 ^ TEXT_RUN_ID_MIX])
        );
        assert_eq!(find(&update, 71 ^ TEXT_RUN_ID_MIX).value(), Some("ab"));
        consumer.apply(update);
    }
}

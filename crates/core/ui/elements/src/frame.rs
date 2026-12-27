//! Immutable, cross-phase view of one rendered widget tree.
//!
//! The live [`WidgetNode`] tree is intentionally mutable: input, style, and
//! layout each need to update it while a frame is being prepared. Consumers
//! must not observe that working state half-way through a frame, however.
//! [`FrameSnapshot`] is the hand-off boundary. It owns copies of all data
//! needed by downstream consumers and can only be changed by constructing a
//! new snapshot.

use crate::accessibility::{
    AccessibilityInfo, AccessibilityRole, AccessibilityState, AccessibilityTree,
    shows_borrowed_focus,
};
use crate::attributes::AttributeMap;
use crate::element::element_runtime_tag_for_tag;
use crate::interaction_contract::NodeEligibility;
use crate::layout::LayoutRect;
use crate::prop::Prop;
use crate::style::ComputedStyle;
use crate::tree::{
    NodeId, NodeState, WidgetNode, WidgetTreeValidationError, popover_open,
    popover_toggles_from_trigger, validate_widget_tree,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, LazyLock};

/// The ordered phases that make a frame safe to publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FramePhase {
    TreeBuilt,
    StateAnnotated,
    Styled,
    LaidOut,
    SemanticsReady,
}

impl FramePhase {
    pub const ALL: [Self; 5] = [
        Self::TreeBuilt,
        Self::StateAnnotated,
        Self::Styled,
        Self::LaidOut,
        Self::SemanticsReady,
    ];

    const fn index(self) -> usize {
        match self {
            Self::TreeBuilt => 0,
            Self::StateAnnotated => 1,
            Self::Styled => 2,
            Self::LaidOut => 3,
            Self::SemanticsReady => 4,
        }
    }
}

/// A revision stamp for one completed frame phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhaseStamp {
    phase: FramePhase,
    revision: u64,
}

impl PhaseStamp {
    pub const fn new(phase: FramePhase, revision: u64) -> Self {
        Self { phase, revision }
    }

    pub const fn phase(self) -> FramePhase {
        self.phase
    }

    pub const fn revision(self) -> u64 {
        self.revision
    }
}

/// Phase completion stamps carried by an immutable frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePhaseStamps {
    stamps: [Option<PhaseStamp>; FramePhase::ALL.len()],
}

impl Default for FramePhaseStamps {
    fn default() -> Self {
        Self {
            stamps: [None; FramePhase::ALL.len()],
        }
    }
}

impl FramePhaseStamps {
    /// Stamp every phase with one frame revision.
    pub fn complete(revision: u64) -> Self {
        let mut stamps = Self::default();
        for phase in FramePhase::ALL {
            stamps.stamps[phase.index()] = Some(PhaseStamp::new(phase, revision));
        }
        stamps
    }

    /// Stamp the phases through `phase`, leaving later phases unpublished.
    pub fn up_to(phase: FramePhase, revision: u64) -> Self {
        let mut stamps = Self::default();
        for candidate in FramePhase::ALL {
            if candidate > phase {
                break;
            }
            stamps.stamps[candidate.index()] = Some(PhaseStamp::new(candidate, revision));
        }
        stamps
    }

    pub fn stamp(&self, phase: FramePhase) -> Option<PhaseStamp> {
        self.stamps[phase.index()]
    }

    pub fn is_complete(&self) -> bool {
        self.stamps.iter().all(Option::is_some)
    }

    pub fn latest(&self) -> Option<PhaseStamp> {
        FramePhase::ALL
            .iter()
            .rev()
            .find_map(|phase| self.stamp(*phase))
    }
}

/// Stable identity used to match nodes across rebuilt or reordered trees.
/// Explicit mesh keys take precedence over the ephemeral construction id;
/// unkeyed nodes retain their runtime `NodeId` identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StableNodeIdentity {
    MeshKey(Arc<str>),
    NodeId(NodeId),
}

impl StableNodeIdentity {
    fn from_node(node: &WidgetNode) -> Self {
        match node.mesh_key().filter(|key| !key.is_empty()) {
            Some(key) => Self::MeshKey(Arc::from(key)),
            None => Self::NodeId(node.id),
        }
    }

    pub fn mesh_key(&self) -> Option<&str> {
        match self {
            Self::MeshKey(key) => Some(key),
            Self::NodeId(_) => None,
        }
    }

    pub fn node_id(&self) -> Option<NodeId> {
        match self {
            Self::MeshKey(_) => None,
            Self::NodeId(id) => Some(*id),
        }
    }
}

impl fmt::Display for StableNodeIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MeshKey(key) => write!(formatter, "mesh-key:{key}"),
            Self::NodeId(id) => write!(formatter, "node-id:{id}"),
        }
    }
}

/// A validated snapshot construction failure.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum FrameSnapshotError {
    #[error("frame snapshot is missing one or more phase stamps")]
    IncompletePhaseStamps,
    #[error("frame revision {revision} is older than previous revision {previous}")]
    NonMonotonicRevision { revision: u64, previous: u64 },
    #[error("duplicate runtime node id {id}")]
    DuplicateNodeId { id: NodeId },
    #[error("duplicate stable node identity {identity}")]
    DuplicateIdentity { identity: StableNodeIdentity },
    #[error("unknown element tag <{tag}> on node {node_id}")]
    UnknownElementTag { node_id: NodeId, tag: String },
    #[error(
        "node {node_id} uses source element <{source_tag}> with runtime tag <{runtime_tag}>; expected <{expected_runtime_tag}>"
    )]
    ElementTagMismatch {
        node_id: NodeId,
        source_tag: String,
        runtime_tag: String,
        expected_runtime_tag: String,
    },
    #[error("node {node_id} has a non-finite {field} value")]
    NonFiniteLayout {
        node_id: NodeId,
        field: &'static str,
    },
    #[error("node {node_id} has a non-finite accessibility value {field}")]
    NonFiniteAccessibilityValue {
        node_id: NodeId,
        field: &'static str,
    },
    #[error("semantic node {node_id} refers to missing node {referenced_id}")]
    DanglingSemanticReference {
        node_id: NodeId,
        referenced_id: NodeId,
    },
}

impl From<WidgetTreeValidationError> for FrameSnapshotError {
    fn from(error: WidgetTreeValidationError) -> Self {
        match error {
            WidgetTreeValidationError::DuplicateNodeId { id } => Self::DuplicateNodeId { id },
            WidgetTreeValidationError::DuplicateMeshKey { key } => Self::DuplicateIdentity {
                identity: StableNodeIdentity::MeshKey(Arc::from(key)),
            },
            WidgetTreeValidationError::UnknownElementTag { node_id, tag } => {
                Self::UnknownElementTag { node_id, tag }
            }
            WidgetTreeValidationError::ElementTagMismatch {
                node_id,
                source_tag,
                runtime_tag,
                expected_runtime_tag,
            } => Self::ElementTagMismatch {
                node_id,
                source_tag,
                runtime_tag,
                expected_runtime_tag,
            },
        }
    }
}

/// The semantic projection captured for one frame node.
#[derive(Debug, Clone)]
pub struct FrameSemanticNode {
    pub info: AccessibilityInfo,
    pub bounds: LayoutRect,
    pub parent: Option<StableNodeIdentity>,
    pub children: Box<[StableNodeIdentity]>,
    pub relationships: FrameSemanticRelationships,
    derived: DerivedSemantics,
}

/// What the whole-tree projection adds to a node's own metadata. An in-place
/// frame derives a node's metadata from the node alone and adds these back;
/// anything that would change them changes the tree's structure or visibility,
/// which projects the whole tree again.
#[derive(Debug, Clone, Copy, Default)]
struct DerivedSemantics {
    /// An item of a list box, presented as an option.
    option: bool,
    set_size: Option<u32>,
    position_in_set: Option<u32>,
    expanded: Option<bool>,
}

impl DerivedSemantics {
    fn between(local: &AccessibilityInfo, projected: &AccessibilityInfo) -> Self {
        Self {
            option: local.role == AccessibilityRole::ListItem
                && projected.role == AccessibilityRole::Option,
            set_size: projected.set_size,
            position_in_set: projected.position_in_set,
            expanded: projected.state.expanded,
        }
    }

    fn apply(self, info: &mut AccessibilityInfo) {
        if self.option && info.role == AccessibilityRole::ListItem {
            info.role = AccessibilityRole::Option;
        }
        info.set_size = info.set_size.or(self.set_size);
        info.position_in_set = info.position_in_set.or(self.position_in_set);
        // Only a combobox's disclosure is known to the tree alone; a popover
        // trigger's is derived from its popovers on every frame.
        if info.role == AccessibilityRole::Combobox {
            info.state.expanded = info.state.expanded.or(self.expanded);
        }
    }
}

/// Accessibility relationships represented with stable identities instead of
/// the source tree's runtime ids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameSemanticRelationships {
    pub labelled_by: Box<[StableNodeIdentity]>,
    pub described_by: Box<[StableNodeIdentity]>,
    pub controls: Box<[StableNodeIdentity]>,
    pub owns: Box<[StableNodeIdentity]>,
    pub details: Box<[StableNodeIdentity]>,
    pub error_message: Box<[StableNodeIdentity]>,
    pub tooltip_for: Option<StableNodeIdentity>,
    pub popover_trigger: Option<StableNodeIdentity>,
    /// The option a focused combobox, or the list box it drives, presents as
    /// current. It may sit in a promoted popup, which has no semantic node in
    /// this snapshot.
    pub active_descendant: Option<StableNodeIdentity>,
}

/// One immutable node record in a [`FrameSnapshot`].
#[derive(Debug, Clone)]
pub struct FrameNode {
    identity: StableNodeIdentity,
    id: NodeId,
    parent: Option<StableNodeIdentity>,
    children: Box<[StableNodeIdentity]>,
    tag: Arc<str>,
    runtime_tag: Option<&'static str>,
    attributes: AttributeMap,
    bind_this: Option<Arc<str>>,
    style: Arc<ComputedStyle>,
    layout: LayoutRect,
    state: NodeState,
    semantic: Option<Arc<FrameSemanticNode>>,
    local_info: Arc<AccessibilityInfo>,
    semantic_text: Arc<str>,
    policy: NodeEligibility,
}

impl FrameNode {
    pub fn identity(&self) -> &StableNodeIdentity {
        &self.identity
    }

    pub fn id(&self) -> NodeId {
        self.id
    }

    pub fn parent(&self) -> Option<&StableNodeIdentity> {
        self.parent.as_ref()
    }

    pub fn children(&self) -> &[StableNodeIdentity] {
        &self.children
    }

    pub fn tag(&self) -> &str {
        &self.tag
    }

    pub fn runtime_tag(&self) -> Option<&str> {
        self.runtime_tag
    }

    pub fn attributes(&self) -> &AttributeMap {
        &self.attributes
    }

    pub fn style(&self) -> &ComputedStyle {
        &self.style
    }

    pub fn layout(&self) -> LayoutRect {
        self.layout
    }

    pub fn state(&self) -> NodeState {
        self.state
    }

    pub fn semantic(&self) -> Option<&FrameSemanticNode> {
        self.semantic.as_deref()
    }
}

/// Semantic fields that can change without changing a node's stable identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticField {
    Tree,
    Role,
    Name,
    Description,
    KeyboardShortcut,
    Focusability,
    Focus,
    State,
    Visibility,
    Bounds,
    Relationships,
}

impl SemanticField {
    const ALL: [Self; 11] = [
        Self::Tree,
        Self::Role,
        Self::Name,
        Self::Description,
        Self::KeyboardShortcut,
        Self::Focusability,
        Self::Focus,
        Self::State,
        Self::Visibility,
        Self::Bounds,
        Self::Relationships,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticChangeKind {
    Added,
    Removed,
    Updated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticChange {
    pub identity: StableNodeIdentity,
    pub kind: SemanticChangeKind,
    pub fields: Box<[SemanticField]>,
}

/// Deterministic semantic delta between two immutable frame snapshots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SemanticDiff {
    changes: Box<[SemanticChange]>,
}

impl SemanticDiff {
    pub fn between(previous: Option<&FrameSnapshot>, current: &FrameSnapshot) -> Self {
        let mut identities = BTreeSet::new();
        if let Some(previous) = previous {
            identities.extend(previous.nodes().iter().map(|node| node.identity.clone()));
        }
        identities.extend(current.nodes().iter().map(|node| node.identity.clone()));

        let changes = identities
            .into_iter()
            .filter_map(|identity| {
                let before = previous.and_then(|snapshot| snapshot.node(&identity));
                let after = current.node(&identity);
                match (before, after) {
                    (None, Some(node)) if node.semantic.is_some() => Some(SemanticChange {
                        identity,
                        kind: SemanticChangeKind::Added,
                        fields: SemanticField::ALL.into(),
                    }),
                    (Some(node), None) if node.semantic.is_some() => Some(SemanticChange {
                        identity,
                        kind: SemanticChangeKind::Removed,
                        fields: SemanticField::ALL.into(),
                    }),
                    (Some(before), Some(after)) => {
                        let fields =
                            semantic_fields(before.semantic.as_deref(), after.semantic.as_deref());
                        (!fields.is_empty()).then_some(SemanticChange {
                            identity,
                            kind: SemanticChangeKind::Updated,
                            fields: fields.into_boxed_slice(),
                        })
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self { changes }
    }

    pub fn changes(&self) -> &[SemanticChange] {
        &self.changes
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn added(&self) -> impl Iterator<Item = &SemanticChange> {
        self.changes
            .iter()
            .filter(|change| change.kind == SemanticChangeKind::Added)
    }

    pub fn removed(&self) -> impl Iterator<Item = &SemanticChange> {
        self.changes
            .iter()
            .filter(|change| change.kind == SemanticChangeKind::Removed)
    }

    pub fn updated(&self) -> impl Iterator<Item = &SemanticChange> {
        self.changes
            .iter()
            .filter(|change| change.kind == SemanticChangeKind::Updated)
    }
}

/// Persistent balanced sequence. Updating one record copies only its search
/// path; snapshots never clone a full directory of node pointers.
#[derive(Debug, Clone)]
enum FrameRecords {
    Empty,
    Leaf(FrameNode),
    Branch {
        left: Arc<Self>,
        right: Arc<Self>,
        len: usize,
    },
}

impl FrameRecords {
    fn from_nodes(nodes: &mut std::vec::IntoIter<FrameNode>) -> Self {
        Self::take_nodes(nodes, nodes.len())
    }
    fn take_nodes(nodes: &mut std::vec::IntoIter<FrameNode>, len: usize) -> Self {
        match len {
            0 => Self::Empty,
            1 => Self::Leaf(nodes.next().expect("record exists")),
            _ => Self::Branch {
                left: Arc::new(Self::take_nodes(nodes, len / 2)),
                right: Arc::new(Self::take_nodes(nodes, len - len / 2)),
                len,
            },
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Leaf(_) => 1,
            Self::Branch { len, .. } => *len,
        }
    }
    fn get(&self, index: usize) -> &FrameNode {
        match self {
            Self::Leaf(node) if index == 0 => node,
            Self::Branch { left, right, .. } => {
                if index < left.len() {
                    left.get(index)
                } else {
                    right.get(index - left.len())
                }
            }
            _ => panic!("frame node index out of bounds"),
        }
    }
    fn get_mut(&mut self, index: usize) -> &mut FrameNode {
        match self {
            Self::Leaf(node) if index == 0 => node,
            Self::Branch { left, right, .. } => {
                if index < left.len() {
                    Arc::make_mut(left).get_mut(index)
                } else {
                    let offset = left.len();
                    Arc::make_mut(right).get_mut(index - offset)
                }
            }
            _ => panic!("frame node index out of bounds"),
        }
    }
}

/// Borrowed preorder view of a frame's structurally shared records.
#[derive(Clone, Copy)]
pub struct FrameNodes<'a>(&'a FrameRecords);
impl<'a> FrameNodes<'a> {
    pub fn len(self) -> usize {
        self.0.len()
    }
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
    pub fn iter(self) -> FrameNodeIter<'a> {
        self.into_iter()
    }
}
impl<'a> IntoIterator for FrameNodes<'a> {
    type Item = &'a FrameNode;
    type IntoIter = FrameNodeIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        FrameNodeIter {
            pending: vec![self.0],
        }
    }
}
pub struct FrameNodeIter<'a> {
    pending: Vec<&'a FrameRecords>,
}
impl<'a> Iterator for FrameNodeIter<'a> {
    type Item = &'a FrameNode;
    fn next(&mut self) -> Option<Self::Item> {
        while let Some(records) = self.pending.pop() {
            match records {
                FrameRecords::Empty => {}
                FrameRecords::Leaf(node) => return Some(node),
                FrameRecords::Branch { left, right, .. } => {
                    self.pending.push(right);
                    self.pending.push(left);
                }
            }
        }
        None
    }
}

#[derive(Debug)]
struct FrameSnapshotData {
    revision: u64,
    phases: FramePhaseStamps,
    nodes: Arc<FrameRecords>,
    index: Arc<HashMap<StableNodeIdentity, usize>>,
    id_index: Arc<HashMap<NodeId, usize>>,
    paths: Arc<Vec<Box<[usize]>>>,
    scroll_offsets: BTreeMap<NodeId, (f32, f32)>,
    dependents: Arc<HashMap<usize, Vec<usize>>>,
    /// Trigger index to the popovers anchored to it; see
    /// `apply_frame_popover_expansion`.
    popover_triggers: Arc<HashMap<usize, Vec<usize>>>,
    comboboxes: Arc<Vec<usize>>,
    /// The node that shows focus it does not hold; see
    /// [`FrameSemanticRelationships::active_descendant`].
    active_descendant: Option<usize>,
    semantic_diff: SemanticDiff,
}

/// Immutable frame hand-off shared by rendering, interaction inspection, and
/// semantic consumers. Cloning it only clones an `Arc`.
#[derive(Clone, Debug)]
pub struct FrameSnapshot(Arc<FrameSnapshotData>);

impl FrameSnapshot {
    /// Capture a complete tree. `previous` is used only to compute the
    /// semantic diff stored in the new snapshot.
    pub fn capture(
        root: &WidgetNode,
        revision: u64,
        phases: FramePhaseStamps,
        previous: Option<&Self>,
    ) -> Result<Self, FrameSnapshotError> {
        Self::capture_inner(root, revision, phases, previous, true)
    }

    fn capture_inner(
        root: &WidgetNode,
        revision: u64,
        phases: FramePhaseStamps,
        previous: Option<&Self>,
        validate_structure: bool,
    ) -> Result<Self, FrameSnapshotError> {
        if !phases.is_complete() {
            return Err(FrameSnapshotError::IncompletePhaseStamps);
        }
        if previous.is_some_and(|snapshot| revision < snapshot.revision()) {
            return Err(FrameSnapshotError::NonMonotonicRevision {
                revision,
                previous: previous.expect("checked above").revision(),
            });
        }

        // Validate before building either identity-indexed frame maps or the
        // semantic projection. In particular, accessibility must not observe
        // a tree that the frame later rejects for duplicate or unknown nodes.
        if validate_structure {
            validate_widget_tree(root).map_err(FrameSnapshotError::from)?;
        }
        let count = root.node_count();
        let mut capture = FrameCapture {
            nodes: Vec::with_capacity(count),
            index: HashMap::with_capacity(count),
            node_index: HashMap::with_capacity(count),
            paths: Vec::with_capacity(count),
            scroll_offsets: BTreeMap::new(),
        };
        capture.append(root, None, NodeEligibility::ROOT, &mut Vec::new())?;
        let FrameCapture {
            mut nodes,
            index,
            node_index,
            paths,
            scroll_offsets,
        } = capture;
        let (accessibility, popover_anchors) = AccessibilityTree::from_validated_widget_tree(root);

        for semantic in &accessibility.nodes {
            let Some(&position) = node_index.get(&semantic.id) else {
                return Err(FrameSnapshotError::DanglingSemanticReference {
                    node_id: semantic.id,
                    referenced_id: semantic.id,
                });
            };
            let mut projected = frame_semantic_node(semantic, &node_index, &nodes)?;
            projected.derived =
                DerivedSemantics::between(&nodes[position].local_info, &projected.info);
            nodes[position].semantic = Some(Arc::new(projected));
        }

        let mut dependents: HashMap<usize, Vec<usize>> = HashMap::new();
        for (dependent, node) in nodes.iter().enumerate() {
            if let Some(semantic) = node.semantic() {
                for reference in semantic
                    .relationships
                    .labelled_by
                    .iter()
                    .chain(semantic.relationships.described_by.iter())
                {
                    dependents
                        .entry(index[reference])
                        .or_default()
                        .push(dependent);
                }
            }
        }
        let mut popover_triggers: HashMap<usize, Vec<usize>> = HashMap::new();
        for (popover, trigger) in popover_anchors {
            let popover = node_index[&popover];
            let trigger = node_index[&trigger];
            dependents.entry(popover).or_default().push(trigger);
            // An unlabelled popover takes its trigger's name.
            dependents.entry(trigger).or_default().push(popover);
            popover_triggers.entry(trigger).or_default().push(popover);
        }
        let comboboxes = nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                node.semantic()
                    .is_some_and(|semantic| semantic.info.role == AccessibilityRole::Combobox)
            })
            .map(|(index, _)| index)
            .collect();
        let active_descendant = nodes
            .iter()
            .position(|node| shows_borrowed_focus(node.state));
        let mut snapshot = Self(Arc::new(FrameSnapshotData {
            revision,
            phases,
            nodes: Arc::new(FrameRecords::from_nodes(&mut nodes.into_iter())),
            index: Arc::new(index),
            id_index: Arc::new(node_index),
            paths: Arc::new(paths),
            scroll_offsets,
            dependents: Arc::new(dependents),
            popover_triggers: Arc::new(popover_triggers),
            comboboxes: Arc::new(comboboxes),
            active_descendant,
            semantic_diff: SemanticDiff::default(),
        }));
        let semantic_diff = SemanticDiff::between(previous, &snapshot);
        Arc::get_mut(&mut snapshot.0)
            .expect("new frame snapshot has the only data owner")
            .semantic_diff = semantic_diff;
        Ok(snapshot)
    }

    /// Capture an authoritative set of changed nodes in a retained tree.
    ///
    /// The caller must include every changed node, including layout propagation
    /// and interaction state. Structural changes require `capture`; changes to
    /// semantic visibility or relationship indexes automatically take that path.
    /// Only dirty records, their name-bearing ancestors, and ARIA text consumers
    /// are projected and diffed. Clean records and all lookup indexes are shared.
    pub fn capture_dirty(
        root: &WidgetNode,
        revision: u64,
        phases: FramePhaseStamps,
        previous: &Self,
        dirty: &HashSet<NodeId>,
    ) -> Result<Self, FrameSnapshotError> {
        Self::capture_dirty_split(root, revision, phases, previous, dirty, &HashSet::new())
    }

    /// [`Self::capture_dirty`] where the nodes in `geometry_only` (a subset of
    /// `dirty`) changed nothing but their layout: their attributes, style,
    /// state and semantic text are kept, and only their geometry and
    /// semantic bounds are refreshed.
    pub fn capture_dirty_split(
        root: &WidgetNode,
        revision: u64,
        phases: FramePhaseStamps,
        previous: &Self,
        dirty: &HashSet<NodeId>,
        geometry_only: &HashSet<NodeId>,
    ) -> Result<Self, FrameSnapshotError> {
        if !phases.is_complete() {
            return Err(FrameSnapshotError::IncompletePhaseStamps);
        }
        if revision < previous.revision() {
            return Err(FrameSnapshotError::NonMonotonicRevision {
                revision,
                previous: previous.revision(),
            });
        }
        let fallback = || Self::capture(root, revision, phases, Some(previous));
        if root.id != previous.root().id {
            return fallback();
        }
        let mut affected = BTreeSet::new();
        let mut changed = BTreeSet::new();
        let mut moved = BTreeSet::new();
        let mut dirty_indices = Vec::with_capacity(dirty.len());
        let mut resolved = BTreeSet::new();
        for id in dirty {
            let Some(&index) = previous.0.id_index.get(id) else {
                return fallback();
            };
            dirty_indices.push((id, index));
            let mut next = Some(index);
            while let Some(index) = next
                && resolved.insert(index)
            {
                next = previous
                    .0
                    .nodes
                    .get(index)
                    .parent()
                    .map(|identity| previous.0.index[identity]);
            }
        }
        let mut policies = HashMap::with_capacity(resolved.len());
        if !previous.live_policies(root, &resolved, &mut policies) {
            return fallback();
        }
        let mut scroll_offsets = previous.0.scroll_offsets.clone();
        for (id, index) in dirty_indices {
            let live = previous
                .live_node_at(root, index)
                .expect("resolved with its policy");
            record_scroll_offset(live, &mut scroll_offsets);
            let policy = policies[&index];
            let old = previous.0.nodes.get(index);
            if !same_structure_and_references(live, old)
                || policy.is_semantically_visible() != old.policy.is_semantically_visible()
            {
                return if same_structure(live, old) {
                    Self::capture_inner(root, revision, phases, Some(previous), false)
                } else {
                    fallback()
                };
            }
            validate_layout(live)?;
            if geometry_only.contains(id) && policy == old.policy {
                moved.insert(index);
                continue;
            }
            changed.insert(index);
            affected.insert(index);
            if policy.is_disabled() != old.policy.is_disabled() {
                previous.collect_descendants(index, &mut affected);
            }
        }
        // Preorder indices place children after their ancestors. Include the
        // complete ancestor closure before recomputing text bottom-up.
        for index in affected.clone() {
            let mut parent = previous.0.nodes.get(index).parent();
            while let Some(identity) = parent {
                let parent_index = previous.0.index[identity];
                affected.insert(parent_index);
                parent = previous.0.nodes.get(parent_index).parent();
            }
        }
        if !previous.live_policies(root, &affected, &mut policies) {
            return fallback();
        }
        let mut nodes = previous.0.nodes.clone();
        for &index in affected.iter().rev() {
            let live = previous
                .live_node_at(root, index)
                .expect("resolved with its policy");
            let policy = policies[&index];
            let old = previous.0.nodes.get(index);
            if !same_structure_and_references(live, old)
                || policy.is_semantically_visible() != old.policy.is_semantically_visible()
            {
                return if same_structure(live, old) {
                    Self::capture_inner(root, revision, phases, Some(previous), false)
                } else {
                    fallback()
                };
            }
            validate_layout(live)?;
            let child_text = old
                .children
                .iter()
                .map(|identity| nodes.get(previous.0.index[identity]).semantic_text.as_ref())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let (info, text) = crate::accessibility::frame_local_info(live, &child_text, policy);
            let node = Arc::make_mut(&mut nodes).get_mut(index);
            if changed.contains(&index) {
                node.attributes = live.attributes.clone();
                node.style = Arc::new(live.computed_style.clone());
                node.layout = live.layout;
                node.state = live.state;
            }
            node.local_info = Arc::new(info);
            node.semantic_text = Arc::from(text);
            node.policy = policy;
        }
        for &index in &moved {
            if affected.contains(&index) {
                // Recomputed above as an ancestor; it still moved.
                if let Some(live) = previous.live_node_at(root, index) {
                    Arc::make_mut(&mut nodes).get_mut(index).layout = live.layout;
                }
                continue;
            }
            let Some(live) = previous.live_node_at(root, index) else {
                return fallback();
            };
            Arc::make_mut(&mut nodes).get_mut(index).layout = live.layout;
        }
        let mut projected = affected.clone();
        projected.extend(moved.iter().copied());
        for index in &affected {
            if let Some(dependents) = previous.0.dependents.get(index) {
                projected.extend(dependents.iter().copied());
            }
        }
        let active = changed
            .iter()
            .copied()
            .find(|&index| shows_borrowed_focus(nodes.get(index).state))
            .or(previous
                .0
                .active_descendant
                .filter(|&index| shows_borrowed_focus(nodes.get(index).state)));
        let active_identity = active.map(|index| nodes.get(index).identity.clone());
        let list_box = active.and_then(|index| previous.list_box_of(index));
        if !previous.0.comboboxes.is_empty() && active != previous.0.active_descendant {
            projected.extend(previous.0.comboboxes.iter().copied());
            projected.extend(list_box);
            projected.extend(
                previous
                    .0
                    .active_descendant
                    .and_then(|index| previous.list_box_of(index)),
            );
        }
        let mut changes = Vec::new();
        for index in projected {
            let old = previous.0.nodes.get(index);
            let node = nodes.get(index);
            let semantic = old.semantic.as_ref().map(|old_semantic| {
                let mut semantic = (**old_semantic).clone();
                semantic.info = (*node.local_info).clone();
                semantic.derived.apply(&mut semantic.info);
                semantic.bounds = node.layout;
                apply_frame_reference_text(&mut semantic, &nodes, &previous.0.index);
                let presents_active = Some(index) == list_box
                    || (semantic.info.role == AccessibilityRole::Combobox && semantic.info.focused);
                semantic.relationships.active_descendant =
                    active_identity.clone().filter(|_| presents_active);
                apply_frame_popover_expansion(
                    &mut semantic,
                    index,
                    &nodes,
                    &previous.0.popover_triggers,
                );
                semantic
            });
            if let Some(semantic) = &semantic {
                validate_frame_semantic(node.id, semantic)?;
            }
            let fields = semantic_fields(old.semantic(), semantic.as_ref());
            if !fields.is_empty() {
                changes.push(SemanticChange {
                    identity: old.identity.clone(),
                    kind: SemanticChangeKind::Updated,
                    fields: fields.into_boxed_slice(),
                });
            }
            Arc::make_mut(&mut nodes).get_mut(index).semantic = semantic.map(Arc::new);
        }
        changes.sort_by(|left, right| left.identity.cmp(&right.identity));
        Ok(Self(Arc::new(FrameSnapshotData {
            revision,
            phases,
            nodes,
            index: previous.0.index.clone(),
            id_index: previous.0.id_index.clone(),
            paths: previous.0.paths.clone(),
            scroll_offsets,
            dependents: previous.0.dependents.clone(),
            popover_triggers: previous.0.popover_triggers.clone(),
            comboboxes: previous.0.comboboxes.clone(),
            active_descendant: active,
            semantic_diff: SemanticDiff {
                changes: changes.into_boxed_slice(),
            },
        })))
    }

    /// Normalize changed retained nodes and their name-bearing ancestors.
    /// Cached child text avoids revisiting unrelated branches. Callers must use
    /// full normalization after structural changes. `dirty_subtrees` includes
    /// descendants restyled through inheritance; `dirty_nodes` contains local
    /// runtime changes. Returns the normalized IDs, or `None` after a full
    /// fallback when the retained topology cannot be reused.
    pub fn normalize_accessibility_dirty(
        &self,
        root: &mut WidgetNode,
        dirty_nodes: &HashSet<NodeId>,
        dirty_subtrees: &HashSet<NodeId>,
    ) -> Option<HashSet<NodeId>> {
        let mut dirty = BTreeSet::new();
        for id in dirty_nodes.iter().chain(dirty_subtrees) {
            let Some(&index) = self.0.id_index.get(id) else {
                crate::normalize_accessibility(root);
                return None;
            };
            dirty.insert(index);
        }
        let mut affected = dirty.clone();
        for &index in &dirty {
            let mut parent = self.0.nodes.get(index).parent();
            while let Some(identity) = parent {
                let index = self.0.index[identity];
                if !affected.insert(index) {
                    break;
                }
                parent = self.0.nodes.get(index).parent();
            }
        }
        let mut policies = HashMap::with_capacity(affected.len());
        if !self.live_policies(root, &affected, &mut policies) {
            crate::normalize_accessibility(root);
            return None;
        }
        for &index in &dirty {
            let policy = policies[&index];
            let old = self.0.nodes.get(index).policy;
            if dirty_subtrees.contains(&self.0.nodes.get(index).id)
                || policy.is_disabled() != old.is_disabled()
                || policy.is_semantically_visible() != old.is_semantically_visible()
            {
                self.collect_descendants(index, &mut affected);
            }
        }
        // Check every path before writing: a stale structural index must never
        // leave the live tree partially normalized.
        if !self.live_policies(root, &affected, &mut policies)
            || affected.iter().any(|&index| {
                self.live_node_at(root, index).is_none_or(|node| {
                    !same_structure_and_references(node, self.0.nodes.get(index))
                })
            })
        {
            crate::normalize_accessibility(root);
            return None;
        }
        let mut text = HashMap::<usize, String>::new();
        for &index in affected.iter().rev() {
            let node = self.live_node_at(root, index).expect("validated path");
            let policy = policies[&index];
            let child_text = self
                .0
                .nodes
                .get(index)
                .children
                .iter()
                .map(|identity| {
                    let child = self.0.index[identity];
                    text.get(&child)
                        .map(String::as_str)
                        .unwrap_or(self.0.nodes.get(child).semantic_text.as_ref())
                })
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let (info, visible_text) =
                crate::accessibility::frame_local_info(node, &child_text, policy);
            text.insert(index, visible_text);
            let mut node = &mut *root;
            for &child in self.0.paths[index].iter() {
                node = &mut node.children[child];
            }
            if node.accessibility_baseline().is_none() {
                node.set_accessibility_baseline(node.accessibility.clone());
            }
            node.accessibility = info;
        }
        Some(
            affected
                .into_iter()
                .map(|index| self.0.nodes.get(index).id)
                .collect(),
        )
    }

    /// The list box that holds the node at `index`.
    fn list_box_of(&self, index: usize) -> Option<usize> {
        let mut parent = self.0.nodes.get(index).parent();
        while let Some(identity) = parent {
            let index = self.0.index[identity];
            let node = self.0.nodes.get(index);
            if node
                .semantic()
                .is_some_and(|semantic| semantic.info.role == AccessibilityRole::ListBox)
            {
                return Some(index);
            }
            parent = node.parent();
        }
        None
    }

    /// The trigger the popover with `id` is anchored to.
    pub fn popover_trigger(&self, id: NodeId) -> Option<&FrameNode> {
        let popover = *self.0.id_index.get(&id)?;
        let (&trigger, _) = self
            .0
            .popover_triggers
            .iter()
            .find(|(_, popovers)| popovers.contains(&popover))?;
        Some(self.0.nodes.get(trigger))
    }

    fn live_node_at<'a>(&self, root: &'a WidgetNode, index: usize) -> Option<&'a WidgetNode> {
        let mut node = root;
        for &child in self.0.paths[index].iter() {
            node = node.children.get(child)?;
        }
        (node.id == self.0.nodes.get(index).id).then_some(node)
    }

    /// Resolves the live eligibility of every index in `indices` that
    /// `policies` lacks, each from its parent's, so a node's ancestors are
    /// resolved once rather than once per descendant. `indices` must contain
    /// the ancestors of each of its members; preorder positions put them
    /// first. Returns false when a path no longer reaches its node.
    fn live_policies(
        &self,
        root: &WidgetNode,
        indices: &BTreeSet<usize>,
        policies: &mut HashMap<usize, NodeEligibility>,
    ) -> bool {
        for &index in indices {
            if policies.contains_key(&index) {
                continue;
            }
            let Some(node) = self.live_node_at(root, index) else {
                return false;
            };
            let policy = match self.0.nodes.get(index).parent() {
                None => NodeEligibility::for_root(root),
                Some(identity) => match policies.get(&self.0.index[identity]) {
                    Some(parent) => parent.child(node),
                    None => return false,
                },
            };
            policies.insert(index, policy);
        }
        true
    }

    fn collect_descendants(&self, index: usize, out: &mut BTreeSet<usize>) {
        for identity in self.0.nodes.get(index).children.iter() {
            let child = self.0.index[identity];
            out.insert(child);
            self.collect_descendants(child, out);
        }
    }

    pub fn complete(
        root: &WidgetNode,
        revision: u64,
        previous: Option<&Self>,
    ) -> Result<Self, FrameSnapshotError> {
        Self::capture(
            root,
            revision,
            FramePhaseStamps::complete(revision),
            previous,
        )
    }

    pub fn revision(&self) -> u64 {
        self.0.revision
    }

    pub fn phases(&self) -> &FramePhaseStamps {
        &self.0.phases
    }

    pub fn nodes(&self) -> FrameNodes<'_> {
        FrameNodes(&self.0.nodes)
    }

    pub fn root(&self) -> &FrameNode {
        self.0.nodes.get(0)
    }

    pub fn node(&self, identity: &StableNodeIdentity) -> Option<&FrameNode> {
        self.0
            .index
            .get(identity)
            .map(|index| self.0.nodes.get(*index))
    }

    /// Nonzero content offsets in this finalized frame, in logical pixels
    /// keyed by the node whose descendants move.
    pub fn scroll_offsets(&self) -> &BTreeMap<NodeId, (f32, f32)> {
        &self.0.scroll_offsets
    }

    pub fn node_by_id(&self, id: NodeId) -> Option<&FrameNode> {
        self.0
            .id_index
            .get(&id)
            .map(|index| self.0.nodes.get(*index))
    }

    /// Child-index path for a node in this snapshot. Valid only while the live
    /// tree retains this snapshot's structure; callers must check the target ID.
    pub fn node_path(&self, id: NodeId) -> Option<&[usize]> {
        self.0
            .id_index
            .get(&id)
            .map(|&index| self.0.paths[index].as_ref())
    }

    /// Paths of `targets` in `root`, checked against the live tree, in path
    /// order. Targets absent from this snapshot are skipped; `None` when any
    /// path no longer leads to its target. `visit` runs once per node stepped
    /// through; shared path prefixes are stepped through once.
    pub fn live_paths<'a, 's>(
        &'s self,
        root: &WidgetNode,
        targets: impl IntoIterator<Item = &'a NodeId>,
        visit: impl FnMut(),
    ) -> Option<Vec<&'s [usize]>> {
        self.live_nodes(root, targets, visit)
            .map(|nodes| nodes.into_iter().map(|(path, _)| path).collect())
    }

    /// [`Self::live_paths`] together with the live node each path reaches.
    pub fn live_nodes<'a, 's, 't>(
        &'s self,
        root: &'t WidgetNode,
        targets: impl IntoIterator<Item = &'a NodeId>,
        mut visit: impl FnMut(),
    ) -> Option<Vec<(&'s [usize], &'t WidgetNode)>> {
        let mut paths: Vec<_> = targets
            .into_iter()
            .filter_map(|&id| self.node_path(id).map(|path| (path, id)))
            .collect();
        paths.sort_unstable_by(|left, right| left.0.cmp(right.0));
        let mut stack = vec![root];
        let mut previous: &[usize] = &[];
        let mut nodes = Vec::with_capacity(paths.len());
        for (path, id) in paths {
            let shared = previous
                .iter()
                .zip(path)
                .take_while(|(left, right)| left == right)
                .count();
            stack.truncate(shared + 1);
            for &index in &path[shared..] {
                visit();
                let child = stack.last()?.children.get(index)?;
                stack.push(child);
            }
            let node = *stack.last()?;
            if node.id != id {
                return None;
            }
            nodes.push((path, node));
            previous = path;
        }
        Some(nodes)
    }

    pub fn semantic_nodes(&self) -> impl Iterator<Item = &FrameNode> {
        self.nodes()
            .into_iter()
            .filter(|node| node.semantic.is_some())
    }

    pub fn semantic_diff(&self) -> &SemanticDiff {
        &self.0.semantic_diff
    }
}

fn same_structure(live: &WidgetNode, old: &FrameNode) -> bool {
    live.tag == old.tag.as_ref()
        && StableNodeIdentity::from_node(live) == old.identity
        && live.children.len() == old.children.len()
        && live
            .children
            .iter()
            .zip(old.children.iter())
            .all(|(child, identity)| StableNodeIdentity::from_node(child) == *identity)
        && live.attributes.get(Prop::DataMeshElement) == old.attributes.get(Prop::DataMeshElement)
}

fn same_structure_and_references(live: &WidgetNode, old: &FrameNode) -> bool {
    same_structure(live, old)
        && [
            Prop::Id,
            Prop::Ref,
            Prop::AriaLabelledby,
            Prop::AriaDescribedby,
            Prop::AriaControls,
            Prop::AriaOwns,
            Prop::AriaDetails,
            Prop::AriaErrormessage,
            Prop::TooltipFor,
            Prop::AnchorRef,
            Prop::AnchorTarget,
            Prop::AnchorElement,
            Prop::Target,
            Prop::RenderTarget,
        ]
        .iter()
        .all(|name| live.attributes.get(*name) == old.attributes.get(*name))
        && live.bind_this() == old.bind_this.as_deref()
}

fn apply_frame_reference_text(
    semantic: &mut FrameSemanticNode,
    nodes: &FrameRecords,
    index: &HashMap<StableNodeIdentity, usize>,
) {
    let resolve = |references: &[StableNodeIdentity], description: bool| {
        references
            .iter()
            .filter_map(|identity| {
                let node = nodes.get(index[identity]);
                let info = &node.local_info;
                let text = if description {
                    info.description.as_deref().or(info.label.as_deref())
                } else {
                    info.label.as_deref()
                }
                .unwrap_or(&node.semantic_text);
                (!text.trim().is_empty()).then_some(text)
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let labels = resolve(&semantic.relationships.labelled_by, false);
    if !labels.is_empty() {
        semantic.info.label = Some(labels);
    }
    if semantic.info.label.is_none()
        && let Some(trigger) = &semantic.relationships.popover_trigger
    {
        let label = resolve(std::slice::from_ref(trigger), false);
        semantic.info.label = (!label.is_empty()).then_some(label);
    }
    let descriptions = resolve(&semantic.relationships.described_by, true);
    if !descriptions.is_empty() {
        semantic.info.description = Some(match semantic.info.description.take() {
            Some(existing) if !existing.trim().is_empty() => format!("{existing} {descriptions}"),
            _ => descriptions,
        });
    }
}

fn apply_frame_popover_expansion(
    semantic: &mut FrameSemanticNode,
    index: usize,
    nodes: &FrameRecords,
    popover_triggers: &HashMap<usize, Vec<usize>>,
) {
    if let Some(popovers) = popover_triggers.get(&index) {
        semantic.info.state.expanded = Some(
            popovers
                .iter()
                .any(|&popover| popover_open(&nodes.get(popover).attributes)),
        );
        semantic.info.activatable |= popovers
            .iter()
            .any(|&popover| popover_toggles_from_trigger(&nodes.get(popover).attributes));
    }
}

fn validate_frame_semantic(
    id: NodeId,
    semantic: &FrameSemanticNode,
) -> Result<(), FrameSnapshotError> {
    for (field, value) in [
        ("value_min", semantic.info.state.value_min),
        ("value_max", semantic.info.state.value_max),
    ] {
        if value.is_some_and(|value| !value.is_finite()) {
            return Err(FrameSnapshotError::NonFiniteAccessibilityValue { node_id: id, field });
        }
    }
    Ok(())
}

struct FrameCapture {
    nodes: Vec<FrameNode>,
    index: HashMap<StableNodeIdentity, usize>,
    node_index: HashMap<NodeId, usize>,
    paths: Vec<Box<[usize]>>,
    scroll_offsets: BTreeMap<NodeId, (f32, f32)>,
}

// Scrolling changes descendants' surface coordinates, not their layout or
// semantics. Keep the sparse offsets with the frame so only readers that
// need screen coordinates have to visit the affected descendants.
fn record_scroll_offset(node: &WidgetNode, offsets: &mut BTreeMap<NodeId, (f32, f32)>) {
    if let Some(scroll) = node.scroll_metrics
        && (scroll.x != 0.0 || scroll.y != 0.0)
    {
        offsets.insert(node.id, (scroll.x, scroll.y));
    } else if !offsets.is_empty() {
        offsets.remove(&node.id);
    }
}

impl FrameCapture {
    fn append(
        &mut self,
        node: &WidgetNode,
        parent: Option<StableNodeIdentity>,
        parent_policy: NodeEligibility,
        path: &mut Vec<usize>,
    ) -> Result<(), FrameSnapshotError> {
        let position = self.nodes.len();
        if self.node_index.insert(node.id, position).is_some() {
            return Err(FrameSnapshotError::DuplicateNodeId { id: node.id });
        }
        let identity = StableNodeIdentity::from_node(node);
        if self.index.insert(identity.clone(), position).is_some() {
            return Err(FrameSnapshotError::DuplicateIdentity { identity });
        }
        validate_layout(node)?;
        self.paths.push(path.as_slice().into());
        if node.scroll_metrics.is_some() {
            record_scroll_offset(node, &mut self.scroll_offsets);
        }
        let policy = parent_policy.child(node);

        // Reserve preorder positions before descending. Accessibility labels
        // need completed children, so fill those fields on the way back up.
        static EMPTY_INFO: LazyLock<Arc<AccessibilityInfo>> = LazyLock::new(Arc::default);
        static EMPTY_TEXT: LazyLock<Arc<str>> = LazyLock::new(Arc::default);
        self.nodes.push(FrameNode {
            identity: identity.clone(),
            id: node.id,
            parent,
            children: Box::default(),
            tag: Arc::from(node.tag.as_str()),
            runtime_tag: element_runtime_tag_for_tag(&node.tag),
            attributes: node.attributes.clone(),
            bind_this: node.bind_this().map(Arc::from),
            style: Arc::new(node.computed_style.clone()),
            layout: node.layout,
            state: node.state,
            semantic: None,
            local_info: Arc::clone(&EMPTY_INFO),
            semantic_text: Arc::clone(&EMPTY_TEXT),
            policy,
        });

        let mut children = Vec::with_capacity(node.children.len());
        let mut child_text = String::new();
        for (index, child) in node.children.iter().enumerate() {
            let child_position = self.nodes.len();
            path.push(index);
            self.append(child, Some(identity.clone()), policy, path)?;
            path.pop();
            let child = &self.nodes[child_position];
            children.push(child.identity.clone());
            if !child.semantic_text.is_empty() {
                if !child_text.is_empty() {
                    child_text.push(' ');
                }
                child_text.push_str(&child.semantic_text);
            }
        }
        let (info, text) = crate::accessibility::frame_local_info(node, &child_text, policy);
        let record = &mut self.nodes[position];
        record.children = children.into_boxed_slice();
        record.local_info = Arc::new(info);
        if !text.is_empty() {
            record.semantic_text = Arc::from(text);
        }
        Ok(())
    }
}

fn validate_layout(node: &WidgetNode) -> Result<(), FrameSnapshotError> {
    for (field, value) in [
        ("x", node.layout.x),
        ("y", node.layout.y),
        ("width", node.layout.width),
        ("height", node.layout.height),
    ] {
        if !value.is_finite() {
            return Err(FrameSnapshotError::NonFiniteLayout {
                node_id: node.id,
                field,
            });
        }
    }
    Ok(())
}

fn frame_semantic_node(
    semantic: &crate::accessibility::AccessibilityTreeNode,
    node_index: &HashMap<NodeId, usize>,
    nodes: &[FrameNode],
) -> Result<FrameSemanticNode, FrameSnapshotError> {
    validate_accessibility(semantic)?;
    let identity_for = |id: NodeId| {
        node_index
            .get(&id)
            .map(|&index| nodes[index].identity.clone())
            .ok_or(FrameSnapshotError::DanglingSemanticReference {
                node_id: semantic.id,
                referenced_id: id,
            })
    };
    let relationships = &semantic.relationships;
    let map_many = |ids: &[NodeId]| {
        ids.iter()
            .map(|id| identity_for(*id))
            .collect::<Result<Vec<_>, _>>()
            .map(Vec::into_boxed_slice)
    };
    Ok(FrameSemanticNode {
        info: semantic.info.clone(),
        bounds: semantic.bounds,
        parent: semantic.parent.map(identity_for).transpose()?,
        children: map_many(&semantic.children)?,
        relationships: FrameSemanticRelationships {
            labelled_by: map_many(&relationships.labelled_by)?,
            described_by: map_many(&relationships.described_by)?,
            controls: map_many(&relationships.controls)?,
            owns: map_many(&relationships.owns)?,
            details: map_many(&relationships.details)?,
            error_message: map_many(&relationships.error_message)?,
            tooltip_for: relationships.tooltip_for.map(identity_for).transpose()?,
            popover_trigger: relationships
                .popover_trigger
                .map(identity_for)
                .transpose()?,
            active_descendant: relationships
                .active_descendant
                .map(identity_for)
                .transpose()?,
        },
        derived: DerivedSemantics::default(),
    })
}

fn validate_accessibility(
    semantic: &crate::accessibility::AccessibilityTreeNode,
) -> Result<(), FrameSnapshotError> {
    for (field, value) in [
        ("value_min", semantic.info.state.value_min),
        ("value_max", semantic.info.state.value_max),
    ] {
        if value.is_some_and(|value| !value.is_finite()) {
            return Err(FrameSnapshotError::NonFiniteAccessibilityValue {
                node_id: semantic.id,
                field,
            });
        }
    }
    if !semantic.bounds.x.is_finite()
        || !semantic.bounds.y.is_finite()
        || !semantic.bounds.width.is_finite()
        || !semantic.bounds.height.is_finite()
    {
        return Err(FrameSnapshotError::NonFiniteLayout {
            node_id: semantic.id,
            field: "semantic bounds",
        });
    }
    Ok(())
}

fn semantic_fields(
    before: Option<&FrameSemanticNode>,
    after: Option<&FrameSemanticNode>,
) -> Vec<SemanticField> {
    let (Some(before), Some(after)) = (before, after) else {
        return (!matches!((before, after), (None, None)))
            .then(|| SemanticField::ALL.to_vec())
            .unwrap_or_default();
    };
    let mut fields = Vec::new();
    if before.parent != after.parent || before.children != after.children {
        fields.push(SemanticField::Tree);
    }
    if before.info.role != after.info.role {
        fields.push(SemanticField::Role);
    }
    if before.info.label != after.info.label {
        fields.push(SemanticField::Name);
    }
    if before.info.description != after.info.description {
        fields.push(SemanticField::Description);
    }
    if before.info.keyboard_shortcut != after.info.keyboard_shortcut {
        fields.push(SemanticField::KeyboardShortcut);
    }
    if before.info.focusable != after.info.focusable
        || before.info.activatable != after.info.activatable
    {
        fields.push(SemanticField::Focusability);
    }
    if before.info.focused != after.info.focused {
        fields.push(SemanticField::Focus);
    }
    if before.info.hidden != after.info.hidden || before.info.visible != after.info.visible {
        fields.push(SemanticField::Visibility);
    }
    if !accessibility_state_equal(&before.info.state, &after.info.state)
        || before.info.set_size != after.info.set_size
        || before.info.position_in_set != after.info.position_in_set
        || before.info.orientation != after.info.orientation
        || before.info.level != after.info.level
        || before.info.caret != after.info.caret
    {
        fields.push(SemanticField::State);
    }
    if !layout_equal(before.bounds, after.bounds) {
        fields.push(SemanticField::Bounds);
    }
    if before.relationships != after.relationships {
        fields.push(SemanticField::Relationships);
    }
    fields
}

fn layout_equal(left: LayoutRect, right: LayoutRect) -> bool {
    left.x == right.x
        && left.y == right.y
        && left.width == right.width
        && left.height == right.height
}

fn accessibility_state_equal(left: &AccessibilityState, right: &AccessibilityState) -> bool {
    left.disabled == right.disabled
        && left.checked == right.checked
        && left.expanded == right.expanded
        && left.selected == right.selected
        && left.pressed == right.pressed
        && left.busy == right.busy
        && left.invalid == right.invalid
        && left.required == right.required
        && left.value == right.value
        && float_option_equal(left.value_min, right.value_min)
        && float_option_equal(left.value_max, right.value_max)
}

fn float_option_equal(left: Option<f32>, right: Option<f32>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.to_bits() == right.to_bits(),
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Prop;
    use crate::accessibility::AccessibilityRole;

    #[derive(Clone, Copy)]
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0
        }
    }

    #[test]
    fn capture_keeps_nested_labels_in_direct_child_order() {
        let mut root = WidgetNode::new("button");
        root.accessibility.role = AccessibilityRole::Button;
        root.id = 1;
        for (index, label) in ["First", "", "Last"].into_iter().enumerate() {
            let mut row = WidgetNode::new("row");
            row.id = 2 + index as u64 * 2;
            let mut text = WidgetNode::new("text");
            text.id = row.id + 1;
            text.attributes.insert(Prop::Content, label.into());
            row.children.push(text);
            root.children.push(row);
        }
        let snapshot =
            FrameSnapshot::capture(&root, 1, FramePhaseStamps::complete(1), None).unwrap();
        let parent = snapshot.0.nodes.get(0);
        assert_eq!(&*parent.semantic_text, "First Last");
        assert_eq!(parent.local_info.label.as_deref(), Some("First Last"));
        assert_eq!(snapshot.node_path(7), Some([2, 0].as_slice()));
    }

    /// Targets in one branch share their walk from the root; the mutable
    /// walker reaches parents before descendants.
    #[test]
    fn live_paths_step_through_shared_prefixes_once() {
        let mut root = WidgetNode::new("box");
        root.id = 1;
        root.set_mesh_key("root");
        let mut next_id = 2;
        let mut chain = |depth: usize| {
            let mut node = WidgetNode::new("box");
            node.id = next_id;
            node.set_mesh_key(format!("n{next_id}"));
            next_id += 1;
            for _ in 0..depth {
                let mut parent = WidgetNode::new("box");
                parent.id = next_id;
                parent.set_mesh_key(format!("n{next_id}"));
                next_id += 1;
                parent.children.push(node);
                node = parent;
            }
            node
        };
        let mut branch = chain(5);
        let mut deepest = &mut branch;
        while !deepest.children.is_empty() {
            deepest = &mut deepest.children[0];
        }
        for _ in 0..4 {
            deepest.children.push(chain(0));
        }
        root.children.push(chain(2));
        root.children.push(branch);
        let snapshot =
            FrameSnapshot::capture(&root, 1, FramePhaseStamps::complete(1), None).unwrap();
        let mut leaf = &root.children[1];
        while !leaf.children.is_empty() {
            leaf = &leaf.children[0];
        }
        let parent = snapshot
            .node_path(leaf.id)
            .map(|path| path[..path.len() - 1].to_vec())
            .unwrap();
        let mut targets = vec![];
        let mut node = &root;
        for &index in &parent {
            node = &node.children[index];
        }
        targets.push(node.id);
        targets.extend(node.children.iter().map(|child| child.id));

        let mut visits = 0;
        let paths = snapshot
            .live_paths(&root, &targets, || visits += 1)
            .unwrap();
        // Six steps reach the parent; each of its four children is one more.
        assert_eq!(parent.len(), 6);
        assert_eq!(visits, 6 + 4);
        assert!(paths.is_sorted());
        assert_eq!(paths.len(), 5);

        let mut tree = root.clone();
        let mut seen = Vec::new();
        crate::for_each_node_at_paths_mut(&mut tree, &paths, |path, node| {
            seen.push((path.to_vec(), node.id));
        });
        let expected: Vec<_> = paths
            .iter()
            .map(|path| {
                let mut node = &root;
                for &index in *path {
                    node = &node.children[index];
                }
                (path.to_vec(), node.id)
            })
            .collect();
        assert_eq!(seen, expected);
    }

    fn generated_tree(seed: u64) -> WidgetNode {
        let mut random = Lcg(seed.max(1));
        let mut root = WidgetNode::new("box");
        root.id = 1;
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 480.0,
        };
        let child_count = (random.next() % 7 + 1) as usize;
        for index in 0..child_count {
            let mut child = WidgetNode::new(if index % 2 == 0 { "button" } else { "text" });
            child.id = 10 + index as u64;
            child.set_mesh_key(format!("root/item-{index}"));
            child.layout = LayoutRect {
                x: (index as f32) * 16.0,
                y: (random.next() % 120) as f32,
                width: 80.0 + (random.next() % 40) as f32,
                height: 24.0,
            };
            if child.tag == "button" {
                child.accessibility.role = AccessibilityRole::Button;
                child.accessibility.focusable = true;
                child
                    .attributes
                    .insert(Prop::AriaLabel, format!("item {index}"));
                child.state.set(NodeState::FOCUSED, random.next() & 1 == 0);
            } else {
                child
                    .attributes
                    .insert(Prop::Content, format!("item {index}"));
            }
            if random.next() & 3 == 0 {
                child.attributes.insert(Prop::AriaHidden, "true".into());
            }
            root.children.push(child);
        }
        root
    }

    fn assert_snapshot_invariants(snapshot: &FrameSnapshot) {
        assert!(snapshot.phases().is_complete());
        assert_eq!(snapshot.root().parent(), None);
        let identities: HashSet<_> = snapshot
            .nodes()
            .iter()
            .map(|node| node.identity().clone())
            .collect();
        assert_eq!(identities.len(), snapshot.nodes().len());
        for node in snapshot.nodes() {
            assert_eq!(
                snapshot.node(node.identity()).map(FrameNode::id),
                Some(node.id())
            );
            for child in node.children() {
                let child_node = snapshot.node(child).expect("child identity is present");
                assert_eq!(child_node.parent(), Some(node.identity()));
            }
            if let Some(semantic) = node.semantic() {
                for child in &semantic.children {
                    assert!(snapshot.node(child).is_some());
                }
            }
        }
    }

    #[test]
    fn property_generated_trees_preserve_snapshot_invariants() {
        for seed in 1..=256 {
            let tree = generated_tree(seed);
            let snapshot =
                FrameSnapshot::complete(&tree, seed, None).expect("valid generated tree");
            assert_snapshot_invariants(&snapshot);

            // Capturing copies the frame boundary: later live-tree mutation
            // cannot mutate any data previously handed to consumers.
            let root_tag = snapshot.root().tag().to_owned();
            let mut changed = tree;
            changed.tag = "changed-after-capture".into();
            assert_eq!(snapshot.root().tag(), root_tag);
        }
    }

    #[test]
    fn semantic_diff_matches_keyed_nodes_after_reordering() {
        let mut first = generated_tree(1);
        let mut second = first.clone();
        second.children.reverse();
        for (index, child) in second.children.iter_mut().enumerate() {
            child.id = 100 + index as u64;
        }

        first.children[0]
            .attributes
            .insert(Prop::AriaHidden, "false".into());
        let before = FrameSnapshot::complete(&first, 1, None).expect("first frame");
        let after = FrameSnapshot::complete(&second, 2, Some(&before)).expect("second frame");
        assert!(after.semantic_diff().added().next().is_none());
        assert!(after.semantic_diff().removed().next().is_none());
        assert!(
            after
                .semantic_diff()
                .updated()
                .any(|change| change.fields.contains(&SemanticField::Tree))
        );

        first.children[0]
            .attributes
            .insert(Prop::AriaLabel, "new label".into());
        first.children[0]
            .attributes
            .insert(Prop::AriaHidden, "false".into());
        let relabelled =
            FrameSnapshot::complete(&first, 3, Some(&before)).expect("relabelled frame");
        let change = relabelled
            .semantic_diff()
            .updated()
            .find(|change| change.identity.mesh_key() == Some("root/item-0"))
            .expect("label change is reported");
        assert_eq!(change.fields.as_ref(), &[SemanticField::Name]);
    }

    #[test]
    fn shortcut_changes_are_reported_by_full_and_dirty_snapshots() {
        let mut root = WidgetNode::new("box");
        root.id = 1;
        root.set_mesh_key("root");
        let mut button = WidgetNode::new("button");
        button.id = 2;
        button.set_mesh_key("root/button");
        button.accessibility.role = AccessibilityRole::Button;
        root.children.push(button);

        let mut before = FrameSnapshot::complete(&root, 1, None).unwrap();
        for (revision, shortcut) in [(2, Some("Ctrl+A")), (3, Some("Ctrl+B")), (4, None)] {
            root.children[0].accessibility.keyboard_shortcut = shortcut.map(str::to_owned);
            let full = FrameSnapshot::complete(&root, revision, Some(&before)).unwrap();
            let dirty = FrameSnapshot::capture_dirty(
                &root,
                revision,
                FramePhaseStamps::complete(revision),
                &before,
                &HashSet::from([2]),
            )
            .unwrap();
            assert_eq!(dirty.semantic_diff().changes(), full.semantic_diff().changes());
            let changes = full.semantic_diff().changes();
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].kind, SemanticChangeKind::Updated);
            assert_eq!(changes[0].fields.as_ref(), &[SemanticField::KeyboardShortcut]);
            before = full;
        }
        let unchanged = FrameSnapshot::complete(&root, 5, Some(&before)).unwrap();
        assert!(unchanged.semantic_diff().changes().is_empty());
        assert!(FrameSnapshot::complete(&root, 6, None).unwrap().semantic_diff().added()
            .all(|change| change.fields.contains(&SemanticField::KeyboardShortcut)));
    }

    #[test]
    fn snapshot_rejects_duplicate_identities_and_non_finite_geometry() {
        let mut duplicate = generated_tree(1);
        duplicate.children[1].set_mesh_key("root/item-0");
        assert!(matches!(
            FrameSnapshot::complete(&duplicate, 1, None),
            Err(FrameSnapshotError::DuplicateIdentity { .. })
        ));

        let mut duplicate_id = generated_tree(1);
        duplicate_id.children[1].set_mesh_key("root/item-unique");
        duplicate_id.children[1].id = duplicate_id.children[0].id;
        assert!(matches!(
            FrameSnapshot::complete(&duplicate_id, 1, None),
            Err(FrameSnapshotError::DuplicateNodeId { .. })
        ));

        let mut non_finite = generated_tree(1);
        non_finite.children[0].layout.width = f32::NAN;
        assert!(matches!(
            FrameSnapshot::complete(&non_finite, 1, None),
            Err(FrameSnapshotError::NonFiniteLayout { .. })
        ));
    }

    #[test]
    fn snapshot_rejects_unknown_element_tags_before_semantic_projection() {
        let root = WidgetNode::new("not-an-element");

        assert!(matches!(
            FrameSnapshot::capture(&root, 1, FramePhaseStamps::complete(1), None),
            Err(FrameSnapshotError::UnknownElementTag { ref tag, .. })
                if tag == "not-an-element"
        ));
    }

    #[test]
    fn hidden_popovers_update_trigger_expansion_in_full_and_dirty_frames() {
        let mut root = WidgetNode::new("box");
        let mut trigger = WidgetNode::new("button");
        trigger.attributes.insert(Prop::Ref, "trigger".into());
        trigger.attributes.insert(Prop::AriaExpanded, "true".into());
        let trigger_id = trigger.id;
        root.children.push(trigger);

        let mut wrapper = WidgetNode::new("box");
        wrapper.mark_promoted_popover();
        wrapper.attributes.insert(Prop::Hidden, "true".into());
        for _ in 0..2 {
            let mut popover = WidgetNode::new("box");
            popover
                .attributes
                .insert(Prop::DataMeshElement, "popover".into());
            popover.attributes.insert(Prop::AnchorRef, "trigger".into());
            popover.attributes.insert(Prop::Open, "false".into());
            wrapper.children.push(popover);
        }
        root.children.push(wrapper);

        let expanded = |frame: &FrameSnapshot| {
            frame
                .node_by_id(trigger_id)
                .unwrap()
                .semantic()
                .unwrap()
                .info
                .state
                .expanded
        };
        let mut previous = FrameSnapshot::complete(&root, 1, None).unwrap();
        assert_eq!(expanded(&previous), Some(false));

        for (step, (popup, open, expected)) in [
            (0, true, true),
            (1, true, true),
            (0, false, true),
            (1, false, false),
        ]
        .into_iter()
        .enumerate()
        {
            let popover = &mut root.children[1].children[popup];
            popover.attributes.insert(Prop::Open, open.to_string());
            let popover_id = popover.id;
            let revision = step as u64 + 2;
            let dirty = FrameSnapshot::capture_dirty(
                &root,
                revision,
                FramePhaseStamps::complete(revision),
                &previous,
                &HashSet::from([popover_id]),
            )
            .unwrap();
            let full = FrameSnapshot::complete(&root, revision, Some(&previous)).unwrap();
            assert!(dirty.node_by_id(popover_id).unwrap().semantic().is_none());
            assert_eq!(expanded(&dirty), Some(expected));
            assert_eq!(expanded(&dirty), expanded(&full));
            assert_eq!(
                dirty.semantic_diff().changes(),
                full.semantic_diff().changes()
            );
            previous = dirty;
        }
    }

    /// `capture_dirty` shares clean records and reprojects only the dirty ones,
    /// their name-bearing ancestors, and their ARIA text consumers. Its result
    /// must be indistinguishable from a full capture of the same tree — the
    /// same nodes, the same semantics, and the same semantic diff.
    #[test]
    fn dirty_capture_matches_a_full_capture() {
        fn assert_equivalent(dirty: &FrameSnapshot, full: &FrameSnapshot, case: &str) {
            assert_eq!(
                dirty.nodes().len(),
                full.nodes().len(),
                "node count: {case}"
            );
            for (left, right) in dirty.nodes().iter().zip(full.nodes()) {
                assert_eq!(left.identity(), right.identity(), "identity: {case}");
                // These projections carry no `PartialEq`, and their debug form
                // is the complete field set, so it is the comparison.
                assert_eq!(
                    format!("{:?}", left.layout()),
                    format!("{:?}", right.layout()),
                    "layout: {case}"
                );
                assert_eq!(
                    format!("{:?}", left.state()),
                    format!("{:?}", right.state()),
                    "state: {case}"
                );
                assert_eq!(
                    format!("{:?}", left.semantic()),
                    format!("{:?}", right.semantic()),
                    "semantics for {:?}: {case}",
                    left.identity()
                );
            }
            assert_eq!(
                dirty.semantic_diff().changes(),
                full.semantic_diff().changes(),
                "semantic diff: {case}"
            );
        }

        for seed in 1..12u64 {
            let mut root = generated_tree(seed);
            // A label relationship so the reprojection of ARIA text consumers
            // is exercised, not just the changed node itself.
            let labeller = root.children[0].mesh_key().unwrap().to_string();
            if root.children.len() > 1 {
                root.children[1]
                    .attributes
                    .insert(Prop::AriaLabelledby, labeller);
            }
            let base = FrameSnapshot::complete(&root, 1, None).expect("base snapshot");

            for (revision, case) in [(2u64, "label"), (3, "layout"), (4, "state")] {
                let target = &mut root.children[0];
                match case {
                    "label" => {
                        target
                            .attributes
                            .insert(Prop::AriaLabel, format!("renamed {revision}"));
                    }
                    "layout" => target.layout.width += 7.0,
                    _ => target.state.toggle(NodeState::HOVERED),
                }
                let changed = HashSet::from([target.id]);

                let dirty = FrameSnapshot::capture_dirty(
                    &root,
                    revision,
                    FramePhaseStamps::complete(revision),
                    &base,
                    &changed,
                )
                .unwrap_or_else(|error| panic!("dirty capture for {case}: {error}"));
                let full = FrameSnapshot::capture(
                    &root,
                    revision,
                    FramePhaseStamps::complete(revision),
                    Some(&base),
                )
                .expect("full capture");
                assert_equivalent(&dirty, &full, &format!("seed {seed}, {case}"));
            }
        }
    }

    #[test]
    fn dirty_normalization_matches_full_including_inherited_policy_and_names() {
        fn compare(left: &WidgetNode, right: &WidgetNode) {
            assert_eq!(
                format!("{:?}", left.accessibility),
                format!("{:?}", right.accessibility),
                "node {}",
                left.id
            );
            for (left, right) in left.children.iter().zip(&right.children) {
                compare(left, right);
            }
        }
        for seed in 1..12 {
            let mut original = generated_tree(seed);
            original.children[0].attributes.remove(Prop::AriaLabel);
            original.children[0].attributes.remove(Prop::AriaHidden);
            let mut label = WidgetNode::new("text");
            label.id = 500;
            label.set_mesh_key("root/item-0/label");
            label
                .attributes
                .insert(Prop::Content, "descendant name".into());
            original.children[0].children.push(label);
            crate::normalize_accessibility(&mut original);
            let previous = FrameSnapshot::complete(&original, 1, None).unwrap();
            for case in [
                "text",
                "hidden",
                "disabled",
                "focus",
                "restyle",
                "structural",
            ] {
                let mut root = original.clone();
                let target = &mut root.children[0];
                let id = if case == "text" {
                    target.children[0].id
                } else {
                    target.id
                };
                match case {
                    "text" => {
                        target.children[0]
                            .attributes
                            .insert(Prop::Content, "replacement".into());
                    }
                    "hidden" => {
                        target.attributes.insert(Prop::AriaHidden, "true".into());
                    }
                    "disabled" => {
                        target.attributes.insert(Prop::Disabled, "true".into());
                    }
                    "focus" => {
                        target.state.set(NodeState::FOCUSED, true);
                    }
                    "restyle" => {
                        target.children[0].computed_style.display = crate::style::Display::None;
                    }
                    _ => {
                        target.children.push(WidgetNode::new("text"));
                    }
                }
                let mut full = root.clone();
                crate::normalize_accessibility(&mut full);
                previous.normalize_accessibility_dirty(
                    &mut root,
                    &HashSet::from([id]),
                    &if case == "restyle" {
                        HashSet::from([id])
                    } else {
                        HashSet::new()
                    },
                );
                compare(&root, &full);
            }
        }
    }

    #[test]
    #[ignore = "release profile for computed styles in full frame snapshots"]
    fn transition_snapshot_profile() {
        for count in [1, 15] {
            let mut tree = WidgetNode::new("column");
            for index in 0..512 {
                let mut node = WidgetNode::new("box");
                if count > 1 {
                    node.computed_style.transitions = (0..count)
                        .map(|entry| crate::style::TransitionStyle {
                            duration_ms: index + entry,
                            ..Default::default()
                        })
                        .collect();
                }
                tree.children.push(node);
            }
            crate::normalize_accessibility(&mut tree);
            for _ in 0..5 {
                let start = std::time::Instant::now();
                for revision in 1..=100 {
                    std::hint::black_box(FrameSnapshot::complete(&tree, revision, None).unwrap());
                }
                eprintln!("capture {count} {:.3}", start.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }

    #[test]
    #[ignore = "release-only semantic finalization benchmark"]
    fn dirty_semantic_finalization_benchmark() {
        let mut tree = WidgetNode::new("column");
        for index in 0..1024 {
            let mut label = WidgetNode::new("text");
            label
                .attributes
                .insert(Prop::Content, format!("label {index}"));
            tree.children.push(label);
        }
        crate::normalize_accessibility(&mut tree);
        let base = FrameSnapshot::complete(&tree, 1, None).unwrap();
        let id = tree.children[512].id;
        let dirty = HashSet::from([id]);
        let mut full_tree = tree.clone();
        let start = std::time::Instant::now();
        for revision in 2..102 {
            full_tree.children[512]
                .state
                .set(NodeState::FOCUSED, revision % 2 == 0);
            crate::normalize_accessibility(&mut full_tree);
            std::hint::black_box(
                FrameSnapshot::complete(&full_tree, revision, Some(&base)).unwrap(),
            );
        }
        let full = start.elapsed();
        let start = std::time::Instant::now();
        for revision in 2..102 {
            tree.children[512]
                .state
                .set(NodeState::FOCUSED, revision % 2 == 0);
            base.normalize_accessibility_dirty(&mut tree, &dirty, &HashSet::new());
            std::hint::black_box(
                FrameSnapshot::capture_dirty(
                    &tree,
                    revision,
                    FramePhaseStamps::complete(revision),
                    &base,
                    &dirty,
                )
                .unwrap(),
            );
        }
        let scoped = start.elapsed();
        eprintln!(
            "semantic finalization: 1025 nodes, 100 leaf-focus frames: full {full:?}, scoped {scoped:?}"
        );
    }

    /// Structural edits are outside the dirty contract and must take the full
    /// capture path rather than patching stale records.
    /// Facts only the whole tree yields (an option's role and position, what a
    /// combobox points at) survive a frame that captures single nodes.
    #[test]
    fn dirty_capture_keeps_options_numbered_and_moves_the_active_descendant() {
        let mut root = WidgetNode::new("box");
        let mut field = WidgetNode::new("input");
        field.attributes.insert(Prop::Listbox, "results".into());
        field.attributes.insert(Prop::AriaLabel, "City".into());
        field
            .state
            .set(NodeState::FOCUSED | NodeState::FOCUS_VISIBLE, true);
        let mut list = WidgetNode::new("list");
        list.attributes.insert(Prop::Ref, "results".into());
        list.attributes.insert(Prop::Role, "listbox".into());
        for index in 0..3 {
            let mut item = WidgetNode::new("list-item");
            item.attributes
                .insert(Prop::Content, format!("City {index}"));
            list.children.push(item);
        }
        list.children[0].state.set(NodeState::FOCUS_VISIBLE, true);
        let (field_id, list_id) = (field.id, list.id);
        let items: Vec<NodeId> = list.children.iter().map(|item| item.id).collect();
        root.children = vec![field, list].into();
        let first = FrameSnapshot::capture(&root, 1, FramePhaseStamps::complete(1), None).unwrap();

        root.children[1].children[0]
            .state
            .set(NodeState::FOCUS_VISIBLE, false);
        root.children[1].children[1]
            .state
            .set(NodeState::FOCUS_VISIBLE, true);
        let second = FrameSnapshot::capture_dirty(
            &root,
            2,
            FramePhaseStamps::complete(2),
            &first,
            &HashSet::from([items[0], items[1]]),
        )
        .unwrap();

        let semantic = |snapshot: &FrameSnapshot, id: NodeId| {
            snapshot.node_by_id(id).unwrap().semantic().unwrap().clone()
        };
        let active = |snapshot: &FrameSnapshot, id: NodeId| {
            let identity = semantic(snapshot, id).relationships.active_descendant?;
            Some(snapshot.node(&identity).unwrap().id())
        };
        assert_eq!(active(&first, field_id), Some(items[0]));
        assert_eq!(active(&second, field_id), Some(items[1]));
        assert_eq!(active(&second, list_id), Some(items[1]));
        for (index, id) in items.iter().enumerate() {
            let option = semantic(&second, *id).info;
            assert_eq!(option.role, AccessibilityRole::Option);
            assert_eq!(option.position_in_set, Some(index as u32 + 1));
            assert_eq!(option.set_size, Some(3));
        }
    }

    #[test]
    fn dirty_capture_falls_back_for_structural_change() {
        let mut root = generated_tree(3);
        let base = FrameSnapshot::complete(&root, 1, None).expect("base snapshot");

        let mut added = WidgetNode::new("text");
        added.id = 900;
        added.set_mesh_key("root/added");
        added.layout = LayoutRect {
            x: 0.0,
            y: 400.0,
            width: 40.0,
            height: 16.0,
        };
        root.children.push(added);

        let dirty = FrameSnapshot::capture_dirty(
            &root,
            2,
            FramePhaseStamps::complete(2),
            &base,
            &HashSet::from([root.id]),
        )
        .expect("structural change falls back rather than failing");
        let full = FrameSnapshot::capture(&root, 2, FramePhaseStamps::complete(2), Some(&base))
            .expect("full capture");
        assert_eq!(dirty.nodes().len(), full.nodes().len());
        assert_eq!(dirty.nodes().len(), base.nodes().len() + 1);
    }

    #[test]
    fn phase_stamps_are_ordered_and_explicit() {
        let partial = FramePhaseStamps::up_to(FramePhase::LaidOut, 7);
        assert_eq!(partial.stamp(FramePhase::TreeBuilt).unwrap().revision(), 7);
        assert_eq!(
            partial.stamp(FramePhase::LaidOut).unwrap().phase(),
            FramePhase::LaidOut
        );
        assert!(partial.stamp(FramePhase::SemanticsReady).is_none());
        assert!(!partial.is_complete());

        let complete = FramePhaseStamps::complete(8);
        assert!(complete.is_complete());
        assert_eq!(
            complete.latest().unwrap().phase(),
            FramePhase::SemanticsReady
        );
    }
}

#[cfg(test)]
mod retained_structure_tests {
    use super::*;
    use crate::Prop;

    #[test]
    fn semantic_reindex_reuses_validated_structure() {
        for count in [16, 1024] {
            let mut root = WidgetNode::new("column");
            for index in 0..count {
                let mut child = WidgetNode::new("text");
                child.set_mesh_key(format!("item{index}"));
                child.attributes.insert(Prop::Content, "label".into());
                root.children.push(child);
            }
            let mut previous = FrameSnapshot::complete(&root, 1, None).unwrap();
            for stage in 0..2 {
                let child = &mut root.children[count - 1];
                if stage == 0 {
                    child.attributes.insert(Prop::AriaHidden, "true".into());
                } else {
                    child.attributes.remove(Prop::AriaHidden);
                    child
                        .attributes
                        .insert(Prop::AriaLabelledby, "item0".into());
                }
                let dirty = HashSet::from([child.id]);
                let scope = crate::frame_work::Scope::new(true);
                let actual = FrameSnapshot::capture_dirty(
                    &root,
                    stage + 2,
                    FramePhaseStamps::complete(stage + 2),
                    &previous,
                    &dirty,
                )
                .unwrap();
                assert_eq!(scope.snapshot()["validation"], 0);
                drop(scope);
                let full = FrameSnapshot::complete(&root, stage + 2, Some(&previous)).unwrap();
                assert_eq!(
                    actual
                        .nodes()
                        .iter()
                        .map(|node| format!("{node:?}"))
                        .collect::<Vec<_>>(),
                    full.nodes()
                        .iter()
                        .map(|node| format!("{node:?}"))
                        .collect::<Vec<_>>()
                );
                assert_eq!(
                    actual.semantic_diff().changes(),
                    full.semantic_diff().changes()
                );
                previous = actual;
            }
            root.children[count - 1].tag = "invalid-tag".into();
            let dirty = HashSet::from([root.children[count - 1].id]);
            let scope = crate::frame_work::Scope::new(true);
            assert!(
                FrameSnapshot::capture_dirty(
                    &root,
                    4,
                    FramePhaseStamps::complete(4),
                    &previous,
                    &dirty
                )
                .is_err()
            );
            assert!(scope.snapshot()["validation"] > 0);
        }
    }
}

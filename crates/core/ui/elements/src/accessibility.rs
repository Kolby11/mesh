/// Accessibility tree — semantic representation for AT-SPI and screen readers.
use crate::Prop;
use crate::attributes::ResolvedAttributeValueRef;
use crate::interaction_contract::{InteractionTarget, NodeEligibility};
use crate::layout::LayoutRect;
use crate::tree::{NodeId, NodeState, WidgetNode, WidgetTreeValidationError, validate_widget_tree};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Accessibility roles for semantic tree construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessibilityRole {
    Button,
    Slider,
    Label,
    TextInput,
    Checkbox,
    Switch,
    Region,
    List,
    ListItem,
    Image,
    Toolbar,
    Menu,
    MenuItem,
    Dialog,
    Alert,
    Status,
    ProgressBar,
    Tab,
    TabPanel,
    Separator,
    TabList,
    Heading,
    /// A text field that drives a list of options (`listbox="ref"`).
    Combobox,
    ListBox,
    /// One choice in a [`AccessibilityRole::ListBox`].
    Option,
    Radio,
    RadioGroup,
    #[serde(untagged)]
    Custom(String),
}

impl std::fmt::Display for AccessibilityRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Custom(s) => write!(f, "{s}"),
            other => write!(f, "{other:?}"),
        }
    }
}

impl AccessibilityRole {
    /// Canonical kebab-case role name.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Button => "button",
            Self::Slider => "slider",
            Self::Label => "label",
            Self::TextInput => "text-input",
            Self::Checkbox => "checkbox",
            Self::Switch => "switch",
            Self::Region => "region",
            Self::List => "list",
            Self::ListItem => "list-item",
            Self::Image => "image",
            Self::Toolbar => "toolbar",
            Self::Menu => "menu",
            Self::MenuItem => "menu-item",
            Self::Dialog => "dialog",
            Self::Alert => "alert",
            Self::Status => "status",
            Self::ProgressBar => "progress-bar",
            Self::Tab => "tab",
            Self::TabPanel => "tab-panel",
            Self::Separator => "separator",
            Self::TabList => "tab-list",
            Self::Heading => "heading",
            Self::Combobox => "combobox",
            Self::ListBox => "listbox",
            Self::Option => "option",
            Self::Radio => "radio",
            Self::RadioGroup => "radio-group",
            Self::Custom(custom) => custom.as_str(),
        }
    }

    /// Parse an author-facing role name while keeping unknown roles available
    /// to automation and downstream accessibility adapters.
    pub fn from_name(role: &str) -> Self {
        match role.trim().to_ascii_lowercase().as_str() {
            "button" => Self::Button,
            "slider" => Self::Slider,
            "label" => Self::Label,
            "text-input" | "textinput" | "text_input" | "textbox" | "searchbox" => Self::TextInput,
            "checkbox" => Self::Checkbox,
            "switch" => Self::Switch,
            "region" => Self::Region,
            "list" => Self::List,
            "list-item" | "listitem" | "list_item" => Self::ListItem,
            "image" | "img" => Self::Image,
            "toolbar" => Self::Toolbar,
            "menu" | "menubar" => Self::Menu,
            "menu-item" | "menuitem" | "menu_item" => Self::MenuItem,
            "dialog" | "alertdialog" => Self::Dialog,
            "alert" => Self::Alert,
            "status" => Self::Status,
            "progress-bar" | "progressbar" | "progress_bar" | "meter" => Self::ProgressBar,
            "tab" => Self::Tab,
            "tab-list" | "tablist" | "tab_list" => Self::TabList,
            "tab-panel" | "tabpanel" | "tab_panel" => Self::TabPanel,
            "separator" => Self::Separator,
            "heading" => Self::Heading,
            "combobox" | "combo-box" => Self::Combobox,
            "listbox" | "list-box" => Self::ListBox,
            "option" => Self::Option,
            "radio" => Self::Radio,
            "radio-group" | "radiogroup" | "radio_group" => Self::RadioGroup,
            custom => Self::Custom(custom.to_string()),
        }
    }

    /// Whether the role groups other nodes. A container is named only by its
    /// author: its text belongs to the nodes inside it, and repeating all of it
    /// as the container's name would make a screen reader read it twice.
    pub fn is_container(&self) -> bool {
        match self {
            Self::Region
            | Self::List
            | Self::ListBox
            | Self::Menu
            | Self::Toolbar
            | Self::Dialog
            | Self::TabList
            | Self::TabPanel
            | Self::RadioGroup => true,
            Self::Custom(role) => matches!(
                role.as_str(),
                "group"
                    | "grid"
                    | "table"
                    | "row"
                    | "tree"
                    | "navigation"
                    | "main"
                    | "banner"
                    | "contentinfo"
                    | "complementary"
                    | "search"
                    | "form"
                    | "feed"
                    | "log"
                    | "article"
                    | "application"
                    | "document"
                    | "none"
                    | "presentation"
                    | "generic"
            ),
            _ => false,
        }
    }

    /// Whether a user operates a node of this role, so it needs a name and a
    /// way to reach it with the keyboard.
    pub fn is_control(&self) -> bool {
        matches!(
            self,
            Self::Button
                | Self::Slider
                | Self::TextInput
                | Self::Checkbox
                | Self::Switch
                | Self::MenuItem
                | Self::Tab
                | Self::Combobox
                | Self::Option
                | Self::Radio
        ) || matches!(self, Self::Custom(role) if role == "link")
    }
}

/// The caret of a text input and the other end of its selection, as UTF-8
/// byte offsets into the input's value. Both are equal without a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AccessibilityCaret {
    pub anchor: usize,
    pub focus: usize,
}

/// Axis along which a composite widget's items are laid out and navigated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessibilityOrientation {
    Horizontal,
    Vertical,
}

impl AccessibilityOrientation {
    fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "horizontal" => Some(Self::Horizontal),
            "vertical" => Some(Self::Vertical),
            _ => None,
        }
    }
}

/// Accessibility metadata for a single widget node.
#[derive(Debug, Clone, PartialEq)]
pub struct AccessibilityInfo {
    pub role: AccessibilityRole,
    pub label: Option<String>,
    pub description: Option<String>,
    pub focusable: bool,
    /// Activating the node does something: it has an `onclick` or
    /// `onactivate` handler, or it is a native choice (switch, checkbox,
    /// radio, option) that activation toggles or picks.
    pub activatable: bool,
    pub focused: bool,
    /// True when author, ARIA, or resolved style state removes this node from
    /// the semantic tree. The node remains in the live widget tree so layout,
    /// animation, and shell promotion can still use it.
    pub hidden: bool,
    /// Resolved visibility after applying ancestor and local hidden state.
    pub visible: bool,
    pub state: AccessibilityState,
    pub keyboard_shortcut: Option<String>,
    /// Number of items in the set this node belongs to, when the set is larger
    /// than the nodes built for it (a windowed list).
    pub set_size: Option<u32>,
    /// One-based position of this node in its set.
    pub position_in_set: Option<u32>,
    /// Authored `aria-orientation`; a tab list without one is horizontal.
    pub orientation: Option<AccessibilityOrientation>,
    /// Heading or hierarchical level (`aria-level`, valid integer `1..=6`).
    pub level: Option<u8>,
    /// Where the caret of a focused text input is; never set for a masked one.
    pub caret: Option<AccessibilityCaret>,
}

impl Default for AccessibilityInfo {
    fn default() -> Self {
        Self {
            role: AccessibilityRole::Region,
            label: None,
            description: None,
            focusable: false,
            activatable: false,
            focused: false,
            hidden: false,
            visible: true,
            state: AccessibilityState::default(),
            keyboard_shortcut: None,
            set_size: None,
            position_in_set: None,
            orientation: None,
            level: None,
            caret: None,
        }
    }
}

/// Return the focus state to expose in a semantic snapshot.
///
/// `NodeState::focused` is the live interaction state and therefore the
/// canonical source for accessibility focus. `AccessibilityInfo::focused` is
/// retained as a compatibility projection for callers that inspect the live
/// node, but it must not be used to build a snapshot because it can lag behind
/// input dispatch.
#[inline]
pub fn live_accessibility_focus(node: &WidgetNode) -> bool {
    node.state.contains(NodeState::FOCUSED)
}

/// Dynamic state for accessibility.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccessibilityState {
    pub disabled: bool,
    pub checked: Option<bool>,
    pub expanded: Option<bool>,
    pub selected: bool,
    pub pressed: bool,
    pub busy: bool,
    pub invalid: bool,
    pub required: bool,
    pub value: Option<String>,
    pub value_min: Option<f32>,
    pub value_max: Option<f32>,
}

/// A node in the flat accessibility tree.
#[derive(Debug, Clone)]
pub struct AccessibilityTreeNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub info: AccessibilityInfo,
    pub bounds: LayoutRect,
    pub relationships: AccessibilityRelationships,
}

/// Resolved relationships between visible semantic nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccessibilityRelationships {
    pub labelled_by: Vec<NodeId>,
    pub described_by: Vec<NodeId>,
    pub controls: Vec<NodeId>,
    pub owns: Vec<NodeId>,
    pub details: Vec<NodeId>,
    pub error_message: Vec<NodeId>,
    pub tooltip_for: Option<NodeId>,
    pub popover_trigger: Option<NodeId>,
    /// The option a focused combobox, or the list box it drives, presents as
    /// current while keyboard focus stays in the text field (the
    /// `aria-activedescendant` relation). The option may sit in a promoted
    /// popup, outside this tree's nodes.
    pub active_descendant: Option<NodeId>,
}

/// Flat accessibility tree extracted from a widget tree.
#[derive(Debug, Clone)]
pub struct AccessibilityTree {
    pub nodes: Vec<AccessibilityTreeNode>,
}

impl AccessibilityTree {
    /// Build a flat accessibility tree from a laid-out widget tree.
    pub fn from_widget_tree(root: &WidgetNode) -> Self {
        match Self::try_from_widget_tree(root) {
            Ok(tree) => tree,
            Err(error) => {
                tracing::error!(
                    target: "mesh::accessibility",
                    error = %error,
                    "rejecting invalid widget tree before accessibility projection"
                );
                Self { nodes: Vec::new() }
            }
        }
    }

    /// Build a flat accessibility tree, rejecting invalid identity or element
    /// definitions before any semantic node is projected.
    pub fn try_from_widget_tree(root: &WidgetNode) -> Result<Self, WidgetTreeValidationError> {
        validate_widget_tree(root)?;
        Ok(Self::from_validated_widget_tree(root).0)
    }

    /// Project a validated tree and return the resolved (popover, trigger)
    /// dependencies, including popovers omitted from the semantic tree.
    pub(crate) fn from_validated_widget_tree(root: &WidgetNode) -> (Self, Vec<(NodeId, NodeId)>) {
        let mut scan = ProjectionScan::default();
        let Some(mut root) = build_snapshot_node(root, NodeEligibility::ROOT, &mut scan) else {
            return (Self { nodes: Vec::new() }, Vec::new());
        };
        let ProjectionScan {
            popovers,
            hidden_list_boxes,
            active_descendant,
        } = scan;
        let mut index = std::collections::HashMap::new();
        collect_reference_index(&root, &mut index);
        let mut reference_text = std::collections::HashMap::new();
        collect_reference_text(&root, &mut reference_text);
        apply_reference_text(&mut root, &index, &reference_text);
        number_tab_sets(&mut root);
        number_option_sets(&mut root);
        let mut nodes = Vec::new();
        let mut comboboxes = Vec::new();
        flatten_snapshot_node(&root, None, &index, &mut nodes, &mut comboboxes);
        relate_comboboxes(
            &mut nodes,
            &comboboxes,
            &index,
            &hidden_list_boxes,
            active_descendant,
        );
        let mut expanded = HashMap::<NodeId, (bool, bool)>::new();
        let mut anchors = Vec::new();
        for popover in popovers {
            if let Some(&trigger) = index.get(popover.anchor) {
                anchors.push((popover.id, trigger));
                let (open, toggles) = expanded.entry(trigger).or_default();
                *open |= popover.open;
                *toggles |= popover.toggles;
            }
        }
        if !expanded.is_empty() {
            for node in &mut nodes {
                if let Some(&(open, toggles)) = expanded.get(&node.id) {
                    node.info.state.expanded = Some(open);
                    node.info.activatable |= toggles;
                }
            }
        }
        (Self { nodes }, anchors)
    }

    /// Publish the current semantic projection under an explicit name at
    /// integration boundaries such as AccessKit and automation.
    pub fn publish(root: &WidgetNode) -> Self {
        Self::from_widget_tree(root)
    }
}

/// Normalize live node metadata after its children have been constructed.
///
/// This mutates only the semantic projection; authored attributes, layout,
/// and interaction state remain the source of truth for their own domains.
pub fn normalize_accessibility(root: &mut WidgetNode) {
    if let Err(error) = validate_widget_tree(root) {
        tracing::error!(
            target: "mesh::accessibility",
            error = %error,
            "rejecting invalid widget tree before accessibility normalization"
        );
        return;
    }
    normalize_accessibility_with_validated_structure(root);
}

/// Normalize a tree whose identity and element contracts were already
/// validated. Callers must revalidate after changing tags, identities or children.
#[doc(hidden)]
pub fn normalize_accessibility_with_validated_structure(root: &mut WidgetNode) {
    normalize_node(root, NodeEligibility::ROOT, false);
}

/// Normalize compiler intermediates while leaving finalized component memo
/// subtrees intact. Their inherited eligibility and runtime state must be
/// refreshed by the host's final normalization after annotation and layout.
#[doc(hidden)]
pub fn normalize_accessibility_before_finalization(root: &mut WidgetNode) {
    if validate_widget_tree(root).is_ok() {
        normalize_validated_accessibility_before_finalization(root);
    }
}

/// Preserve finalized memo subtrees on a compiler tree already checked by
/// `validate_widget_tree`. Only geometry may have changed since validation.
#[doc(hidden)]
pub fn normalize_validated_accessibility_before_finalization(root: &mut WidgetNode) {
    normalize_node(root, NodeEligibility::ROOT, true);
}

/// Normalize live semantic metadata after validating the complete tree.
pub fn try_normalize_accessibility(root: &mut WidgetNode) -> Result<(), WidgetTreeValidationError> {
    validate_widget_tree(root)?;
    normalize_node(root, NodeEligibility::ROOT, false);
    Ok(())
}

#[derive(Debug, Clone)]
struct RawRelationships {
    labelled_by: Vec<String>,
    described_by: Vec<String>,
    controls: Vec<String>,
    owns: Vec<String>,
    details: Vec<String>,
    error_message: Vec<String>,
    tooltip_for: Option<String>,
    popover_trigger: Option<String>,
    /// The `listbox` reference of a combobox text field.
    list_box: Option<String>,
}

impl Default for RawRelationships {
    fn default() -> Self {
        Self {
            labelled_by: Vec::new(),
            described_by: Vec::new(),
            controls: Vec::new(),
            owns: Vec::new(),
            details: Vec::new(),
            error_message: Vec::new(),
            tooltip_for: None,
            popover_trigger: None,
            list_box: None,
        }
    }
}

#[derive(Debug, Clone)]
struct SnapshotNode {
    id: NodeId,
    info: AccessibilityInfo,
    bounds: LayoutRect,
    relations: RawRelationships,
    reference_names: Vec<String>,
    children: Vec<SnapshotNode>,
    visible_text: String,
}

#[derive(Debug, Clone)]
struct SnapshotReferenceText {
    label: Option<String>,
    description: Option<String>,
    visible_text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct FinalizedAccessibility {
    attributes: crate::attributes::AttributeMap,
    tag: String,
    state: crate::tree::NodeState,
    baseline: Option<AccessibilityInfo>,
    info: AccessibilityInfo,
    policy: NodeEligibility,
    text: String,
    caret: (Option<usize>, Option<(usize, usize)>),
}

impl FinalizedAccessibility {
    pub(crate) fn matches_node(&self, node: &WidgetNode) -> bool {
        self.attributes == node.attributes
            && self.tag == node.tag
            && self.state == node.state
            && self.baseline.as_ref() == node.accessibility_baseline()
            && self.info == node.accessibility
            && self.caret == (node.input_cursor, node.input_selection)
    }
}

/// Normalize validated memo clones, preserving clean semantic subtrees and
/// their cached text. Callers must validate finalization inputs bottom-up
/// after runtime annotation. The complete identity guard still runs.
#[doc(hidden)]
pub fn normalize_accessibility_finalized_memo(root: &mut WidgetNode) {
    if let Err(error) = validate_widget_tree(root) {
        tracing::error!(target: "mesh::accessibility", error = %error, "rejecting invalid widget tree before accessibility normalization");
        return;
    }
    normalize_memo_node(root, NodeEligibility::ROOT);
}

fn normalize_memo_node(node: &mut WidgetNode, parent: NodeEligibility) -> String {
    crate::frame_work::visit(crate::frame_work::Pass::AccessibilityNormalize);
    let policy = parent.child(node);
    if node.finalized_accessibility_valid
        && let Some(cached) = &node.finalized_accessibility
        && cached.policy == policy
        && cached.matches_node(node)
    {
        return cached.text.clone();
    }
    if node.accessibility_baseline().is_none() {
        node.set_accessibility_baseline(node.accessibility.clone());
    }
    let child_text = node
        .children
        .iter_mut()
        .map(|child| normalize_memo_node(child, policy))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let (info, text) = frame_local_info(node, &child_text, policy);
    node.accessibility = info.clone();
    node.finalized_accessibility = Some(std::sync::Arc::new(FinalizedAccessibility {
        attributes: node.attributes.clone(),
        tag: node.tag.clone(),
        state: node.state,
        baseline: node.accessibility_baseline().cloned(),
        info,
        policy,
        text: text.clone(),
        caret: (node.input_cursor, node.input_selection),
    }));
    node.finalized_accessibility_valid = true;
    text
}

fn normalize_node(
    node: &mut WidgetNode,
    parent_policy: NodeEligibility,
    preserve_memo: bool,
) -> String {
    crate::frame_work::visit(crate::frame_work::Pass::AccessibilityNormalize);
    if preserve_memo
        && node.memo_instance().is_some()
        && let Some(cached) = &node.finalized_accessibility
    {
        return cached.text.clone();
    }
    let authored = if let Some(info) = node.accessibility_baseline() {
        info.clone()
    } else {
        // Preserve metadata assigned directly to a newly constructed node for
        // compatibility with embedding callers, then keep it separate from
        // the derived projection on subsequent passes.
        let info = node.accessibility.clone();
        node.set_accessibility_baseline(info.clone());
        info
    };
    let policy = parent_policy.child(node);
    let hidden = !policy.allows(InteractionTarget::Semantics);
    let mut child_text = Vec::new();
    for child in &mut node.children {
        let text = normalize_node(child, policy, preserve_memo);
        if !text.is_empty() {
            child_text.push(text);
        }
    }
    let child_text = child_text.join(" ");
    let mut info = normalized_info(node, hidden, &child_text, &authored);
    info.state.disabled |= policy.is_disabled();
    let name_text = semantic_text(
        &info,
        visible_text(node, &child_text, info.hidden),
        info.hidden,
    );
    node.accessibility = info;
    name_text
}

struct AnchoredPopover<'a> {
    id: NodeId,
    anchor: &'a str,
    open: bool,
    /// Activating the trigger opens and closes it.
    toggles: bool,
}

impl<'a> AnchoredPopover<'a> {
    fn new(node: &WidgetNode, anchor: &'a str) -> Self {
        Self {
            id: node.id,
            anchor,
            open: node.is_popover_open(),
            toggles: crate::tree::popover_toggles_from_trigger(&node.attributes),
        }
    }
}

/// What one projection learns about nodes it relates across the tree,
/// including subtrees it leaves out, such as a promoted popup.
#[derive(Default)]
struct ProjectionScan<'a> {
    /// (popover, authored trigger reference, open).
    popovers: Vec<AnchoredPopover<'a>>,
    /// Reference names of list boxes outside the semantic tree.
    hidden_list_boxes: HashMap<&'a str, NodeId>,
    active_descendant: Option<NodeId>,
}

impl<'a> ProjectionScan<'a> {
    fn observe(&mut self, node: &'a WidgetNode) {
        if is_active_descendant(node) {
            self.active_descendant = Some(node.id);
        }
    }
}

/// The runtime shows focus on a combobox's active option without moving
/// focus to it, so a node that shows focus it does not hold is that option.
fn is_active_descendant(node: &WidgetNode) -> bool {
    shows_borrowed_focus(node.state)
}

/// [`is_active_descendant`] for the state of a node.
pub(crate) fn shows_borrowed_focus(state: NodeState) -> bool {
    state.contains(NodeState::FOCUS_VISIBLE) && !state.contains(NodeState::FOCUSED)
}

fn build_snapshot_node<'a>(
    node: &'a WidgetNode,
    parent_policy: NodeEligibility,
    scan: &mut ProjectionScan<'a>,
) -> Option<SnapshotNode> {
    crate::frame_work::visit(crate::frame_work::Pass::AccessibilityProject);
    let policy = parent_policy.child(node);
    if !policy.allows(InteractionTarget::Semantics) {
        collect_hidden_relations(node, scan);
        return None;
    }
    scan.observe(node);
    let anchor = node.popover_anchor_reference();
    if let Some(anchor) = anchor {
        scan.popovers.push(AnchoredPopover::new(node, anchor));
    }
    let children: Vec<_> = node
        .children
        .iter()
        .filter_map(|child| build_snapshot_node(child, policy, scan))
        .collect();
    let child_text = children
        .iter()
        .map(|child| child.visible_text.as_str())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let authored = node
        .accessibility_baseline()
        .cloned()
        .unwrap_or_else(|| node.accessibility.clone());
    let mut info = normalized_info(node, false, &child_text, &authored);
    info.state.disabled |= policy.is_disabled();
    let visible_text = semantic_text(&info, visible_text(node, &child_text, false), false);
    Some(SnapshotNode {
        id: node.id,
        info,
        bounds: node.layout,
        relations: raw_relationships(node, anchor),
        reference_names: authored_reference_names(node),
        children,
        visible_text,
    })
}

fn collect_hidden_relations<'a>(node: &'a WidgetNode, scan: &mut ProjectionScan<'a>) {
    if node.is_render_target() {
        return;
    }
    scan.observe(node);
    if let Some(anchor) = node.popover_anchor_reference() {
        scan.popovers.push(AnchoredPopover::new(node, anchor));
    }
    if [Prop::Role, Prop::AriaRole].into_iter().any(|name| {
        node.attributes
            .get(name)
            .is_some_and(|role| AccessibilityRole::from_name(role) == AccessibilityRole::ListBox)
    }) {
        for name in [
            node.attributes.get(Prop::Id).map(String::as_str),
            node.attributes.get(Prop::Ref).map(String::as_str),
            node.bind_this(),
        ]
        .into_iter()
        .flatten()
        {
            scan.hidden_list_boxes.insert(name, node.id);
        }
    }
    for child in &node.children {
        collect_hidden_relations(child, scan);
    }
}

/// Local semantic projection used by the immutable frame's dependency cache.
/// Child text is the pre-relationship text, matching the full tree projection.
pub(crate) fn frame_local_info(
    node: &WidgetNode,
    child_text: &str,
    policy: NodeEligibility,
) -> (AccessibilityInfo, String) {
    crate::frame_work::visit(crate::frame_work::Pass::AccessibilityProject);
    let authored = node.accessibility_baseline().unwrap_or(&node.accessibility);
    let hidden = !policy.allows(InteractionTarget::Semantics);
    let mut info = normalized_info(node, hidden, child_text, authored);
    info.state.disabled |= policy.is_disabled();
    let text = semantic_text(&info, visible_text(node, child_text, hidden), hidden);
    (info, text)
}

/// The attributes `normalized_info` reads, gathered in one pass over the
/// node's sorted attributes instead of one binary search per name — about
/// forty lookups per node on every full normalization.
#[derive(Default)]
struct NormalizationAttributes<'a> {
    alt: Option<&'a String>,
    aria_description: Option<&'a String>,
    aria_keyshortcuts: Option<&'a String>,
    aria_label: Option<&'a String>,
    aria_level: Option<&'a String>,
    aria_orientation: Option<&'a String>,
    aria_posinset: Option<&'a String>,
    aria_role: Option<&'a String>,
    aria_setsize: Option<&'a String>,
    aria_valuemax: Option<&'a String>,
    aria_valuemin: Option<&'a String>,
    aria_valuenow: Option<&'a String>,
    data_mesh_element: Option<&'a String>,
    key: Option<&'a String>,
    keybind: Option<&'a String>,
    label: Option<&'a String>,
    listbox: Option<&'a String>,
    max: Option<&'a String>,
    min: Option<&'a String>,
    role: Option<&'a String>,
    shortcut: Option<&'a String>,
    title: Option<&'a String>,
    tooltip: Option<&'a String>,
    value: Option<&'a String>,
    disabled: Option<ResolvedAttributeValueRef<'a>>,
    aria_disabled: Option<ResolvedAttributeValueRef<'a>>,
    checked: Option<ResolvedAttributeValueRef<'a>>,
    aria_checked: Option<ResolvedAttributeValueRef<'a>>,
    selected: Option<ResolvedAttributeValueRef<'a>>,
    aria_selected: Option<ResolvedAttributeValueRef<'a>>,
    pressed: Option<ResolvedAttributeValueRef<'a>>,
    aria_pressed: Option<ResolvedAttributeValueRef<'a>>,
    expanded: Option<ResolvedAttributeValueRef<'a>>,
    open: Option<ResolvedAttributeValueRef<'a>>,
    aria_expanded: Option<ResolvedAttributeValueRef<'a>>,
    busy: Option<ResolvedAttributeValueRef<'a>>,
    aria_busy: Option<ResolvedAttributeValueRef<'a>>,
    invalid: Option<ResolvedAttributeValueRef<'a>>,
    aria_invalid: Option<ResolvedAttributeValueRef<'a>>,
    required: Option<ResolvedAttributeValueRef<'a>>,
    aria_required: Option<ResolvedAttributeValueRef<'a>>,
}

impl<'a> NormalizationAttributes<'a> {
    fn collect(attributes: &'a crate::AttributeMap) -> Self {
        let mut slots = Self::default();
        for ((key, text), (_, value)) in attributes.iter().zip(attributes.iter_values()) {
            match key.as_str() {
                "alt" => slots.alt = Some(text),
                "aria-description" => slots.aria_description = Some(text),
                "aria-keyshortcuts" => slots.aria_keyshortcuts = Some(text),
                "aria-label" => slots.aria_label = Some(text),
                "aria-level" => slots.aria_level = Some(text),
                "aria-orientation" => slots.aria_orientation = Some(text),
                "aria-posinset" => slots.aria_posinset = Some(text),
                "aria-role" => slots.aria_role = Some(text),
                "aria-setsize" => slots.aria_setsize = Some(text),
                "aria-valuemax" => slots.aria_valuemax = Some(text),
                "aria-valuemin" => slots.aria_valuemin = Some(text),
                "aria-valuenow" => slots.aria_valuenow = Some(text),
                "data-mesh-element" => slots.data_mesh_element = Some(text),
                "key" => slots.key = Some(text),
                "keybind" => slots.keybind = Some(text),
                "label" => slots.label = Some(text),
                "listbox" => slots.listbox = Some(text),
                "max" => slots.max = Some(text),
                "min" => slots.min = Some(text),
                "role" => slots.role = Some(text),
                "shortcut" => slots.shortcut = Some(text),
                "title" => slots.title = Some(text),
                "tooltip" => slots.tooltip = Some(text),
                "value" => slots.value = Some(text),
                "disabled" => slots.disabled = Some(value),
                "aria-disabled" => slots.aria_disabled = Some(value),
                "checked" => slots.checked = Some(value),
                "aria-checked" => slots.aria_checked = Some(value),
                "selected" => slots.selected = Some(value),
                "aria-selected" => slots.aria_selected = Some(value),
                "pressed" => slots.pressed = Some(value),
                "aria-pressed" => slots.aria_pressed = Some(value),
                "expanded" => slots.expanded = Some(value),
                "open" => slots.open = Some(value),
                "aria-expanded" => slots.aria_expanded = Some(value),
                "busy" => slots.busy = Some(value),
                "aria-busy" => slots.aria_busy = Some(value),
                "invalid" => slots.invalid = Some(value),
                "aria-invalid" => slots.aria_invalid = Some(value),
                "required" => slots.required = Some(value),
                "aria-required" => slots.aria_required = Some(value),
                _ => {}
            }
        }
        slots
    }
}

fn any_true(values: &[Option<ResolvedAttributeValueRef<'_>>]) -> bool {
    values.iter().flatten().any(|value| value.legacy_bool())
}

fn first_bool(values: &[Option<ResolvedAttributeValueRef<'_>>]) -> Option<bool> {
    values
        .iter()
        .flatten()
        .next()
        .map(|value| value.legacy_bool())
}

fn normalized_info(
    node: &WidgetNode,
    hidden: bool,
    child_text: &str,
    authored: &AccessibilityInfo,
) -> AccessibilityInfo {
    let mut info = authored.clone();
    let attributes = NormalizationAttributes::collect(&node.attributes);

    if attributes.aria_role.is_none()
        && attributes.role.is_none()
        && info.role == AccessibilityRole::Region
        && let Some(contract) = crate::element::element_contract_for_tag(
            attributes
                .data_mesh_element
                .map(String::as_str)
                .unwrap_or(node.tag.as_str()),
        )
    {
        info.role = contract.accessibility.role.clone();
        info.focusable = contract.accessibility.focusable;
    }
    if attributes
        .listbox
        .is_some_and(|value| !value.trim().is_empty())
    {
        info.role = AccessibilityRole::Combobox;
    }

    if let Some(role) = attributes
        .aria_role
        .or(attributes.role)
        .filter(|value| !value.trim().is_empty())
    {
        info.role = AccessibilityRole::from_name(role);
    }

    let visible_text = visible_text(node, child_text, hidden);
    let label = attributes
        .label
        .filter(|value| !value.trim().is_empty())
        .cloned();
    let aria_label = attributes
        .aria_label
        .filter(|value| !value.trim().is_empty())
        .cloned();
    let alt = attributes
        .alt
        .filter(|value| !value.trim().is_empty())
        .cloned();
    let preserved_label = (!hidden && (node.tag == "surface" || node.children.is_empty()))
        .then_some(info.label.clone())
        .flatten();
    info.label = if hidden {
        None
    } else if info.role.is_container() && node.tag != "surface" {
        label.or(aria_label).or(alt).or(preserved_label)
    } else if node.tag == "surface" {
        preserved_label
            .or_else(|| non_empty(visible_text))
            .or(label)
            .or(aria_label)
            .or(alt)
    } else {
        non_empty(visible_text)
            .or(label)
            .or(aria_label)
            .or(alt)
            .or(preserved_label)
            .or_else(|| fallback_name(node, &info.role, &attributes))
    };

    let preserved_description = (!hidden && (node.tag == "surface" || node.children.is_empty()))
        .then_some(info.description.clone())
        .flatten();
    info.description = if hidden {
        None
    } else {
        attributes
            .aria_description
            .or(attributes.title)
            .or(attributes.tooltip)
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .or(preserved_description)
            .filter(|description| info.label.as_ref() != Some(description))
    };
    let set_number = |value: Option<&String>| {
        value
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|value| *value > 0)
    };
    info.set_size = set_number(attributes.aria_setsize).filter(|_| !hidden);
    info.position_in_set = set_number(attributes.aria_posinset).filter(|_| !hidden);
    info.orientation = attributes
        .aria_orientation
        .and_then(|value| AccessibilityOrientation::from_name(value))
        .or((info.role == AccessibilityRole::TabList).then_some(AccessibilityOrientation::Horizontal))
        .filter(|_| !hidden);
    info.level = if let Some(level) = attributes.aria_level {
        level
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|value| (1..=6).contains(value))
    } else {
        info.level.filter(|value| (1..=6).contains(value))
    }
    .filter(|_| !hidden);
    // The runtime resolves an action id to a chord before projection.
    // The baseline can predate a remap or row reorder, and an unassigned
    // action must not announce its internal id as a shortcut.
    info.keyboard_shortcut = if let Some(action) = attributes.keybind {
        node.accessibility.keyboard_shortcut.as_ref()
            .filter(|label| *label != action)
            .or(attributes.aria_keyshortcuts)
            .cloned()
    } else {
        attributes
            .aria_keyshortcuts
            .or(attributes.key)
            .or(attributes.shortcut)
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .or_else(|| info.keyboard_shortcut.clone())
    };

    info.state.disabled = node.state.contains(NodeState::DISABLED)
        || any_true(&[attributes.disabled, attributes.aria_disabled]);
    info.state.checked =
        first_bool(&[attributes.checked, attributes.aria_checked]).or(info.state.checked);
    info.state.selected =
        first_bool(&[attributes.selected, attributes.aria_selected]).unwrap_or(info.state.selected);
    info.state.pressed =
        first_bool(&[attributes.pressed, attributes.aria_pressed]).unwrap_or(info.state.pressed);
    info.state.expanded = first_bool(&[
        attributes.expanded,
        attributes.open,
        attributes.aria_expanded,
    ])
    .or(info.state.expanded);
    info.state.busy =
        first_bool(&[attributes.busy, attributes.aria_busy]).unwrap_or(info.state.busy);
    info.state.invalid =
        first_bool(&[attributes.invalid, attributes.aria_invalid]).unwrap_or(info.state.invalid);
    info.state.required =
        first_bool(&[attributes.required, attributes.aria_required]).unwrap_or(info.state.required);
    info.state.checked = info
        .state
        .checked
        .or(node.state.contains(NodeState::CHECKED).then_some(true));
    info.state.selected |= node.state.contains(NodeState::SELECTED);
    info.state.pressed |= node.state.contains(NodeState::PRESSED);
    info.state.invalid |= node.state.contains(NodeState::INVALID);
    info.state.required |= node.state.contains(NodeState::REQUIRED);
    info.state.expanded = info
        .state
        .expanded
        .or(node.state.contains(NodeState::EXPANDED).then_some(true));
    info.state.value = attributes
        .aria_valuenow
        .or(attributes.value)
        .cloned()
        .or(info.state.value);
    if node.is_masked_input() {
        info.state.value = None;
    }
    // `"NaN".parse::<f32>()` succeeds; a non-finite bound is treated like an
    // unparseable one so it cannot fail frame snapshot validation.
    let finite = |value: Option<&String>| {
        value
            .and_then(|value| value.trim().parse::<f32>().ok())
            .filter(|value| value.is_finite())
    };
    info.state.value_min = finite(attributes.aria_valuemin)
        .or_else(|| finite(attributes.min))
        .or(info.state.value_min);
    info.state.value_max = finite(attributes.aria_valuemax)
        .or_else(|| finite(attributes.max))
        .or(info.state.value_max);

    if !hidden
        && !info.state.disabled
        && node
            .attributes
            .get(Prop::Tabindex)
            .is_some_and(|value| value.parse::<i32>().is_ok())
    {
        info.focusable = true;
    }
    // A presentational element repeats what another control or key does.
    let presentational = matches!(&info.role, AccessibilityRole::Custom(role) if matches!(role.as_str(), "none" | "presentation"));
    info.activatable =
        !hidden && !presentational && (node_runs_activation(node) || is_native_choice(node));
    info.focused = live_accessibility_focus(node);
    info.caret = (!hidden).then(|| input_caret(node, &info)).flatten();
    info.hidden = hidden;
    info.visible = !hidden;
    info
}

/// What a control without a name of its own is called: its tooltip title, or
/// the placeholder of an input.
fn fallback_name(
    node: &WidgetNode,
    role: &AccessibilityRole,
    attributes: &NormalizationAttributes<'_>,
) -> Option<String> {
    if !role.is_control() {
        return None;
    }
    attributes
        .title
        .or(attributes.tooltip)
        .or_else(|| node.attributes.get(Prop::Placeholder))
        .filter(|value| !value.trim().is_empty())
        .cloned()
}

/// Whether the node has a handler that activating it runs.
pub(crate) fn node_runs_activation(node: &WidgetNode) -> bool {
    ["click", "activate"].into_iter().any(|event| {
        node.event_handlers.contains_key(event) || node.event_handler_calls.contains_key(event)
    })
}

/// Whether the element itself changes when activated, whatever its handlers.
fn is_native_choice(node: &WidgetNode) -> bool {
    let source = node
        .attributes
        .get(Prop::DataMeshElement)
        .map_or(node.tag.as_str(), String::as_str);
    matches!(source, "switch" | "checkbox" | "radio" | "option")
}

fn input_caret(node: &WidgetNode, info: &AccessibilityInfo) -> Option<AccessibilityCaret> {
    if !info.focused
        || !matches!(
            info.role,
            AccessibilityRole::TextInput | AccessibilityRole::Combobox
        )
        || node_masks_text(node)
    {
        return None;
    }
    let value = info.state.value.as_deref().unwrap_or_default();
    let boundary = |offset: usize| {
        let mut offset = offset.min(value.len());
        while !value.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let focus = boundary(node.input_cursor.unwrap_or(value.len()));
    let anchor = node.input_selection.map_or(focus, |(start, end)| {
        let (start, end) = (boundary(start), boundary(end));
        if focus == start { end } else { start }
    });
    Some(AccessibilityCaret { anchor, focus })
}

/// Whether the node's text must stay inside the process.
pub fn node_masks_text(node: &WidgetNode) -> bool {
    attributes_mask_text(&node.attributes)
}

/// [`node_masks_text`] for the attributes of a node.
pub fn attributes_mask_text(attributes: &crate::AttributeMap) -> bool {
    attributes
        .get(Prop::Masked)
        .is_some_and(|value| value != "false")
        || attributes
            .get(Prop::Type)
            .is_some_and(|value| value == "password")
}

fn visible_text(node: &WidgetNode, child_text: &str, hidden: bool) -> String {
    if hidden {
        return String::new();
    }
    let own_text = (node.tag == "text")
        .then(|| node.attributes.get(Prop::Content))
        .flatten()
        .map(String::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or_default();
    match (own_text, child_text) {
        ("", children) => children.to_owned(),
        (own, "") => own.to_owned(),
        (own, children) => [own, children].join(" "),
    }
}

fn semantic_text(info: &AccessibilityInfo, visible_text: String, hidden: bool) -> String {
    if hidden {
        String::new()
    } else if !visible_text.is_empty() {
        visible_text
    } else {
        info.label.clone().unwrap_or_default()
    }
}

fn non_empty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

fn raw_relationships(node: &WidgetNode, popover_anchor: Option<&str>) -> RawRelationships {
    let list = |name: Prop| {
        node.attributes
            .get(name)
            .into_iter()
            .flat_map(|value| value.split_whitespace().map(str::to_owned))
            .collect()
    };
    RawRelationships {
        labelled_by: list(Prop::AriaLabelledby),
        described_by: list(Prop::AriaDescribedby),
        controls: list(Prop::AriaControls),
        owns: list(Prop::AriaOwns),
        details: list(Prop::AriaDetails),
        error_message: list(Prop::AriaErrormessage),
        tooltip_for: node.attributes.get(Prop::TooltipFor).cloned(),
        popover_trigger: popover_anchor.map(str::to_owned),
        list_box: combobox_list_box(node).map(str::to_owned),
    }
}

/// The list box reference that makes a text field a combobox.
fn combobox_list_box(node: &WidgetNode) -> Option<&str> {
    node.attributes
        .get(Prop::Listbox)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn authored_reference_names(node: &WidgetNode) -> Vec<String> {
    [
        node.attributes.get(Prop::Id).map(String::as_str),
        node.attributes.get(Prop::Ref).map(String::as_str),
        node.mesh_key(),
        node.bind_this(),
    ]
    .into_iter()
    .flatten()
    .filter(|value| !value.trim().is_empty())
    .map(str::to_owned)
    .collect()
}

fn collect_reference_text(
    node: &SnapshotNode,
    text: &mut std::collections::HashMap<NodeId, SnapshotReferenceText>,
) {
    text.insert(
        node.id,
        SnapshotReferenceText {
            label: node.info.label.clone(),
            description: node.info.description.clone(),
            visible_text: node.visible_text.clone(),
        },
    );
    for child in &node.children {
        collect_reference_text(child, text);
    }
}

fn apply_reference_text(
    node: &mut SnapshotNode,
    index: &std::collections::HashMap<String, NodeId>,
    text: &std::collections::HashMap<NodeId, SnapshotReferenceText>,
) {
    let resolve = |names: &[String], description: bool| {
        names
            .iter()
            .filter_map(|name| index.get(name).and_then(|id| text.get(id)))
            .filter_map(|reference| reference_text_value(reference, description))
            .collect::<Vec<_>>()
    };

    let labels = resolve(&node.relations.labelled_by, false);
    if !labels.is_empty() {
        node.info.label = Some(labels.join(" "));
    }
    if node.info.label.is_none()
        && let Some(trigger) = &node.relations.popover_trigger
    {
        node.info.label = resolve(std::slice::from_ref(trigger), false).pop();
    }
    let descriptions = resolve(&node.relations.described_by, true);
    if !descriptions.is_empty() {
        node.info.description = Some(match node.info.description.take() {
            Some(existing) if !existing.trim().is_empty() => {
                format!("{existing} {}", descriptions.join(" "))
            }
            _ => descriptions.join(" "),
        });
    }
    for child in &mut node.children {
        apply_reference_text(child, index, text);
    }
}

fn reference_text_value(reference: &SnapshotReferenceText, description: bool) -> Option<String> {
    let value = if description {
        reference
            .description
            .clone()
            .or_else(|| reference.label.clone())
            .or_else(|| non_empty(reference.visible_text.clone()))
    } else {
        reference
            .label
            .clone()
            .or_else(|| non_empty(reference.visible_text.clone()))
    };
    value.filter(|value| !value.trim().is_empty())
}

fn collect_reference_index(
    node: &SnapshotNode,
    index: &mut std::collections::HashMap<String, NodeId>,
) {
    for name in &node.reference_names {
        index.insert(name.clone(), node.id);
    }
    index.insert(node.id.to_string(), node.id);
    for child in &node.children {
        collect_reference_index(child, index);
    }
}

/// Numbers the visible tabs of each tab list that did not author
/// `aria-posinset`/`aria-setsize`, so a tab group exposes "3 of 9" without
/// every author counting. Tabs may sit in wrapper boxes; a nested tab list
/// owns its own tabs.
fn number_tab_sets(node: &mut SnapshotNode) {
    if node.info.role == AccessibilityRole::TabList {
        let mut tabs = Vec::new();
        collect_set_tabs(node, &mut tabs);
        let size = tabs.len() as u32;
        let mut position = 0;
        for tab in tabs {
            position += 1;
            tab.info.set_size.get_or_insert(size);
            tab.info.position_in_set.get_or_insert(position);
        }
    }
    for child in &mut node.children {
        number_tab_sets(child);
    }
}

fn collect_set_tabs<'a>(node: &'a mut SnapshotNode, out: &mut Vec<&'a mut SnapshotNode>) {
    for child in &mut node.children {
        if child.info.role == AccessibilityRole::TabList {
            continue;
        }
        if child.info.role == AccessibilityRole::Tab {
            out.push(child);
        } else {
            collect_set_tabs(child, out);
        }
    }
}

/// Turns the items of each list box into options and numbers the ones that
/// did not author `aria-posinset`/`aria-setsize`. Items may sit in wrapper
/// boxes; a nested list or list box owns its own items. A windowed list
/// authors both values on every built item, so unbuilt options still count.
fn number_option_sets(node: &mut SnapshotNode) {
    if node.info.role == AccessibilityRole::ListBox {
        let mut options = Vec::new();
        collect_set_options(node, &mut options);
        let size = options.len() as u32;
        let mut position = 0;
        for option in options {
            position += 1;
            option.info.role = AccessibilityRole::Option;
            option.info.set_size.get_or_insert(size);
            option.info.position_in_set.get_or_insert(position);
        }
    }
    for child in &mut node.children {
        number_option_sets(child);
    }
}

fn collect_set_options<'a>(node: &'a mut SnapshotNode, out: &mut Vec<&'a mut SnapshotNode>) {
    for child in &mut node.children {
        match child.info.role {
            AccessibilityRole::ListBox | AccessibilityRole::List => {}
            AccessibilityRole::Option | AccessibilityRole::ListItem => out.push(child),
            _ => collect_set_options(child, out),
        }
    }
}

/// Completes each combobox: it controls its list box wherever that is
/// presented, is expanded while the list box is shown, and, while focused,
/// names the active option. The list box holding that option names it too.
fn relate_comboboxes(
    nodes: &mut [AccessibilityTreeNode],
    comboboxes: &[(usize, &str)],
    index: &HashMap<String, NodeId>,
    hidden_list_boxes: &HashMap<&str, NodeId>,
    active_descendant: Option<NodeId>,
) {
    for &(position, reference) in comboboxes {
        let node = &mut nodes[position];
        let shown = index.get(reference).copied();
        let target = shown.or_else(|| hidden_list_boxes.get(reference).copied());
        if let Some(target) = target
            && !node.relationships.controls.contains(&target)
        {
            node.relationships.controls.push(target);
        }
        node.info.state.expanded.get_or_insert(shown.is_some());
        if node.info.focused {
            node.relationships.active_descendant = active_descendant;
        }
    }
    let Some(active) = active_descendant else {
        return;
    };
    let parents: HashMap<NodeId, Option<NodeId>> =
        nodes.iter().map(|node| (node.id, node.parent)).collect();
    let roles: HashMap<NodeId, bool> = nodes
        .iter()
        .map(|node| (node.id, node.info.role == AccessibilityRole::ListBox))
        .collect();
    let mut current = parents.get(&active).copied().flatten();
    while let Some(id) = current {
        if roles.get(&id).copied().unwrap_or(false) {
            if let Some(list_box) = nodes.iter_mut().find(|node| node.id == id) {
                list_box.relationships.active_descendant = Some(active);
            }
            return;
        }
        current = parents.get(&id).copied().flatten();
    }
}

fn flatten_snapshot_node<'a>(
    node: &'a SnapshotNode,
    parent: Option<NodeId>,
    index: &std::collections::HashMap<String, NodeId>,
    out: &mut Vec<AccessibilityTreeNode>,
    comboboxes: &mut Vec<(usize, &'a str)>,
) {
    if let Some(reference) = &node.relations.list_box {
        comboboxes.push((out.len(), reference));
    }
    let child_ids = node.children.iter().map(|child| child.id).collect();
    out.push(AccessibilityTreeNode {
        id: node.id,
        parent,
        children: child_ids,
        info: node.info.clone(),
        bounds: node.bounds,
        relationships: resolve_relationships(&node.relations, index),
    });
    for child in &node.children {
        flatten_snapshot_node(child, Some(node.id), index, out, comboboxes);
    }
}

fn resolve_relationships(
    raw: &RawRelationships,
    index: &std::collections::HashMap<String, NodeId>,
) -> AccessibilityRelationships {
    let resolve = |values: &[String]| {
        values
            .iter()
            .filter_map(|value| index.get(value).copied())
            .collect()
    };
    AccessibilityRelationships {
        labelled_by: resolve(&raw.labelled_by),
        described_by: resolve(&raw.described_by),
        controls: resolve(&raw.controls),
        owns: resolve(&raw.owns),
        details: resolve(&raw.details),
        error_message: resolve(&raw.error_message),
        tooltip_for: raw
            .tooltip_for
            .as_ref()
            .and_then(|value| index.get(value).copied()),
        popover_trigger: raw
            .popover_trigger
            .as_ref()
            .and_then(|value| index.get(value).copied()),
        active_descendant: None,
    }
}

impl WidgetNode {
    /// Whether this input hides its text, as `<password>` does. That text must
    /// not leave the component that owns the input.
    pub fn is_masked_input(&self) -> bool {
        self.attributes
            .get(Prop::Masked)
            .is_some_and(|value| value != "false")
            || self
                .attributes
                .get(Prop::Type)
                .is_some_and(|value| value == "password")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Display, Visibility};

    fn attr(node: &mut WidgetNode, name: &str, value: &str) {
        node.attributes
            .insert(crate::AttrKey::from(name), value.into());
    }

    #[test]
    fn normalization_uses_visible_descendants_and_aria_aliases() {
        let mut root = WidgetNode::new("box");
        let mut button = WidgetNode::new("button");
        button.accessibility.role = AccessibilityRole::Button;
        button.accessibility.focusable = true;
        button.state.set(NodeState::FOCUSED, true);
        attr(&mut button, "aria-role", "switch");
        attr(&mut button, "aria-description", "Toggles the panel");
        attr(&mut button, "aria-pressed", "true");

        let mut hidden_text = WidgetNode::new("text");
        attr(&mut hidden_text, "content", "Do not announce");
        attr(&mut hidden_text, "aria-hidden", "true");
        let mut visible_text = WidgetNode::new("text");
        attr(&mut visible_text, "content", "Open panel");
        button.children.push(hidden_text);
        button.children.push(visible_text);
        root.children.push(button);

        normalize_accessibility(&mut root);

        let button = &root.children[0];
        assert_eq!(button.accessibility.role, AccessibilityRole::Switch);
        assert_eq!(button.accessibility.label.as_deref(), Some("Open panel"));
        assert_eq!(
            button.accessibility.description.as_deref(),
            Some("Toggles the panel")
        );
        assert!(button.accessibility.state.pressed);
        assert!(button.accessibility.focused);
        assert_eq!(button.children[0].accessibility.label, None);
        assert!(button.children[0].accessibility.hidden);
        assert!(!button.children[0].accessibility.visible);

        let snapshot = AccessibilityTree::publish(&root);
        assert_eq!(snapshot.nodes.len(), 3);
        assert!(snapshot.nodes.iter().all(|node| node.info.visible));
        assert!(
            snapshot
                .nodes
                .iter()
                .all(|node| node.info.label.as_deref() != Some("Do not announce"))
        );
    }

    fn tab_list_fixture(orientation: Option<&str>) -> WidgetNode {
        let mut tabs = WidgetNode::new("tabs");
        if let Some(value) = orientation {
            attr(&mut tabs, "aria-orientation", value);
        }
        let mut group = WidgetNode::new("column");
        for index in 0..3 {
            let mut tab = WidgetNode::new("tab");
            attr(&mut tab, "content", &format!("Tab {index}"));
            if index == 1 {
                attr(&mut tab, "hidden", "true");
            }
            group.children.push(tab);
        }
        tabs.children.push(group);
        let mut last = WidgetNode::new("tab");
        attr(&mut last, "aria-posinset", "9");
        tabs.children.push(last);
        let mut root = WidgetNode::new("box");
        root.children.push(tabs);
        normalize_accessibility(&mut root);
        root
    }

    #[test]
    fn tabs_publish_tab_list_role_orientation_and_automatic_set_positions() {
        let root = tab_list_fixture(Some("vertical"));
        let tree = AccessibilityTree::publish(&root);
        let list = tree
            .nodes
            .iter()
            .find(|node| node.info.role == AccessibilityRole::TabList)
            .expect("tab list");
        assert_eq!(list.info.orientation, Some(AccessibilityOrientation::Vertical));
        let tabs: Vec<_> = tree
            .nodes
            .iter()
            .filter(|node| node.info.role == AccessibilityRole::Tab)
            .map(|node| (node.info.position_in_set, node.info.set_size))
            .collect();
        // The hidden tab is neither numbered nor counted; an authored
        // position is kept.
        assert_eq!(
            tabs,
            vec![(Some(1), Some(3)), (Some(2), Some(3)), (Some(9), Some(3))]
        );
    }

    #[test]
    fn tab_list_defaults_to_horizontal_and_ignores_invalid_orientation() {
        for authored in [None, Some("diagonal")] {
            let tree = AccessibilityTree::publish(&tab_list_fixture(authored));
            let list = tree
                .nodes
                .iter()
                .find(|node| node.info.role == AccessibilityRole::TabList)
                .expect("tab list");
            assert_eq!(
                list.info.orientation,
                Some(AccessibilityOrientation::Horizontal)
            );
        }
    }

    #[test]
    fn set_size_and_position_are_published_and_dropped_when_invalid_or_hidden() {
        let mut root = WidgetNode::new("box");
        let mut item = WidgetNode::new("box");
        attr(&mut item, "aria-setsize", "2000");
        attr(&mut item, "aria-posinset", "13");
        let mut invalid = WidgetNode::new("box");
        attr(&mut invalid, "aria-setsize", "many");
        attr(&mut invalid, "aria-posinset", "0");
        let mut hidden = WidgetNode::new("box");
        attr(&mut hidden, "aria-setsize", "5");
        attr(&mut hidden, "aria-posinset", "1");
        attr(&mut hidden, "aria-hidden", "true");
        root.children.extend([item, invalid, hidden]);

        normalize_accessibility(&mut root);

        assert_eq!(root.children[0].accessibility.set_size, Some(2000));
        assert_eq!(root.children[0].accessibility.position_in_set, Some(13));
        assert_eq!(root.children[1].accessibility.set_size, None);
        assert_eq!(root.children[1].accessibility.position_in_set, None);
        assert_eq!(root.children[2].accessibility.set_size, None);
        let snapshot = AccessibilityTree::publish(&root);
        let published = snapshot
            .nodes
            .iter()
            .find(|node| node.info.set_size == Some(2000))
            .expect("published with its set");
        assert_eq!(published.info.position_in_set, Some(13));
    }

    #[test]
    fn heading_role_and_aria_level_normalize_and_validate_bounds() {
        assert_eq!(AccessibilityRole::from_name("heading"), AccessibilityRole::Heading);
        assert_eq!(AccessibilityRole::from_name("HEADING"), AccessibilityRole::Heading);
        assert_eq!(AccessibilityRole::Heading.as_str(), "heading");

        let mut root = WidgetNode::new("box");
        let mut h2 = WidgetNode::new("text");
        attr(&mut h2, "role", "heading");
        attr(&mut h2, "aria-level", "2");
        attr(&mut h2, "content", "Appearance");

        let mut h6 = WidgetNode::new("text");
        attr(&mut h6, "aria-role", "heading");
        attr(&mut h6, "aria-level", " 6 ");
        attr(&mut h6, "content", "Footnote");

        let mut out_of_range = WidgetNode::new("text");
        attr(&mut out_of_range, "role", "heading");
        attr(&mut out_of_range, "aria-level", "7");
        attr(&mut out_of_range, "content", "Too deep");

        let mut zero = WidgetNode::new("text");
        attr(&mut zero, "role", "heading");
        attr(&mut zero, "aria-level", "0");

        let mut non_numeric = WidgetNode::new("text");
        attr(&mut non_numeric, "role", "heading");
        attr(&mut non_numeric, "aria-level", "high");

        let mut hidden = WidgetNode::new("text");
        attr(&mut hidden, "role", "heading");
        attr(&mut hidden, "aria-level", "1");
        attr(&mut hidden, "aria-hidden", "true");

        root.children
            .extend([h2, h6, out_of_range, zero, non_numeric, hidden]);
        normalize_accessibility(&mut root);

        assert_eq!(root.children[0].accessibility.role, AccessibilityRole::Heading);
        assert_eq!(root.children[0].accessibility.level, Some(2));
        assert_eq!(root.children[0].accessibility.label.as_deref(), Some("Appearance"));

        assert_eq!(root.children[1].accessibility.role, AccessibilityRole::Heading);
        assert_eq!(root.children[1].accessibility.level, Some(6));

        assert_eq!(root.children[2].accessibility.role, AccessibilityRole::Heading);
        assert_eq!(root.children[2].accessibility.level, None);

        assert_eq!(root.children[3].accessibility.level, None);
        assert_eq!(root.children[4].accessibility.level, None);
        assert_eq!(root.children[5].accessibility.level, None);

        // Removing `aria-level` clears the derived level on re-normalization.
        root.children[0].attributes.remove(Prop::AriaLevel);
        normalize_accessibility(&mut root);
        assert_eq!(root.children[0].accessibility.level, None);

        let snapshot = AccessibilityTree::publish(&root);
        let heading = snapshot
            .nodes
            .iter()
            .find(|node| node.info.label.as_deref() == Some("Footnote"))
            .expect("published heading");
        assert_eq!(heading.info.role, AccessibilityRole::Heading);
        assert_eq!(heading.info.level, Some(6));
    }

    #[test]
    fn normalization_keeps_alias_precedence_and_empty_values() {
        let mut root = WidgetNode::new("box");
        let mut node = WidgetNode::new("button");
        // The earlier alias wins even when a later one disagrees.
        attr(&mut node, "checked", "false");
        attr(&mut node, "aria-checked", "true");
        attr(&mut node, "open", "true");
        attr(&mut node, "aria-expanded", "false");
        attr(&mut node, "aria-selected", "true");
        // `disabled` is true when any alias is.
        attr(&mut node, "disabled", "false");
        attr(&mut node, "aria-disabled", "true");
        // A present but empty `aria-role` does not fall back to `role`.
        attr(&mut node, "aria-role", " ");
        attr(&mut node, "role", "switch");
        // Description: `aria-description` before `title` before `tooltip`.
        attr(&mut node, "aria-label", "Name");
        attr(&mut node, "title", "Title text");
        attr(&mut node, "tooltip", "Tooltip text");
        attr(&mut node, "aria-valuemin", "not a number");
        attr(&mut node, "min", "3");
        attr(&mut node, "aria-valuemax", "NaN");
        attr(&mut node, "max", "inf");
        attr(&mut node, "value", "7");
        node.accessibility.role = AccessibilityRole::Button;
        root.children.push(node);

        normalize_accessibility(&mut root);

        let info = &root.children[0].accessibility;
        assert_eq!(info.state.checked, Some(false));
        assert_eq!(info.state.expanded, Some(true));
        assert!(info.state.selected);
        assert!(info.state.disabled);
        assert_eq!(info.role, AccessibilityRole::Button);
        assert_eq!(info.description.as_deref(), Some("Title text"));
        assert_eq!(info.state.value_min, Some(3.0));
        assert_eq!(info.state.value_max, None);
        assert_eq!(info.state.value.as_deref(), Some("7"));
    }

    #[test]
    fn a_masked_input_has_no_value_in_the_semantic_tree() {
        for (name, value) in [("masked", "true"), ("type", "password")] {
            let mut root = WidgetNode::new("input");
            attr(&mut root, name, value);
            attr(&mut root, "value", "hunter2");
            root.accessibility.state.value = Some("hunter2".into());
            normalize_accessibility(&mut root);
            assert_eq!(root.accessibility.state.value, None, "{name}");
        }
    }

    #[test]
    fn snapshot_focus_uses_live_state_over_stale_accessibility_projection() {
        let mut root = WidgetNode::new("box");
        let mut button = WidgetNode::new("button");
        button.accessibility.role = AccessibilityRole::Button;
        button.accessibility.focusable = true;

        // The projection may be stale between input dispatch and shell
        // annotation. Snapshot generation must still report the live state.
        button.accessibility.focused = true;
        button.state.set(NodeState::FOCUSED, false);
        let button_id = button.id;
        root.children.push(button);

        let snapshot = AccessibilityTree::from_widget_tree(&root);
        assert_eq!(
            snapshot
                .nodes
                .iter()
                .find(|node| node.id == button_id)
                .map(|node| node.info.focused),
            Some(false)
        );

        root.children[0].state.set(NodeState::FOCUSED, true);
        root.children[0].accessibility.focused = false;
        let snapshot = AccessibilityTree::from_widget_tree(&root);
        assert_eq!(
            snapshot
                .nodes
                .iter()
                .find(|node| node.id == button_id)
                .map(|node| node.info.focused),
            Some(true)
        );
    }

    #[test]
    fn accessible_name_precedence_tracks_hidden_children_and_locale_updates() {
        let mut named = WidgetNode::new("button");
        attr(&mut named, "label", "Fallback label");
        attr(&mut named, "aria-label", "Screen-reader label");
        let mut visible = WidgetNode::new("text");
        attr(&mut visible, "content", "Visible text");
        named.children.push(visible);
        normalize_accessibility(&mut named);
        assert_eq!(named.accessibility.label.as_deref(), Some("Visible text"));

        let mut localized = WidgetNode::new("button");
        let mut localized_text = WidgetNode::new("text");
        attr(&mut localized_text, "content", "English");
        localized.children.push(localized_text);
        normalize_accessibility(&mut localized);
        assert_eq!(localized.accessibility.label.as_deref(), Some("English"));

        attr(&mut localized.children[0], "aria-hidden", "true");
        normalize_accessibility(&mut localized);
        assert_eq!(localized.accessibility.label, None);
        assert!(localized.children[0].accessibility.hidden);

        attr(&mut localized.children[0], "aria-hidden", "false");
        attr(&mut localized.children[0], "content", "Slovak");
        normalize_accessibility(&mut localized);
        assert_eq!(localized.accessibility.label.as_deref(), Some("Slovak"));

        let mut icon_button = WidgetNode::new("button");
        let mut icon = WidgetNode::new("icon");
        attr(&mut icon, "alt", "Mute");
        icon_button.children.push(icon);
        normalize_accessibility(&mut icon_button);
        assert_eq!(icon_button.accessibility.label.as_deref(), Some("Mute"));

        attr(&mut icon_button.children[0], "aria-hidden", "true");
        normalize_accessibility(&mut icon_button);
        assert_eq!(icon_button.accessibility.label, None);
    }

    #[test]
    fn normalization_rebuilds_removed_aria_metadata_from_current_attributes() {
        let mut button = WidgetNode::new("button");
        attr(&mut button, "aria-role", "switch");
        attr(&mut button, "aria-label", "Mute");
        attr(&mut button, "aria-pressed", "true");
        normalize_accessibility(&mut button);
        assert_eq!(button.accessibility.role, AccessibilityRole::Switch);
        assert_eq!(button.accessibility.label.as_deref(), Some("Mute"));
        assert!(button.accessibility.state.pressed);

        button.attributes.remove(Prop::AriaRole);
        button.attributes.remove(Prop::AriaLabel);
        button.attributes.remove(Prop::AriaPressed);
        normalize_accessibility(&mut button);

        assert_eq!(button.accessibility.role, AccessibilityRole::Button);
        assert_eq!(button.accessibility.label, None);
        assert!(!button.accessibility.state.pressed);
    }

    #[test]
    fn snapshot_resolves_relationships_only_to_visible_nodes() {
        let mut root = WidgetNode::new("box");
        let mut trigger = WidgetNode::new("button");
        attr(&mut trigger, "id", "trigger");
        attr(&mut trigger, "aria-labelledby", "label");
        attr(&mut trigger, "aria-describedby", "description");
        attr(&mut trigger, "aria-controls", "panel");

        let mut label = WidgetNode::new("text");
        attr(&mut label, "id", "label");
        attr(&mut label, "content", "Panel");
        let mut description = WidgetNode::new("text");
        attr(&mut description, "id", "description");
        attr(&mut description, "content", "Panel description");
        let mut panel = WidgetNode::new("box");
        attr(&mut panel, "id", "panel");
        let mut hidden_panel = WidgetNode::new("box");
        attr(&mut hidden_panel, "id", "hidden-panel");
        attr(&mut hidden_panel, "hidden", "true");
        let mut popover = WidgetNode::new("popover");
        attr(&mut popover, "id", "popover");
        attr(&mut popover, "anchor-ref", "trigger");
        let mut tooltip = WidgetNode::new("tooltip");
        attr(&mut tooltip, "tooltip-for", "trigger");

        let trigger_id = trigger.id;
        let label_id = label.id;
        let description_id = description.id;
        let panel_id = panel.id;
        let popover_id = popover.id;
        let tooltip_id = tooltip.id;
        root.children.push(trigger);
        root.children.push(label);
        root.children.push(description);
        root.children.push(panel);
        root.children.push(hidden_panel);
        root.children.push(popover);
        root.children.push(tooltip);

        let snapshot = AccessibilityTree::publish(&root);
        let trigger = snapshot
            .nodes
            .iter()
            .find(|node| node.id == trigger_id)
            .expect("trigger in snapshot");
        assert_eq!(trigger.info.label.as_deref(), Some("Panel"));
        assert_eq!(
            trigger.info.description.as_deref(),
            Some("Panel description")
        );
        assert_eq!(trigger.relationships.labelled_by, vec![label_id]);
        assert_eq!(trigger.relationships.described_by, vec![description_id]);
        assert_eq!(trigger.relationships.controls, vec![panel_id]);
        assert!(
            !trigger
                .relationships
                .controls
                .contains(&hidden_panel_id(&root))
        );

        let popover = snapshot
            .nodes
            .iter()
            .find(|node| node.id == popover_id)
            .expect("popover in snapshot");
        assert_eq!(popover.relationships.popover_trigger, Some(trigger_id));
        assert_eq!(trigger.info.state.expanded, Some(false));
        let tooltip = snapshot
            .nodes
            .iter()
            .find(|node| node.id == tooltip_id)
            .expect("tooltip in snapshot");
        assert_eq!(tooltip.relationships.tooltip_for, Some(trigger_id));
    }

    #[test]
    fn open_popover_expands_its_trigger() {
        let mut root = WidgetNode::new("box");
        let mut trigger = WidgetNode::new("button");
        attr(&mut trigger, "ref", "trigger");
        attr(&mut trigger, "aria-expanded", "false");
        let mut popover = WidgetNode::new("popover");
        attr(&mut popover, "anchor-ref", "trigger");
        attr(&mut popover, "open", "true");
        attr(&mut popover, "open-on", "click");
        let trigger_id = trigger.id;
        root.children.push(trigger);
        root.children.push(popover);

        let snapshot = AccessibilityTree::publish(&root);
        let trigger = snapshot
            .nodes
            .iter()
            .find(|node| node.id == trigger_id)
            .expect("trigger in snapshot");
        assert_eq!(trigger.info.state.expanded, Some(true));
        assert!(trigger.info.activatable, "a press toggles the popover");
    }

    /// A focused text field with `listbox="results"`, then `list_box` with
    /// three items: the second disabled, the third showing focus.
    fn combobox_fixture(list_box_hidden: bool) -> (WidgetNode, NodeId, NodeId, Vec<NodeId>) {
        let mut root = WidgetNode::new("box");
        let mut field = WidgetNode::new("input");
        attr(&mut field, "listbox", "results");
        attr(&mut field, "aria-label", "City");
        field.state.set(NodeState::FOCUSED | NodeState::FOCUS_VISIBLE, true);
        let field_id = field.id;
        let mut list = WidgetNode::new("list");
        attr(&mut list, "ref", "results");
        attr(&mut list, "role", "listbox");
        let list_id = list.id;
        let mut wrapper = WidgetNode::new("column");
        let mut items = Vec::new();
        for index in 0..3 {
            let mut item = WidgetNode::new("list-item");
            attr(&mut item, "content", &format!("City {index}"));
            if index == 1 {
                attr(&mut item, "disabled", "true");
            }
            if index == 2 {
                attr(&mut item, "selected", "true");
                item.state.set(NodeState::FOCUS_VISIBLE, true);
            }
            items.push(item.id);
            wrapper.children.push(item);
        }
        list.children.push(wrapper);
        root.children.push(field);
        if list_box_hidden {
            let mut popup = WidgetNode::new("box");
            attr(&mut popup, "hidden", "true");
            popup.children.push(list);
            root.children.push(popup);
        } else {
            root.children.push(list);
        }
        (root, field_id, list_id, items)
    }

    #[test]
    fn combobox_controls_its_list_box_and_names_the_active_option() {
        let (root, field_id, list_id, items) = combobox_fixture(false);
        let tree = AccessibilityTree::publish(&root);
        let node = |id: NodeId| tree.nodes.iter().find(|node| node.id == id).expect("node");

        let field = node(field_id);
        assert_eq!(field.info.role, AccessibilityRole::Combobox);
        assert_eq!(field.info.state.expanded, Some(true));
        assert_eq!(field.relationships.controls, vec![list_id]);
        assert_eq!(field.relationships.active_descendant, Some(items[2]));
        assert!(field.info.focused);

        let list = node(list_id);
        assert_eq!(list.info.role, AccessibilityRole::ListBox);
        assert_eq!(list.relationships.active_descendant, Some(items[2]));

        let options: Vec<_> = items
            .iter()
            .map(|id| {
                let option = node(*id);
                (
                    option.info.role.clone(),
                    option.info.position_in_set,
                    option.info.set_size,
                    option.info.state.disabled,
                    option.info.state.selected,
                    option.info.focused,
                )
            })
            .collect();
        let option = AccessibilityRole::Option;
        assert_eq!(
            options,
            vec![
                (option.clone(), Some(1), Some(3), false, false, false),
                (option.clone(), Some(2), Some(3), true, false, false),
                (option, Some(3), Some(3), false, true, false),
            ]
        );
    }

    #[test]
    fn combobox_relates_to_a_list_box_presented_outside_its_tree() {
        let (root, field_id, list_id, items) = combobox_fixture(true);
        let tree = AccessibilityTree::publish(&root);
        assert!(tree.nodes.iter().all(|node| node.id != list_id));
        let field = tree
            .nodes
            .iter()
            .find(|node| node.id == field_id)
            .expect("field");
        assert_eq!(field.info.state.expanded, Some(false));
        assert_eq!(field.relationships.controls, vec![list_id]);
        assert_eq!(field.relationships.active_descendant, Some(items[2]));
    }

    #[test]
    fn an_unfocused_combobox_names_no_active_option() {
        let (mut root, field_id, _, _) = combobox_fixture(false);
        root.children[0].state = NodeState::empty();
        let tree = AccessibilityTree::publish(&root);
        let field = tree
            .nodes
            .iter()
            .find(|node| node.id == field_id)
            .expect("field");
        assert_eq!(field.relationships.active_descendant, None);
    }

    #[test]
    fn list_box_options_keep_authored_set_positions() {
        let mut list = WidgetNode::new("list");
        attr(&mut list, "role", "listbox");
        for index in 0..2 {
            let mut item = WidgetNode::new("list-item");
            attr(&mut item, "aria-setsize", "40");
            attr(&mut item, "aria-posinset", &(index + 11).to_string());
            list.children.push(item);
        }
        let mut root = WidgetNode::new("box");
        root.children.push(list);
        let tree = AccessibilityTree::publish(&root);
        let options: Vec<_> = tree
            .nodes
            .iter()
            .filter(|node| node.info.role == AccessibilityRole::Option)
            .map(|node| (node.info.position_in_set, node.info.set_size))
            .collect();
        assert_eq!(options, vec![(Some(11), Some(40)), (Some(12), Some(40))]);
    }

    #[test]
    fn snapshot_filters_style_hidden_nodes() {
        let mut root = WidgetNode::new("box");
        let mut hidden = WidgetNode::new("text");
        attr(&mut hidden, "content", "Hidden by style");
        hidden.computed_style.display = Display::None;
        let mut collapsed = WidgetNode::new("text");
        attr(&mut collapsed, "content", "Collapsed by style");
        collapsed.computed_style.visibility = Visibility::Hidden;
        root.children.push(hidden);
        root.children.push(collapsed);

        let snapshot = AccessibilityTree::publish(&root);
        assert_eq!(snapshot.nodes.len(), 1);
        assert!(snapshot.nodes[0].children.is_empty());
    }

    #[test]
    fn accessibility_rejects_an_unknown_element_tree() {
        let root = WidgetNode::new("not-an-element");

        assert!(matches!(
            AccessibilityTree::try_from_widget_tree(&root),
            Err(WidgetTreeValidationError::UnknownElementTag { tag, .. })
                if tag == "not-an-element"
        ));
        assert!(AccessibilityTree::from_widget_tree(&root).nodes.is_empty());
    }

    #[test]
    fn snapshot_exposes_disabled_controls_but_removes_inert_subtrees() {
        let mut root = WidgetNode::new("box");
        let mut disabled = WidgetNode::new("button");
        let disabled_id = disabled.id;
        attr(&mut disabled, "aria-disabled", "true");
        let mut inert = WidgetNode::new("box");
        let inert_id = inert.id;
        attr(&mut inert, "inert", "true");
        let mut descendant = WidgetNode::new("button");
        let descendant_id = descendant.id;
        attr(&mut descendant, "label", "Not available");
        inert.children.push(descendant);
        root.children.push(disabled);
        root.children.push(inert);

        let snapshot = AccessibilityTree::publish(&root);
        let disabled = snapshot
            .nodes
            .iter()
            .find(|node| node.id == disabled_id)
            .expect("disabled control stays exposed");
        assert!(disabled.info.state.disabled);
        assert!(
            snapshot
                .nodes
                .iter()
                .all(|node| node.id != inert_id && node.id != descendant_id)
        );
    }

    fn hidden_panel_id(root: &WidgetNode) -> NodeId {
        root.children
            .iter()
            .find(|node| node.attributes.get(Prop::Id).map(String::as_str) == Some("hidden-panel"))
            .expect("hidden panel")
            .id
    }
}

#[cfg(test)]
mod finalized_memo_tests {
    use super::*;

    fn validate(node: &mut WidgetNode) {
        for child in &mut node.children {
            validate(child);
        }
        node.validate_finalized_subtree();
    }

    fn assert_semantics(a: &WidgetNode, b: &WidgetNode) {
        assert_eq!(a.accessibility, b.accessibility);
        for (a, b) in a.children.iter().zip(b.children.iter()) {
            assert_semantics(a, b);
        }
    }

    #[test]
    fn finalized_semantics_keep_child_text_and_inherited_eligibility_current() {
        let mut root = WidgetNode::new("button");
        let mut child = WidgetNode::new("text");
        child.attributes.insert(Prop::Content, "before".into());
        root.children.push(child);
        normalize_accessibility_finalized_memo(&mut root);
        let cached = root.finalized_accessibility.clone().unwrap();
        validate(&mut root);
        normalize_accessibility_finalized_memo(&mut root);
        assert!(std::sync::Arc::ptr_eq(
            &cached,
            root.finalized_accessibility.as_ref().unwrap()
        ));
        for change in 0..6 {
            match change {
                0 => {
                    root.children[0]
                        .attributes
                        .insert(Prop::Content, "after".into());
                }
                1 => {
                    root.attributes.insert(Prop::Disabled, "true".into());
                }
                2 => {
                    root.attributes.insert(Prop::Hidden, "true".into());
                }
                3 => {
                    root.attributes.remove(Prop::Hidden);
                }
                4 => {
                    root.children[0]
                        .attributes
                        .insert(Prop::AriaHidden, "true".into());
                }
                _ => {
                    root.children[0].attributes.remove(Prop::AriaHidden);
                    root.state.set(NodeState::FOCUSED, true);
                }
            }
            let mut full = root.clone();
            validate(&mut root);
            normalize_accessibility_finalized_memo(&mut root);
            normalize_accessibility(&mut full);
            assert_semantics(&root, &full);
        }
    }

    #[test]
    fn memo_projection_copy_preserves_authored_runtime_override_inputs() {
        let mut authored = WidgetNode::new("input");
        authored.attributes.insert(Prop::Value, "authored".into());
        let mut live = authored.clone();
        live.attributes.insert(Prop::Value, "runtime".into());
        live.state.set(NodeState::FOCUSED, true);
        normalize_accessibility_finalized_memo(&mut live);
        assert!(authored.retain_finalization_from(&live));
        assert_eq!(authored.attributes.get(Prop::Value).unwrap(), "authored");
        assert!(!authored.state.contains(NodeState::FOCUSED));
        assert_eq!(
            authored.accessibility.state.value.as_deref(),
            Some("runtime")
        );
        validate(&mut authored);
        normalize_accessibility_finalized_memo(&mut authored);
        assert_eq!(
            authored.accessibility.state.value.as_deref(),
            Some("authored")
        );
    }
}

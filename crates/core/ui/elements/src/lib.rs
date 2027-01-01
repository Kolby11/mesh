// `css_property_table!` munches one declaration arm per recursion step.
#![recursion_limit = "256"]

pub mod accessibility;
pub mod attributes;
pub mod bounds_index;
pub mod composition;
pub mod control_parts;
pub mod element;
pub mod frame;
pub mod frame_dirty;
pub mod frame_work;
pub mod interaction_contract;
pub mod layout;
pub mod lru;
pub mod popover;
pub mod prop;
pub mod pseudo_state;
pub mod shape;
pub mod style;
/// Element model and UI algorithms for MESH.
///
/// This crate owns the shared frontend intermediate representation:
/// core element definitions, `WidgetNode`, computed style data, layout
/// computation, event primitives, and accessibility tree data. It represents
/// what should be on screen but does not compile `.mesh` files, execute
/// scripts, paint pixels, or present Wayland/dev-window surfaces.
///
/// **Separation boundary**: this crate does NOT depend on `mesh-core-service`,
/// `mesh-core-wayland`, `mesh-core-render`, or `mesh-core-scripting`. Frontend
/// rendering orchestration lives in `mesh-core-render`; core shell wiring
/// lives in `mesh-core-shell`.
pub mod tree;

pub use accessibility::{
    AccessibilityCaret, AccessibilityInfo, AccessibilityOrientation, AccessibilityRelationships,
    AccessibilityRole, AccessibilityState, AccessibilityTree, AccessibilityTreeNode,
    attributes_mask_text, live_accessibility_focus, node_masks_text, normalize_accessibility,
    normalize_accessibility_before_finalization, normalize_accessibility_finalized_memo,
    normalize_accessibility_with_validated_structure, normalize_validated_accessibility_before_finalization,
    try_normalize_accessibility,
};
pub use mesh_core_component::invalid_accessibility_value;
pub use attributes::{AttrKey, AttributeMap};
pub use composition::{
    CallbackHandle, ComponentCompositionProps, HandlerTarget, RenderImport, RenderImportScope,
};
pub use control_parts::{ControlPart, control_part_names, control_part_nodes};
pub use element::{
    BASE_ELEMENT_FIELDS, ELEMENT_CONTRACT_DEFS, ELEMENT_TYPE_DEFS, ElementAttributeDef,
    ElementAttributeType, ElementContractDef, ElementDiagnostic, ElementDiagnosticKind,
    ElementEventDef, ElementFamily, ElementFieldDef, ElementFieldType, ElementKind, ElementRect,
    ElementSnapshot, ElementStateFlag, ElementStateSnapshot, ElementTypeDef, common_state_flags,
    divide_lengths, element_contract_for_tag, element_contract_tags, element_default_attributes_for_tag,
    element_input_type_for_tag, element_runtime_tag_for_tag, element_snapshot,
    element_snapshot_json, element_type_for_tag, scale_snapshot_lengths, unsupported_attribute,
    validate_element_attribute, validate_element_event,
};
pub use frame::{
    FrameNode, FramePhase, FramePhaseStamps, FrameSemanticNode, FrameSemanticRelationships,
    FrameSnapshot, FrameSnapshotError, PhaseStamp, SemanticChange, SemanticChangeKind,
    SemanticDiff, SemanticField, StableNodeIdentity,
};
pub use frame_dirty::FrameDirty;
pub use interaction_contract::{
    AffineClip, AffineClipMask, AffineClipStack, AffineTransform, HOVER_INTENT_CLOSE_DELAY, InteractionTarget,
    NodeEligibility, child_eligibility, child_transform, local_transform, node_can_receive_target,
    node_can_receive_target_from,
    node_clip, node_clips_children, node_eligibility, node_layout_bounds, node_transform, paint_child_transform,
    paint_node_clip, paint_node_layout_bounds, paint_node_transform, root_transform,
    transformed_layout_at, transformed_layout_for, transformed_offset,
};
pub use layout::{
    IntrinsicLayoutCache, LayoutChange, LayoutEngine, LayoutRect, PerSurfaceLayoutState, TextMeasureContext,
    TextMeasureRevisions, TextMeasurer,
};
pub use popover::{
    PopoverAnchor, PopoverConstraintAdjustment, PopoverGrab, PopoverGravity, PopoverOpenOn,
    PopoverPlacement, PopoverPlacementDiagnostic, PopoverPlacementDiagnosticKind,
    PopoverPlacementField,
};
pub use prop::{ChangeClass, Prop, PropType};
pub use shape::{ShapeFillRule, ShapeGeometry, ShapeKind, ShapeOp, ShapePath};
pub use pseudo_state::{
    PSEUDO_STATE_TABLE, PseudoState, PseudoStateKind, PseudoStateSpec, authored_element_state,
    pseudo_state_mask, pseudo_state_specs,
};
pub use style::{
    AlignContent, AlignItems, AlignSelf, BlendMode, BorderStyle, BoxShadow, Color, ComputedStyle,
    CornerShape, Outline,
    CornerShapes, Corners, Dimension, Display, Edges, FlexDirection, FlexWrap, FontStyle,
    TextTransform, JustifyContent, ObjectFit, Overflow, Position, StepPosition, StyleContext,
    StyleResolver, StyleRuleIndex, StyleVariables,
    TextAlign, TextDirection, TextOverflow, TextShadow, Transform2D, TransitionEasing,
    TransitionProperties, TransitionStyle, VisualFilter, WhiteSpace,
    retain_latest_theme_style_caches,
};
pub use tree::EventHandlerCall;
pub use tree::{
    InnerKeyedLoop, InputPreedit, KeyedTemplateItem, KeyedTemplateList, NodeId,
    NodeState, OpenBinding, OpenMotion, PaintOrderChildren, PlacedPopup, TemplateBindings,
    TemplateHandlerBinding, TextSelection, WidgetNode, WidgetScrollMetrics,
    WidgetTreeValidationError, WindowSurfaceState, children_in_paint_order,
    for_each_node_at_paths_mut, paint_order_child_indices, validate_widget_tree,
};

/// Abstraction over the source of variable values for template evaluation.
///
/// Implemented by the scripting layer to provide script-side state
/// without `mesh-core-elements` depending on `mesh-core-scripting`.
/// Items of a windowed `{#for}` list a host has asked to build.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualRange {
    /// First built item.
    pub first: usize,
    /// One past the last built item, overscan included. [`Self::FULL`] builds
    /// every item.
    pub last: usize,
    /// Main-axis size of one item in px, gap excluded; zero when not yet
    /// measured.
    pub extent: f32,
    /// Main-axis px of the leading and trailing spacers when the items are not
    /// all the same size, measured where known and estimated elsewhere. `None`
    /// derives both from `extent`.
    pub spacers: Option<(f32, f32)>,
    /// Items per line when the list wraps into a grid, where `extent` is one
    /// line's height and the window covers whole lines; 1 for a one-axis list.
    pub columns: usize,
}

impl VirtualRange {
    /// Marks a list that must be built in full.
    pub const FULL: Self = Self {
        first: 0,
        last: usize::MAX,
        extent: 0.0,
        spacers: None,
        columns: 1,
    };

    pub fn is_full(self) -> bool {
        self.first == 0 && self.last == usize::MAX
    }
}

/// The variables enclosing `{#for}` iterations bind, innermost first. An
/// iteration shares its enclosing iterations' bindings rather than copying
/// them, so nested loops do not repeat an outer item in every inner one.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct TemplateLocals {
    name: String,
    value: serde_json::Value,
    outer: Option<std::sync::Arc<TemplateLocals>>,
    origin: Option<LoopOrigin>,
}

/// Which iteration of which `{#for}` block bound a [`TemplateLocals`] layer.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoopOrigin {
    /// Source offset of the `{#for}` block, unique within its file.
    pub loop_start: usize,
    pub ordinal: usize,
}

/// Bindings compare by name and value; where they came from is not part of
/// what an expression can observe.
impl PartialEq for TemplateLocals {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.value == other.value && self.outer == other.outer
    }
}

impl TemplateLocals {
    /// Bind `name` to `value` over the `outer` bindings, shadowing an outer
    /// binding of the same name.
    pub fn bind(
        outer: Option<std::sync::Arc<TemplateLocals>>,
        name: impl Into<String>,
        value: serde_json::Value,
    ) -> Self {
        Self {
            name: name.into(),
            value,
            outer,
            origin: None,
        }
    }

    /// [`Self::bind`] for the iteration `origin` of a `{#for}` block.
    pub fn bind_at(
        outer: Option<std::sync::Arc<TemplateLocals>>,
        name: impl Into<String>,
        value: serde_json::Value,
        origin: LoopOrigin,
    ) -> Self {
        Self {
            origin: Some(origin),
            ..Self::bind(outer, name, value)
        }
    }

    /// This iteration's own binding: its name and value.
    pub fn binding(&self) -> (&str, &serde_json::Value) {
        (&self.name, &self.value)
    }

    /// The loop iteration that bound this layer, when recorded.
    pub fn origin(&self) -> Option<LoopOrigin> {
        self.origin
    }

    /// The outermost layer's binding: its name and value.
    pub fn outermost(&self) -> (&str, &serde_json::Value) {
        let layer = self.layers().last().unwrap_or(self);
        (&layer.name, &layer.value)
    }

    /// The enclosing iteration's bindings.
    pub fn outer(&self) -> Option<&std::sync::Arc<TemplateLocals>> {
        self.outer.as_ref()
    }

    fn layers(&self) -> impl Iterator<Item = &TemplateLocals> {
        std::iter::successors(Some(self), |layer| layer.outer.as_deref())
    }

    /// The innermost value bound to `name`.
    pub fn get(&self, name: &str) -> Option<&serde_json::Value> {
        self.layers()
            .find(|layer| layer.name == name)
            .map(|layer| &layer.value)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Every bound name, innermost first, each once.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.layers().enumerate().filter_map(move |(depth, layer)| {
            (!self.layers().take(depth).any(|inner| inner.name == layer.name))
                .then_some(&layer.name)
        })
    }

    /// The bindings of `names` that are bound, as a JSON object.
    pub fn select<'a>(
        &self,
        names: impl IntoIterator<Item = &'a String>,
    ) -> serde_json::Map<String, serde_json::Value> {
        names
            .into_iter()
            .filter_map(|name| Some((name.clone(), self.get(name)?.clone())))
            .collect()
    }
}

pub trait VariableStore {
    fn get(&self, name: &str) -> Option<serde_json::Value>;
    fn get_ref<'a>(&'a self, name: &str) -> Option<&'a serde_json::Value> {
        let _ = name;
        None
    }
    fn keys(&self) -> Vec<String>;
    /// Look up a translation key. Returns `None` if no locale engine is available.
    fn translate(&self, key: &str) -> Option<String> {
        let _ = key;
        None
    }
    fn template_locals(&self) -> Option<&std::sync::Arc<TemplateLocals>> {
        None
    }
    /// Stable identity inherited from a keyed `{#for}` iteration, if any.
    fn loop_identity(&self) -> Option<&str> {
        None
    }
    /// Retained collection identity for a fixed-shape keyed native loop.
    fn keyed_template_item(&self) -> Option<KeyedTemplateItem> {
        None
    }
    /// The range a host has chosen for the windowed `{#for}` list with this
    /// identity. `None` builds the initial window.
    fn virtual_window(&self, list_id: &str) -> Option<VirtualRange> {
        let _ = list_id;
        None
    }
    /// Largest surface extent in px the host is painting, so a list's initial
    /// window can cover the viewport before any row has been measured.
    fn virtual_viewport_hint(&self) -> Option<f32> {
        None
    }
    /// Whether a host drives windowed lists in this store. Large unannotated
    /// `{#for}` lists are only windowed automatically when it does.
    fn supports_virtual_windows(&self) -> bool {
        false
    }
    /// Whether expressions also read a captured loop item.
    fn in_loop(&self) -> bool {
        false
    }
    fn record_template_service_reads(&self, reads: &[(String, String)]) {
        let _ = reads;
    }
}

#[cfg(test)]
mod template_locals_tests {
    use super::TemplateLocals;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn inner_bindings_shadow_and_share_outer_ones() {
        let section = Arc::new(TemplateLocals::bind(None, "section", json!({"rows": [1, 2, 3]})));
        let row = TemplateLocals::bind(Some(Arc::clone(&section)), "row", json!(2));
        let shadowed = TemplateLocals::bind(Some(Arc::new(row.clone())), "section", json!("inner"));

        assert_eq!(row.get("section"), Some(&json!({"rows": [1, 2, 3]})));
        assert_eq!(row.get("row"), Some(&json!(2)));
        assert_eq!(row.get("missing"), None);
        assert_eq!(shadowed.get("section"), Some(&json!("inner")));
        assert_eq!(
            shadowed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["section", "row"]
        );
        let names = ["row".to_string(), "missing".to_string()];
        assert_eq!(row.select(&names), json!({"row": 2}).as_object().unwrap().clone());
        assert!(
            row.outer.as_ref().is_some_and(|outer| Arc::ptr_eq(outer, &section)),
            "an inner iteration refers to the enclosing bindings instead of copying them"
        );
    }
}

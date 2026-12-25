/// Flexbox-subset layout engine.
///
/// Computes `LayoutRect` for every node in a widget tree. Supports row/column
/// direction, flex-grow/shrink, gap, padding, and margin.
use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use crate::lru::ByteLruCache;
use crate::style::{
    AlignContent, AlignItems, AlignSelf, Dimension, Display, Edges, FlexDirection, FontStyle,
    JustifyContent, Overflow, Position, TextDirection, WhiteSpace,
};
use crate::tree::{NodeId, WidgetNode, validate_widget_tree};
use taffy::TaffyTree;
use taffy::geometry::{Point as TaffyPoint, Rect as TaffyRect, Size as TaffySize};
use taffy::prelude::{AvailableSpace as TaffyAvailableSpace, NodeId as TaffyNodeId};
use taffy::style as taffy_style;

/// Trait for measuring text dimensions. Implemented outside `mesh-core-elements` (in the
/// shell render stack) and injected so the layout engine can shrink-wrap text
mod lowering;
mod producer;
mod retained;
mod sparse;
pub use producer::ObservedLayoutTree;

use lowering::*;
use retained::*;

/// nodes without taking a direct dependency on the renderer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TextMeasureRevisions {
    /// Revision of the resource/catalog snapshot used for shaping.
    pub resource_revision: u64,
    /// Revision of the measurer's own configuration and runtime state.
    pub measurer_revision: u64,
}

/// Complete shaping and wrapping input for one intrinsic text measurement.
///
/// This is deliberately independent of a renderer implementation. A renderer
/// may use additional internal state, but it must report changes to that state
/// through [`TextMeasureRevisions`] so layout caches cannot reuse an old
/// result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextMeasureContext<'a> {
    pub text: &'a str,
    pub font_family: &'a str,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_style: FontStyle,
    pub letter_spacing: f32,
    pub line_height: f32,
    pub text_direction: TextDirection,
    pub white_space: WhiteSpace,
    /// The most wrapped lines the measured size may hold; `None` is
    /// unlimited. Lines past the limit add neither width nor height.
    pub max_lines: Option<u32>,
    /// Optional language tag used by the shaping backend. An empty value
    /// means that the backend's current locale applies.
    pub language: &'a str,
    /// Backend-specific shaping feature settings. The value is opaque to the
    /// layout crate but remains part of the cache identity.
    pub shaping_features: &'a str,
    /// `None` means unconstrained natural width. `Some` is the width used for
    /// wrapping, unless `white_space` is [`WhiteSpace::Nowrap`].
    pub max_width: Option<f32>,
    pub revisions: TextMeasureRevisions,
}

impl<'a> TextMeasureContext<'a> {
    pub fn new(
        text: &'a str,
        font_family: &'a str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: Option<f32>,
    ) -> Self {
        Self {
            text,
            font_family,
            font_size,
            font_weight,
            font_style: FontStyle::Normal,
            letter_spacing: 0.0,
            line_height,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            max_lines: None,
            language: "",
            shaping_features: "",
            max_width,
            revisions: TextMeasureRevisions::default(),
        }
    }
}

pub trait TextMeasurer {
    /// Return `(width, height)` in logical pixels for the complete shaping
    /// and wrapping context.
    fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32);

    /// Return the resource and measurer revisions that affect this result.
    /// Implementations with no mutable shaping state can keep the default.
    fn revisions(&self) -> TextMeasureRevisions {
        TextMeasureRevisions::default()
    }
}

/// A visible node whose final layout rect changed in one layout pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutChange {
    pub id: NodeId,
    pub before: LayoutRect,
    pub after: LayoutRect,
}

/// Computed layout rectangle for a node.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayoutRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl LayoutRect {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaffyLayoutDiagnostic {
    pub node_id: NodeId,
    pub tag: String,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct TaffyLayoutReport {
    pub diagnostics: Vec<TaffyLayoutDiagnostic>,
}

const CONTENT_DIMENSION_TAFFY_DIAGNOSTIC: &str =
    "content dimension mapped through Taffy measurement";

impl TaffyLayoutReport {
    pub fn is_clean(&self) -> bool {
        self.diagnostics.is_empty()
    }
}

fn record_taffy_diagnostic(
    report: &mut TaffyLayoutReport,
    node: &WidgetNode,
    reason: impl Into<String>,
) {
    report.diagnostics.push(TaffyLayoutDiagnostic {
        node_id: node.id,
        tag: node.tag.clone(),
        reason: reason.into(),
    });
}

const INTRINSIC_TEXT_CACHE_CAPACITY: usize = 512;
const INTRINSIC_TEXT_CACHE_MAX_BYTES: usize = 512 * 1024;

#[derive(Debug)]
pub struct IntrinsicLayoutCache {
    text_measurements: ByteLruCache<TextMeasureKey, (f32, f32)>,
    text_measure_revisions: Option<TextMeasureRevisions>,
}

impl Default for IntrinsicLayoutCache {
    fn default() -> Self {
        Self {
            text_measurements: ByteLruCache::new(
                INTRINSIC_TEXT_CACHE_CAPACITY,
                INTRINSIC_TEXT_CACHE_MAX_BYTES,
            ),
            text_measure_revisions: None,
        }
    }
}

impl IntrinsicLayoutCache {
    fn invalidate_text_measurements_if_needed(&mut self, revisions: TextMeasureRevisions) {
        if self.text_measure_revisions == Some(revisions) {
            return;
        }
        self.text_measurements.clear();
        self.text_measure_revisions = Some(revisions);
    }

    fn get_text_measurement(&mut self, key: &TextMeasureKey) -> Option<(f32, f32)> {
        self.text_measurements.get(key).copied()
    }

    fn insert_text_measurement(&mut self, key: TextMeasureKey, value: (f32, f32)) {
        let weight = key.estimated_bytes();
        self.text_measurements.insert(key, value, weight);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TextMeasureKey {
    content: Arc<str>,
    font_family: Arc<str>,
    font_size: u32,
    font_weight: u16,
    font_style: FontStyle,
    letter_spacing: u32,
    line_height: u32,
    text_direction: TextDirection,
    white_space: WhiteSpace,
    max_lines: Option<u32>,
    language: Arc<str>,
    shaping_features: Arc<str>,
    max_width: Option<u32>,
    resource_revision: u64,
    measurer_revision: u64,
}

impl TextMeasureKey {
    fn estimated_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(size_of::<(f32, f32)>())
            .saturating_add(self.content.len())
            .saturating_add(self.font_family.len())
            .saturating_add(self.language.len())
            .saturating_add(self.shaping_features.len())
            .saturating_add(4 * size_of::<usize>())
    }
}

/// The layout engine. Stateless — call `compute` on a widget tree.
pub struct LayoutEngine;

/// Retained layout state for one surface, holding a generational node arena,
/// Taffy's computation caches, and stable runtime-to-layout identities.
pub struct PerSurfaceLayoutState {
    /// The retained Taffy layout tree, mutated incrementally.
    pub tree: ObservedLayoutTree,
    /// Maps stable runtime [`NodeId`] values to retained Taffy nodes.
    ///
    /// Runtime IDs are hash-chained from the same stable paths formerly kept
    /// here as `_mesh_key` strings, so retained lookup no longer hashes or
    /// clones long ancestor paths.
    pub node_map: HashMap<NodeId, TaffyNodeId>,
    /// The subset of [`Self::node_map`] whose identity survives structural
    /// reconciliation. Unkeyed nodes still have entries in `node_map` so
    /// layout write-back never needs a second full-tree index, but are
    /// deliberately recreated when the tree shape changes.
    stable_node_ids: HashSet<NodeId>,
    /// Text measurement inputs keyed by stable node identity. Keeping these
    /// alongside the retained Taffy nodes avoids rebuilding text content and
    /// style contexts on every layout-dirty frame.
    text_nodes: HashMap<NodeId, TextMeasureData>,
    component_wrappers: lowering::ComponentWrapperStyles,
    /// Revisions used by the last successful layout pass. A revision change
    /// invalidates intrinsic text geometry even when no node dirty flag was
    /// emitted by the caller.
    text_measure_revisions: TextMeasureRevisions,
    /// `(width, height)` used in the last `compute_layout` call.
    pub last_available: (f32, f32),
    /// `false` after theme/locale/source-reload resets; forces a
    /// full fresh-build on the next pass, which then sets `valid = true`.
    pub valid: bool,
    projection: HashMap<NodeId, sparse::LayoutProjection>,
    reverse_nodes: HashMap<TaffyNodeId, NodeId>,
    /// Exact geometry changes since the previous successful layout, or `None`
    /// when no complete projection exists (for example after a topology change).
    pub changed_nodes: Option<HashSet<NodeId>>,
    /// Rects of visible nodes that moved or resized in the last pass, in
    /// write order (parents before children). Empty after a pass that
    /// rebuilt the retained layout, changed the available size, or changed
    /// text measurement, since those changes are not animated.
    pub layout_changes: Vec<LayoutChange>,
    #[cfg(test)]
    fail_next_layout: bool,
}

// SAFETY: `PerSurfaceLayoutState` is an owned per-surface cache. The shell may
// move a `FrontendSurfaceComponent` between threads because `ShellComponent`
// requires `Send`, but layout mutation happens only through `&mut self`; the
// retained layout arena is never shared concurrently.
unsafe impl Send for PerSurfaceLayoutState {}

impl PerSurfaceLayoutState {
    /// Construct a fresh, invalid state (equivalent to `Default`).
    pub fn new() -> Self {
        Self {
            tree: ObservedLayoutTree::new(),
            node_map: HashMap::new(),
            stable_node_ids: HashSet::new(),
            text_nodes: HashMap::new(),
            component_wrappers: HashMap::new(),
            text_measure_revisions: TextMeasureRevisions::default(),
            last_available: (0.0, 0.0),
            valid: false,
            projection: HashMap::new(),
            reverse_nodes: HashMap::new(),
            changed_nodes: None,
            layout_changes: Vec::new(),
            #[cfg(test)]
            fail_next_layout: false,
        }
    }

    /// Fold the change reports of an earlier pass over the same frame into
    /// the last pass's, so they describe the frame rather than its final pass.
    pub fn merge_previous_pass(
        &mut self,
        changed_nodes: Option<HashSet<NodeId>>,
        layout_changes: Vec<LayoutChange>,
    ) {
        self.changed_nodes = match (self.changed_nodes.take(), changed_nodes) {
            (Some(mut last), Some(previous)) => {
                last.extend(previous);
                Some(last)
            }
            _ => None,
        };
        let mut last = std::mem::take(&mut self.layout_changes);
        let finals: HashMap<NodeId, LayoutRect> =
            last.iter().map(|change| (change.id, change.after)).collect();
        let earlier: HashSet<NodeId> = layout_changes.iter().map(|change| change.id).collect();
        last.retain(|change| !earlier.contains(&change.id));
        self.layout_changes = layout_changes
            .into_iter()
            .map(|change| LayoutChange {
                after: finals.get(&change.id).copied().unwrap_or(change.after),
                ..change
            })
            .filter(|change| change.before != change.after)
            .chain(last)
            .collect();
    }
}

impl Default for PerSurfaceLayoutState {
    fn default() -> Self {
        Self::new()
    }
}

impl LayoutEngine {
    /// Compute layout for the entire tree within the given bounds.
    pub fn compute(root: &mut WidgetNode, available_width: f32, available_height: f32) {
        let mut cache = IntrinsicLayoutCache::default();
        Self::compute_with_intrinsic_cache_and_measurer(
            root,
            available_width,
            available_height,
            &mut cache,
            None,
        );
    }

    /// Like `compute` but with an optional text measurer for accurate shrink-wrapping.
    pub fn compute_with_measurer(
        root: &mut WidgetNode,
        available_width: f32,
        available_height: f32,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        let mut cache = IntrinsicLayoutCache::default();
        Self::compute_with_intrinsic_cache_and_measurer(
            root,
            available_width,
            available_height,
            &mut cache,
            measurer,
        );
    }

    /// Reuses retained intrinsic probe results across layout passes.
    pub fn compute_with_intrinsic_cache_and_measurer(
        root: &mut WidgetNode,
        available_width: f32,
        available_height: f32,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        if let Err(error) = validate_widget_tree(root) {
            tracing::error!(
                target: "mesh::layout",
                error = %error,
                "rejecting invalid widget tree before layout"
            );
            return;
        }
        let text_measure_revisions = measurer
            .map(|measurer| measurer.revisions())
            .unwrap_or_default();
        intrinsic_cache.invalidate_text_measurements_if_needed(text_measure_revisions);
        Self::compute_taffy_layout_with_cache(
            root,
            available_width,
            available_height,
            intrinsic_cache,
            measurer,
        );
    }

    fn compute_taffy_layout_with_cache(
        root: &mut WidgetNode,
        available_width: f32,
        available_height: f32,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        let _span = tracing::debug_span!("layout").entered();
        let mut report = TaffyLayoutReport::default();
        let mut tree = lowering::unrounded_taffy_tree();
        let mut node_map = HashMap::new();
        let mut text_nodes = HashMap::new();

        match build_taffy_tree(
            root,
            &mut tree,
            &mut node_map,
            &mut text_nodes,
            &mut HashMap::new(),
            &mut report,
        ) {
            Ok(root_id) => {
                let available_space = TaffySize {
                    width: TaffyAvailableSpace::Definite(available_width),
                    height: TaffyAvailableSpace::Definite(available_height),
                };

                if let Err(error) = tree.compute_layout_with_measure(
                    root_id,
                    available_space,
                    |known_dimensions, available_space, _node_id, context, style| {
                        measure_taffy_node(
                            known_dimensions,
                            available_space,
                            style,
                            context.map(|node_id| *node_id),
                            &text_nodes,
                            intrinsic_cache,
                            measurer,
                        )
                    },
                ) {
                    tracing::warn!(
                        target: "mesh::layout",
                        error = %error,
                        "taffy layout computation failed"
                    );
                    zero_layout_subtree(root);
                } else {
                    write_taffy_layout(root, &tree, &node_map, available_width, available_height);
                }
            }
            Err(error) => {
                tracing::warn!(
                    target: "mesh::layout",
                    error = %error,
                    "taffy layout tree construction failed"
                );
                zero_layout_subtree(root);
            }
        }

        for diagnostic in &report.diagnostics {
            if is_expected_taffy_measurement_diagnostic(&diagnostic.reason) {
                tracing::debug!(
                    target: "mesh::layout",
                    node_id = diagnostic.node_id,
                    tag = %diagnostic.tag,
                    reason = %diagnostic.reason,
                    "taffy layout diagnostic"
                );
            } else {
                tracing::warn!(
                    target: "mesh::layout",
                    node_id = diagnostic.node_id,
                    tag = %diagnostic.tag,
                    reason = %diagnostic.reason,
                    "taffy layout diagnostic"
                );
            }
        }
    }

    /// Compute layout by mutating a retained per-surface Taffy tree.
    pub fn compute_incremental(
        root: &mut WidgetNode,
        state: &mut PerSurfaceLayoutState,
        available_width: f32,
        available_height: f32,
        dirty_layout: bool,
        dirty_structural: bool,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        Self::compute_incremental_with_dirty_nodes(
            root,
            state,
            available_width,
            available_height,
            dirty_layout,
            dirty_structural,
            None,
            intrinsic_cache,
            measurer,
        );
    }

    /// Compute layout by mutating a retained per-surface Taffy tree, optionally
    /// limiting style/context synchronization to known layout-relevant dirty
    /// nodes on non-structural frames. Callers must set `dirty_structural`
    /// whenever node identity, tags or children change; retained structure is
    /// validated once, then reused until that flag or invalid state requires it.
    pub fn compute_incremental_with_dirty_nodes(
        root: &mut WidgetNode,
        state: &mut PerSurfaceLayoutState,
        available_width: f32,
        available_height: f32,
        dirty_layout: bool,
        dirty_structural: bool,
        dirty_node_ids: Option<&HashSet<NodeId>>,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        Self::compute_incremental_with_dirty_sources(
            root,
            state,
            available_width,
            available_height,
            dirty_layout,
            dirty_structural,
            dirty_node_ids,
            None,
            intrinsic_cache,
            measurer,
            false,
        );
    }

    /// Compute layout using owned snapshots of the nodes whose layout inputs
    /// changed. The snapshots are intentionally owned because the caller's
    /// live tree must be mutably borrowed for Taffy's layout write-back.
    /// `WidgetNode` uses copy-on-write authored and child payloads, so this is
    /// proportional to the sparse dirty set rather than the whole tree.
    pub fn compute_incremental_with_dirty_node_snapshots(
        root: &mut WidgetNode,
        state: &mut PerSurfaceLayoutState,
        available_width: f32,
        available_height: f32,
        dirty_layout: bool,
        dirty_structural: bool,
        dirty_node_snapshots: Option<&[WidgetNode]>,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        Self::compute_incremental_with_dirty_sources(
            root,
            state,
            available_width,
            available_height,
            dirty_layout,
            dirty_structural,
            None,
            dirty_node_snapshots,
            intrinsic_cache,
            measurer,
            false,
        );
    }

    /// Lay out explicit changes in an otherwise structurally unchanged tree.
    /// Paths are checked against the previous finalized frame before mutation.
    /// Resize, text-resource changes and invalid retained state use the full path.
    pub fn compute_incremental_for_stable_tree(
        root: &mut WidgetNode,
        state: &mut PerSurfaceLayoutState,
        snapshot: &crate::FrameSnapshot,
        dirty_nodes: &HashSet<NodeId>,
        available_width: f32,
        available_height: f32,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
    ) {
        let snapshots = snapshot
            .live_nodes(root, dirty_nodes, || {
                crate::frame_work::visit(crate::frame_work::Pass::LayoutSync);
            })
            .filter(|nodes| nodes.len() == dirty_nodes.len())
            .map(|nodes| {
                nodes
                    .into_iter()
                    .map(|(_, node)| node.clone())
                    .filter(|node| {
                        // Surface sizing includes the root even when its inputs
                        // are unchanged; that synthetic dirt needs no synchronization.
                        node.id != root.id
                            || node.tag == "text"
                            || !snapshot.node_by_id(node.id).is_some_and(|old| {
                                old.tag() == node.tag
                                    && old.style() == &node.computed_style
                                    && old.attributes() == &node.attributes
                            })
                    })
                    .collect::<Vec<_>>()
            });
        Self::compute_incremental_with_dirty_sources(
            root,
            state,
            available_width,
            available_height,
            true,
            false,
            None,
            snapshots.as_deref(),
            intrinsic_cache,
            measurer,
            snapshots.is_some(),
        );
    }

    fn compute_incremental_with_dirty_sources(
        root: &mut WidgetNode,
        state: &mut PerSurfaceLayoutState,
        available_width: f32,
        available_height: f32,
        dirty_layout: bool,
        dirty_structural: bool,
        dirty_node_ids: Option<&HashSet<NodeId>>,
        dirty_node_snapshots: Option<&[WidgetNode]>,
        intrinsic_cache: &mut IntrinsicLayoutCache,
        measurer: Option<&dyn TextMeasurer>,
        stable_tree: bool,
    ) {
        state.changed_nodes = None;
        state.layout_changes.clear();
        let text_measure_revisions = measurer
            .map(|measurer| measurer.revisions())
            .unwrap_or_default();
        // Paint-only frames cannot change geometry: a valid retained layout
        // with no structural or layout dirt, the same available space, and the
        // same text measurements leaves the Taffy tree untouched below. Return
        // before validating: the validation walk visits every node, and the
        // next frame that does lay out validates first.
        if state.valid
            && !dirty_structural
            && !dirty_layout
            && state.last_available == (available_width, available_height)
            && state.text_measure_revisions == text_measure_revisions
            && retained_taffy_id(root, state).is_some()
        {
            intrinsic_cache.invalidate_text_measurements_if_needed(text_measure_revisions);
            state.changed_nodes = Some(HashSet::new());
            return;
        }
        if (!state.valid || dirty_structural)
            && let Err(error) = validate_widget_tree(root)
        {
            tracing::error!(
                target: "mesh::layout",
                error = %error,
                "rejecting invalid widget tree before incremental layout"
            );
            state.valid = false;
            return;
        }
        intrinsic_cache.invalidate_text_measurements_if_needed(text_measure_revisions);
        if !state.valid {
            compute_fresh_retained_layout(
                root,
                state,
                available_width,
                available_height,
                intrinsic_cache,
                measurer,
            );
            state.layout_changes.clear();
            return;
        }

        let measurement_changed = state.text_measure_revisions != text_measure_revisions;
        if dirty_structural {
            compute_structural_retained_layout(
                root,
                state,
                available_width,
                available_height,
                measurement_changed,
                intrinsic_cache,
                measurer,
            );
            return;
        }

        let Some(root_id) = retained_taffy_id(root, state) else {
            state.valid = false;
            compute_fresh_retained_layout(
                root,
                state,
                available_width,
                available_height,
                intrinsic_cache,
                measurer,
            );
            state.layout_changes.clear();
            return;
        };

        let available_changed = state.last_available != (available_width, available_height);
        // Paint-only frames cannot change geometry. Leave the retained Taffy
        // tree untouched and defer style/context synchronization until a
        // layout-dirty frame, when it is needed immediately before layout.
        // This avoids rebuilding two maps, converting every ComputedStyle,
        // and calling set_style for every node on animation/repaint frames.
        if !available_changed && !dirty_layout && !measurement_changed {
            return;
        }

        if stable_tree
            && !available_changed
            && !measurement_changed
            && let (Some(nodes), Some(measurer)) = (dirty_node_snapshots, measurer)
            && preserve_text_patch_geometry(state, nodes, intrinsic_cache, measurer)
        {
            return;
        }

        let mut report = TaffyLayoutReport::default();
        let synchronization = if measurement_changed {
            // A resource/measurer change can affect any text node, including
            // nodes omitted from a sparse dirty snapshot. Synchronize the
            // complete retained tree and mark it dirty so Taffy cannot reuse
            // its prior intrinsic result.
            update_retained_node_styles(root, false, state, true, None, &mut report)
        } else if let Some(dirty_node_snapshots) = dirty_node_snapshots {
            update_retained_node_snapshots(state, dirty_layout, dirty_node_snapshots, &mut report)
        } else {
            update_retained_node_styles(
                root,
                false,
                state,
                dirty_layout,
                dirty_node_ids,
                &mut report,
            )
        };
        if let Err(error) = synchronization {
            tracing::warn!(
                target: "mesh::layout",
                error = %error,
                "retained layout synchronization failed; preserving last-known-good geometry"
            );
            state.valid = false;
            log_taffy_report(&report);
            return;
        }

        #[cfg(test)]
        if state.fail_next_layout {
            state.fail_next_layout = false;
            tracing::warn!(
                target: "mesh::layout",
                "injected retained taffy layout failure; preserving last-known-good geometry"
            );
            state.valid = false;
            log_taffy_report(&report);
            return;
        }

        // A dirty node that was hidden and stays hidden cannot move anything.
        let sparse_layout = stable_tree
            && !available_changed
            && !measurement_changed
            && !state.projection.is_empty();
        if sparse_layout
            && dirty_node_snapshots.is_some_and(|nodes| {
                nodes.iter().all(|node| {
                    state.projection.get(&node.id).is_some_and(|old| {
                        old.hidden
                            && (node.computed_style.display == Display::None || old.hidden_ancestor)
                    })
                })
            })
        {
            state.changed_nodes = Some(HashSet::new());
            return;
        }

        if available_changed || dirty_layout || measurement_changed {
            let available_space = taffy_available_space(available_width, available_height);
            let (tree, text_nodes) = (&mut state.tree, &state.text_nodes);
            if let Err(error) = tree.compute_layout_with_measure(
                root_id,
                available_space,
                |known_dimensions, available_space, _node_id, context, style| {
                    measure_taffy_node(
                        known_dimensions,
                        available_space,
                        style,
                        context.map(|node_id| *node_id),
                        text_nodes,
                        intrinsic_cache,
                        measurer,
                    )
                },
            ) {
                tracing::warn!(
                    target: "mesh::layout",
                    error = %error,
                    "retained taffy layout computation failed; preserving last-known-good geometry"
                );
                state.valid = false;
            } else {
                if let Some(dirty) = dirty_node_snapshots.filter(|_| sparse_layout) {
                    state.changed_nodes = sparse::write_sparse_layout(
                        root,
                        state,
                        dirty,
                        available_width,
                        available_height,
                    );
                } else {
                    sparse::write_full_layout(root, state, available_width, available_height);
                }
                if available_changed || measurement_changed {
                    state.layout_changes.clear();
                }
                state.last_available = (available_width, available_height);
                state.text_measure_revisions = text_measure_revisions;
            }
        }

        log_taffy_report(&report);
    }
}

#[cfg(test)]
mod tests;

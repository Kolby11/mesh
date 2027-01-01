use super::sequence::{PaintSequence, PaintSequenceCursor, PaintSequenceIter};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

use mesh_core_elements::style::{
    BackgroundPaint, BlendMode, Color, CornerShapes, Corners, Edges, FontStyle, MaskImage,
    Overflow, TextAlign, TextDirection, TextOverflow, WhiteSpace,
};
use mesh_core_elements::{
    AffineClip, AffineTransform, BoxShadow, Outline, TextShadow, VisualFilter,
};
use mesh_core_elements::{LayoutRect, NodeId};

use crate::fractional_scale::{DeviceRect, FractionalScale};

use super::build::*;
use super::spans::PaintSpanSequence;
use super::subtree::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayPrimitiveSlot {
    Background,
    Border,
    Text,
    Icon,
    Generic,
}

pub(super) const DISPLAY_PRIMITIVE_SLOTS: [DisplayPrimitiveSlot; 5] = [
    DisplayPrimitiveSlot::Background,
    DisplayPrimitiveSlot::Border,
    DisplayPrimitiveSlot::Text,
    DisplayPrimitiveSlot::Icon,
    DisplayPrimitiveSlot::Generic,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayListKey {
    pub node_id: NodeId,
    pub slot: DisplayPrimitiveSlot,
}

/// Hashes node IDs and primitive slots, the only keys of a [`NodeMap`]. IDs
/// come from a counter in this process, so no input can choose colliding ones,
/// and one frame looks up several keys per node.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct NodeKeyHasher(u64);

impl Hasher for NodeKeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write_u64(&mut self, value: u64) {
        let mixed = (self.0.rotate_left(5) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = mixed ^ (mixed >> 32);
    }

    fn write_isize(&mut self, value: isize) {
        self.write_u64(value as u64);
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }
}

pub(super) type NodeMap<K, V> = HashMap<K, V, BuildHasherDefault<NodeKeyHasher>>;
pub(super) type EntryMap = NodeMap<DisplayListKey, DisplayListEntry>;
pub(super) type SubtreeMap = NodeMap<NodeId, Arc<RetainedPaintSubtree>>;

/// A backdrop-filter node's read region together with the blur kernel reach
/// that produced it. The reach is what bounds damage expansion: a partial
/// repaint beneath a backdrop only changes the blurred output within this
/// distance of the change, not across the whole region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackdropRegion {
    /// The `backdrop-filter` node whose read region this is.
    pub node_id: NodeId,
    pub region: DamageRect,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DamageRect {
    pub fn area(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    pub(crate) fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub(crate) fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub fn intersects(self, other: Self) -> bool {
        if self.width == 0 || self.height == 0 || other.width == 0 || other.height == 0 {
            return false;
        }
        let self_right = self.x.saturating_add(self.width);
        let self_bottom = self.y.saturating_add(self.height);
        let other_right = other.x.saturating_add(other.width);
        let other_bottom = other.y.saturating_add(other.height);
        self.x < other_right
            && self_right > other.x
            && self.y < other_bottom
            && self_bottom > other.y
    }

    pub(crate) fn union(self, other: Self) -> Self {
        if self.width == 0 || self.height == 0 {
            return other;
        }
        if other.width == 0 || other.height == 0 {
            return self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let bottom = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        Self {
            x: left,
            y: top,
            width: right.saturating_sub(left),
            height: bottom.saturating_sub(top),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayListMetrics {
    pub retained_generation: u64,
    pub entries_total: u64,
    pub entries_reused: u64,
    pub entries_rebuilt: u64,
    pub entries_removed: u64,
    pub subtree_segments_reused: u64,
    pub subtree_segments_rebuilt: u64,
    pub subtree_commands_rebuilt: u64,
    pub changed_layout_count: u64,
    pub changed_paint_count: u64,
    pub effect_overflow_count: u64,
    pub fallback_promotion_count: u64,
    pub full_fallback_count: u64,
    pub broad_dirty_fallback_count: u64,
    pub damage_rect: DamageRect,
    pub damage_rect_count: u64,
    pub damage_area: u64,
    pub surface_area: u64,
    pub full_surface_damage: bool,
    pub partial_present_supported: bool,
    pub skipped_paint_pixels: u64,
    pub omitted_subtrees: u64,
    pub omitted_nodes: u64,
    pub omitted_commands: u64,
    pub preclipped_descendants: u64,
    pub repaint_policy: DisplayListRepaintPolicy,
    pub filtered_span_count: u64,
    pub filtered_command_count: u64,
    pub filtered_commands_skipped: u64,
    pub filtered_fallback_count: u64,
    pub batch_count: u64,
    pub batched_primitives: u64,
    pub barrier_count: u64,
    pub barriers: DisplayBatchBarrierCounts,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DisplayListRepaintPolicy {
    MinimalDamage,
    BoundingRect,
    #[default]
    FullSurface,
}

impl DisplayListRepaintPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MinimalDamage => "minimal_damage",
            Self::BoundingRect => "bounding_rect",
            Self::FullSurface => "full_surface",
        }
    }
}

/// The immutable inputs, topology, geometry, effects, replay coverage, and
/// damage decisions that describe one retained frame.
///
/// A frame plan is the hand-off between retained-tree construction and the
/// painter/presentation seams. Consumers must use the plan snapshot rather
/// than reconstructing any of these decisions from a partially filtered
/// command stream.
#[derive(Debug, Clone)]
pub struct FramePaintPlan {
    pub inputs: FramePaintInputs,
    pub topology: FramePaintTopology,
    pub effects: FramePaintEffects,
    pub replay: FramePaintReplay,
    pub damage: FramePaintDamage,
}

impl FramePaintPlan {
    /// Immutable node payloads referenced by the command topology, in first
    /// paint order. Derived on demand: no paint-path consumer reads them.
    pub fn nodes(&self) -> Vec<Arc<DisplayPaintNode>> {
        let mut seen = HashSet::new();
        self.topology
            .commands
            .iter()
            .filter(|command| seen.insert(command.node.id))
            .map(|command| Arc::clone(&command.node))
            .collect()
    }

    /// One transform record per node in [`Self::nodes`] order. A node inside
    /// scroll content records its owner in `scroll_scope`.
    pub fn transforms(&self) -> Vec<FramePaintTransform> {
        let mut seen = HashSet::new();
        let mut scroll_scope = None;
        let mut transforms = Vec::new();
        for command in self.topology.commands.iter() {
            match command.kind {
                DisplayPaintCommandKind::PushScrollContent => scroll_scope = Some(command.node.id),
                DisplayPaintCommandKind::PopScrollContent => scroll_scope = None,
                _ => {}
            }
            if !seen.insert(command.node.id) {
                continue;
            }
            transforms.push(FramePaintTransform {
                node_id: command.node.id,
                transform: command.node.transform,
                local_layout: command.node.local_layout,
                visual_bounds: command.node.layout,
                ancestor_clips: Arc::clone(&command.node.ancestor_clips),
                scroll_scope: command
                    .node
                    .in_scroll_content
                    .then_some(scroll_scope)
                    .flatten(),
            });
        }
        transforms
    }

    /// Anchored viewport and content translation shared by descendant inputs.
    pub fn scroll_scopes(&self) -> Vec<FrameScrollScope> {
        self.topology
            .commands
            .iter()
            .filter(|command| command.kind == DisplayPaintCommandKind::PushScrollContent)
            .map(|command| FrameScrollScope {
                owner: command.node.id,
                viewport: command.clip,
                translation: AffineTransform::translation(
                    -command.node.scrollbars.scroll_x,
                    -command.node.scrollbars.scroll_y,
                ),
            })
            .collect()
    }

    pub(crate) fn new(
        inputs: FramePaintInputs,
        topology: FramePaintTopology,
        effects: FramePaintEffects,
        replay: FramePaintReplay,
        damage: FramePaintDamage,
    ) -> Self {
        Self {
            inputs,
            topology,
            effects,
            replay,
            damage,
        }
    }

    pub(crate) fn empty() -> Self {
        Self::new(
            FramePaintInputs {
                resource_revision: 0,
                retained_tree_generation: None,
                root_id: None,
                surface_size: None,
                paint_origin: (0.0, 0.0),
                backdrop_blur_policy: BackdropBlurPolicy::CompositorRegion,
            },
            FramePaintTopology {
                generation: 0,
                commands: Arc::new(PaintSequence::default()),
            },
            FramePaintEffects {
                backdrop_regions: Vec::new().into(),
                blur_regions: Vec::new().into(),
                filter_layer_regions: Vec::new().into(),
                refraction_corners: Arc::default(),
                render_sources: Arc::default(),
            },
            FramePaintReplay {
                spans: Arc::new(PaintSpanSequence::default()),
                layer_scopes: Vec::new().into(),
                scroll_content: Default::default(),
            },
            FramePaintDamage {
                logical: Vec::new().into(),
                logical_bounds: DamageRect::default(),
                surface: DamageRect::default(),
                full_surface: false,
                partial_present_supported: false,
            },
        )
    }
}

#[derive(Debug, Clone)]
pub struct FramePaintInputs {
    pub resource_revision: u64,
    pub retained_tree_generation: Option<u64>,
    pub root_id: Option<NodeId>,
    pub surface_size: Option<(u32, u32)>,
    pub paint_origin: (f32, f32),
    pub backdrop_blur_policy: BackdropBlurPolicy,
}

#[derive(Debug, Clone)]
pub struct FramePaintTopology {
    pub generation: u64,
    pub commands: Arc<PaintSequence<DisplayPaintCommand>>,
}

#[derive(Debug, Clone)]
pub struct FramePaintTransform {
    pub node_id: NodeId,
    pub transform: AffineTransform,
    pub local_layout: LayoutRect,
    pub visual_bounds: LayoutRect,
    pub ancestor_clips: Arc<[AffineClip]>,
    /// When present, `transform`/bounds are in this owner's unscrolled space.
    pub scroll_scope: Option<NodeId>,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameScrollScope {
    pub owner: NodeId,
    pub viewport: DisplayListClip,
    pub translation: AffineTransform,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RefractionCorner {
    pub corner: DamageRect,
    pub lens: DamageRect,
}

#[derive(Debug, Clone, Default)]
pub struct FramePaintEffects {
    pub backdrop_regions: Arc<[BackdropRegion]>,
    pub blur_regions: Arc<[DamageRect]>,
    pub filter_layer_regions: Arc<[DamageRect]>,
    pub(crate) refraction_corners: Arc<[RefractionCorner]>,
    pub(crate) render_sources: Arc<[NamedRenderSource]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePaintReplaySpan {
    pub owner: NodeId,
    pub start: usize,
    pub end: usize,
    pub bounds: DamageRect,
    pub command_count: usize,
    pub includes_scrollbars: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FramePaintReplay {
    pub spans: Arc<PaintSpanSequence>,
    pub layer_scopes: Arc<[(usize, usize)]>,
    pub(super) scroll_content: Arc<std::sync::OnceLock<Vec<ScrollContentScope>>>,
}

/// A retained scroll owner's content: the command range between its push and
/// pop, as entries in command order with their content-space bounds. Replay
/// reads the entries to skip content outside the viewport.
#[derive(Debug, Clone)]
pub(super) struct ScrollContentScope {
    pub(super) push: usize,
    pub(super) pop: usize,
    pub(super) entries: Vec<(usize, usize, DamageRect)>,
}

#[derive(Debug, Clone)]
pub struct FramePaintDamage {
    pub logical: Arc<[DamageRect]>,
    pub logical_bounds: DamageRect,
    pub surface: DamageRect,
    pub full_surface: bool,
    pub partial_present_supported: bool,
}

impl FramePaintDamage {
    /// Convert every logical damage edge with the shared floor/ceil coverage
    /// contract. This is the authoritative device-space damage conversion.
    pub fn device_rects(&self, scale: FractionalScale) -> Arc<[DeviceRect]> {
        self.logical
            .iter()
            .copied()
            .map(|rect| scale.device_rect(rect))
            .collect::<Vec<_>>()
            .into()
    }

    /// Convert and clip the logical damage to the physical buffer. The
    /// returned rectangles are suitable for SHM clears and Wayland damage.
    pub fn device_damage_for_buffer(
        &self,
        scale: FractionalScale,
        buffer_width: u32,
        buffer_height: u32,
    ) -> Arc<[DamageRect]> {
        self.logical
            .iter()
            .copied()
            .filter_map(|rect| scale.clip_damage_rect(rect, buffer_width, buffer_height))
            .collect::<Vec<_>>()
            .into()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayBatchBarrierCounts {
    pub text: u64,
    pub icon: u64,
    pub opacity: u64,
    pub clip: u64,
    pub translucency: u64,
    pub material_change: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DisplayBatchBarrier {
    Text,
    Icon,
    Opacity,
    Clip,
    Translucency,
    MaterialChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DisplayBatchMaterial {
    pub(super) batch_signature: u64,
    pub(super) barrier: Option<DisplayBatchBarrier>,
}

impl DisplayBatchBarrier {
    pub(super) fn record(self, counts: &mut DisplayBatchBarrierCounts) {
        match self {
            Self::Text => counts.text = counts.text.saturating_add(1),
            Self::Icon => counts.icon = counts.icon.saturating_add(1),
            Self::Opacity => counts.opacity = counts.opacity.saturating_add(1),
            Self::Clip => counts.clip = counts.clip.saturating_add(1),
            Self::Translucency => counts.translucency = counts.translucency.saturating_add(1),
            Self::MaterialChange => {
                counts.material_change = counts.material_change.saturating_add(1);
            }
        }
    }
}

/// What a surface's `refract()` panes can count on behind them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct RefractionBackdrop {
    /// Panes sample the shell backdrop source.
    pub(super) source: bool,
    /// The compositor draws its own lens edges, so MESH paints no rim.
    pub(super) compositor_glass: bool,
}

#[derive(Debug)]
pub struct RetainedDisplayList {
    pub(super) generation: u64,
    /// Resource/catalog revision used to build the retained commands and
    /// entries. A resource change can alter pixels without changing the tree.
    pub(super) resource_revision: u64,
    /// Policy requested for the next command-stream build.
    pub(super) backdrop_blur_policy: BackdropBlurPolicy,
    /// Policy used by the currently retained command stream.
    pub(super) built_backdrop_blur_policy: BackdropBlurPolicy,
    /// Whether `refract()` may sample the shell backdrop source on the next
    /// build; see [`BackdropFrame::source_beneath`](crate::BackdropFrame).
    pub(super) refraction_source: RefractionBackdrop,
    /// Source access used by the currently retained command stream.
    pub(super) built_refraction_source: RefractionBackdrop,
    pub(super) retained_tree_generation: Option<u64>,
    #[cfg(debug_assertions)]
    pub(super) retained_caller_lineage: Option<u64>,
    pub(super) root_id: Option<NodeId>,
    pub(super) surface_size: Option<(u32, u32)>,
    pub(super) paint_origin: (u32, u32),
    pub(super) entries: EntryMap,
    pub(super) subtrees: SubtreeMap,
    pub(super) render_sources: Arc<[NamedRenderSource]>,
    pub(super) render_source_inputs: super::render_sources::RenderSourceInputs,
    /// Ordered material metadata retained so release metrics describe the
    /// same batch/barrier stream as debug diagnostics without retaining full
    /// display entries or keys.
    /// Retained batch-material summaries, patched on sparse frames instead of
    /// rebuilt from a full ordered walk.
    pub(super) batch_index: super::batch_index::BatchIndex,
    pub(super) sparse_paint_index: super::sparse::SparsePaintIndex,
    pub(super) next_entries_scratch: EntryMap,
    pub(super) next_subtrees_scratch: SubtreeMap,
    pub(super) dirty_ancestors_scratch: HashSet<NodeId>,
    pub(super) ancestor_path_scratch: Vec<NodeId>,
    pub(super) command_spans: Arc<PaintSpanSequence>,
    pub(super) paint_commands: Arc<PaintSequence<DisplayPaintCommand>>,
    /// In-surface read regions available to the renderer fallback.
    pub(super) backdrop_regions: Vec<BackdropRegion>,
    pub(super) refraction_corners: Arc<[RefractionCorner]>,
    /// Compositor blur regions for the blur protocol, computed from the full
    /// widget tree (not the scoped `paint_commands` selection). Deriving them
    /// from `paint_commands` would drop the blur nodes on partial retained
    /// updates, yielding an empty region set that flips the compositor to
    /// whole-surface blur.
    pub(super) blur_regions: Vec<DamageRect>,
    /// Extent of every element `filter: blur()` layer in the current list,
    /// inflated by the blur kernel reach. Damage inside one has to grow to
    /// cover it, and the layer's command range is replayed as a whole.
    pub(super) filter_layer_regions: Vec<DamageRect>,
    /// Command ranges `[start, end)` opened by an effect/compositing push and
    /// closed by its pop, in paint order. A selection that touches part of a
    /// range is widened to all of it.
    pub(super) layer_scopes: Vec<(usize, usize)>,
    pub(super) last_metrics: DisplayListMetrics,
    pub(super) last_damage_rects: Vec<DamageRect>,
    pub(super) frame_plan: Arc<FramePaintPlan>,
    pub(super) scroll_shifts: Vec<super::ScrollShift>,
    /// The `generation` the caller last painted, if confirmed.
    pub(super) painted_generation: Option<u64>,
}

impl Default for RetainedDisplayList {
    fn default() -> Self {
        Self {
            generation: 0,
            resource_revision: mesh_core_resources::resource_revision(),
            backdrop_blur_policy: BackdropBlurPolicy::CompositorRegion,
            built_backdrop_blur_policy: BackdropBlurPolicy::CompositorRegion,
            refraction_source: RefractionBackdrop::default(),
            built_refraction_source: RefractionBackdrop::default(),
            retained_tree_generation: None,
            #[cfg(debug_assertions)]
            retained_caller_lineage: None,
            root_id: None,
            surface_size: None,
            paint_origin: (0.0_f32.to_bits(), 0.0_f32.to_bits()),
            entries: EntryMap::default(),
            subtrees: SubtreeMap::default(),
            render_sources: Arc::default(),
            render_source_inputs: Default::default(),
            batch_index: super::batch_index::BatchIndex::default(),
            sparse_paint_index: super::sparse::SparsePaintIndex::default(),
            next_entries_scratch: EntryMap::default(),
            next_subtrees_scratch: SubtreeMap::default(),
            dirty_ancestors_scratch: HashSet::new(),
            ancestor_path_scratch: Vec::new(),
            command_spans: Arc::new(PaintSpanSequence::default()),
            paint_commands: Arc::new(PaintSequence::default()),
            backdrop_regions: Vec::new(),
            refraction_corners: Arc::default(),
            blur_regions: Vec::new(),
            filter_layer_regions: Vec::new(),
            layer_scopes: Vec::new(),
            last_metrics: DisplayListMetrics::default(),
            last_damage_rects: Vec::new(),
            frame_plan: Arc::new(FramePaintPlan::empty()),
            scroll_shifts: Vec::new(),
            painted_generation: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DisplayPaintCommand {
    pub node: Arc<DisplayPaintNode>,
    pub clip: DisplayListClip,
    pub kind: DisplayPaintCommandKind,
}

#[derive(Debug, Clone)]
pub struct DisplayPaintNode {
    /// Backdrop route evaluated against the parent before applying group opacity.
    pub(crate) group_backdrop: Option<DisplayPaintCommandKind>,
    pub id: NodeId,
    /// The authored module that owns this node. A mounted component can be
    /// painted inside a different root surface, so resource-backed content
    /// such as icons must resolve against the node owner rather than the
    /// surface root.
    pub module_id: Option<Arc<str>>,
    pub(crate) render_source: Option<RenderSourceKey>,
    pub(crate) render_export: bool,
    /// The cumulative transform from this node's local border-box into the
    /// surface. `layout` remains its transformed AABB for damage/culling.
    pub transform: AffineTransform,
    /// The node's untransformed local layout. Paint content uses this size
    /// while the backend applies `transform` to the whole node.
    pub local_layout: LayoutRect,
    pub layout: LayoutRect,
    /// The node's final layout size while a layout animation paints its box
    /// at a different size. Text, inputs, icons and images lay out at this
    /// size, anchored at the painted origin, so they never re-wrap mid-flight.
    pub content_size: Option<(f32, f32)>,
    /// Ancestor overflow clips in the same surface coordinate system as
    /// `transform`. Their exact affine shapes are retained alongside the
    /// conservative AABB clip used for command selection.
    pub ancestor_clips: Arc<[AffineClip]>,
    pub style: DisplayPaintStyle,
    pub content: DisplayPaintContent,
    pub scrollbars: DisplayScrollbars,
    /// Paint coordinates belong to an enclosing retained scroll scope.
    pub in_scroll_content: bool,
}

impl DisplayPaintNode {
    /// Whether `mask-image` or an active `scroll-fade` masks this node's
    /// compositing group. A scroll fade with nothing to scroll masks nothing.
    pub fn has_mask(&self) -> bool {
        self.style.mask_image.is_some()
            || (self.style.scroll_fade > 0.0
                && (self.scrollbars.max_x > f32::EPSILON || self.scrollbars.max_y > f32::EPSILON))
    }

    /// Whether this node composites itself and its descendants as one group.
    pub fn needs_compositing_group(&self) -> bool {
        self.style.opacity < 1.0
            || self.style.mix_blend_mode != BlendMode::Normal
            || self.has_mask()
    }

    /// Whether this node paints through the backend's affine matrix rather
    /// than into its axis-aligned `layout` box. Any transform beyond a pure
    /// translation qualifies, as does a rounded ancestor clip or one that is
    /// rotated or skewed: a counter-transformed child of a skewed card has a
    /// plain translation itself, but only the affine path clips it to the
    /// card's parallelogram rather than its bounding box. A `scale()`
    /// painted into `layout` snaps the box
    /// to whole device pixels and draws text at its unscaled size, so a
    /// scale transition makes text jump a pixel at a time instead of growing.
    pub fn requires_affine_paint(&self) -> bool {
        const EPSILON: f32 = 0.0001;
        self.transform.m12.abs() > EPSILON
            || self.transform.m21.abs() > EPSILON
            || (self.transform.m11 - 1.0).abs() > EPSILON
            || (self.transform.m22 - 1.0).abs() > EPSILON
            || self.ancestor_clips.iter().any(|clip| {
                clip.mask.is_some()
                    || clip.transform.m12.abs() > EPSILON
                    || clip.transform.m21.abs() > EPSILON
                    || (clip.radii != mesh_core_elements::style::Corners::zero()
                        && self.reaches_rounded_corner(clip))
            })
    }

    /// Whether this node can paint inside a corner square of a rounded,
    /// axis-aligned clip. Elsewhere the rect clip already applied to every
    /// command is exact, so the node avoids the per-node shader clip. A node
    /// that paints beyond its box (shadow, outline, filters), scrolls with its
    /// clip, or sits under a scaled clip is conservatively treated as reaching the corners.
    fn reaches_rounded_corner(&self, clip: &AffineClip) -> bool {
        const EPSILON: f32 = 0.0001;
        const MARGIN: f32 = 2.0;
        let style = &self.style;
        if self.in_scroll_content
            || (clip.transform.m11 - 1.0).abs() > EPSILON
            || (clip.transform.m22 - 1.0).abs() > EPSILON
            || style.box_shadow != BoxShadow::NONE
            || !style.additional_box_shadows.is_empty()
            || style.outline.width != 0.0
            || style.filter != VisualFilter::NONE
            || style.backdrop_filter != VisualFilter::NONE
        {
            return true;
        }
        let bounds = clip.bounds();
        let (left, top) = (bounds.x, bounds.y);
        let (right, bottom) = (bounds.x + bounds.width, bounds.y + bounds.height);
        let node = self.layout;
        let (node_right, node_bottom) = (node.x + node.width, node.y + node.height);
        let corners = [
            (left, top, clip.radii.top_left, 1.0, 1.0),
            (right, top, clip.radii.top_right, -1.0, 1.0),
            (right, bottom, clip.radii.bottom_right, -1.0, -1.0),
            (left, bottom, clip.radii.bottom_left, 1.0, -1.0),
        ];
        corners.into_iter().any(|(cx, cy, radius, dx, dy)| {
            if radius <= 0.0 {
                return false;
            }
            let reach = radius + MARGIN;
            let (x0, x1) = if dx > 0.0 {
                (cx, cx + reach)
            } else {
                (cx - reach, cx)
            };
            let (y0, y1) = if dy > 0.0 {
                (cy, cy + reach)
            } else {
                (cy - reach, cy)
            };
            node.x < x1 && node_right > x0 && node.y < y1 && node_bottom > y0
        })
    }

    /// Dimensions used by content layout: the final layout size while a
    /// layout animation resizes the box. Translated nodes already have their
    /// dimensions in `layout`; affine-painted nodes must measure text and
    /// controls in their untransformed local box before the backend applies
    /// the matrix.
    pub fn paint_width(&self) -> f32 {
        if let Some((width, _)) = self.content_size {
            return width;
        }
        if self.requires_affine_paint() {
            self.local_layout.width
        } else {
            self.layout.width
        }
    }

    pub fn paint_height(&self) -> f32 {
        if let Some((_, height)) = self.content_size {
            return height;
        }
        if self.requires_affine_paint() {
            self.local_layout.height
        } else {
            self.layout.height
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayPaintStyle {
    pub ui_scale: f32,
    pub paint_parts:
        Arc<std::collections::BTreeMap<String, mesh_core_elements::style::ComputedStyle>>,
    pub resource_revision: u64,
    pub background_color: Color,
    pub background_paint: BackgroundPaint,
    pub background_size: mesh_core_elements::style::BackgroundSize,
    pub background_repeat: mesh_core_elements::style::BackgroundRepeat,
    pub background_image_alpha: u8,
    pub border_color: mesh_core_elements::style::BorderColors,
    pub border_width: Edges,
    pub border_style: mesh_core_elements::BorderStyle,
    pub border_radius: Corners,
    pub corner_shape: CornerShapes,
    pub object_fit: mesh_core_elements::ObjectFit,
    pub color: Color,
    pub padding: Edges,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub font_family: Arc<str>,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_style: FontStyle,
    pub letter_spacing: f32,
    pub line_height: f32,
    pub text_align: TextAlign,
    pub text_overflow: TextOverflow,
    pub line_clamp: Option<u32>,
    pub text_direction: TextDirection,
    pub white_space: WhiteSpace,
    pub language: Arc<str>,
    pub shaping_features: Arc<str>,
    pub opacity: f32,
    pub box_shadow: BoxShadow,
    pub additional_box_shadows: Vec<BoxShadow>,
    /// The node's `text-shadow` layers when it paints text; empty otherwise.
    pub text_shadows: Arc<[TextShadow]>,
    pub outline: Outline,
    pub filter: VisualFilter,
    pub material: Option<DisplayMaterial>,
    pub backdrop_filter: VisualFilter,
    pub mix_blend_mode: BlendMode,
    pub mask_image: Option<Arc<MaskImage>>,
    pub scroll_fade: f32,
    pub icon_fill: Option<f32>,
    pub icon_weight: Option<f32>,
    pub icon_grade: Option<f32>,
    pub icon_optical_size: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayMaterial {
    pub source: Arc<str>,
    pub time: f32,
    pub values: [f32; 4],
    pub(crate) input_source: Option<RenderSourceKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RenderSourceKey {
    pub(crate) scope: Arc<str>,
    pub(crate) name: Arc<str>,
}

#[derive(Debug, Clone)]
pub(crate) enum NamedRenderSource {
    Capture {
        node: Arc<DisplayPaintNode>,
        commands: Arc<PaintSequence<DisplayPaintCommand>>,
        viewport: Option<DisplayListClip>,
    },
    Alias {
        key: RenderSourceKey,
        exported: RenderSourceKey,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum DisplayPaintContent {
    None,
    Text(DisplayTextPaint),
    Input(DisplayInputPaint),
    Icon(DisplayIconPaint),
    Checkmark(DisplayCheckmarkPaint),
    /// A vector `<shape>`, filled with the background colour and stroked with
    /// the border colour; its box paints nothing of its own.
    Shape {
        geometry: Option<mesh_core_elements::ShapeGeometry>,
        clip_children: bool,
    },
}

impl DisplayPaintContent {
    pub(super) fn geometry_changes_child_clip(&self, previous: Option<&Self>) -> bool {
        match (self, previous) {
            (
                Self::Shape { clip_children: true, .. },
                _,
            ) | (
                _,
                Some(Self::Shape { clip_children: true, .. }),
            ) => previous != Some(self),
            _ => false,
        }
    }
}

/// The selected-state glyph for a `checkbox`/`radio` element, painted as a
/// vector path. Only emitted when the control is checked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayCheckmarkPaint {
    pub kind: CheckmarkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckmarkKind {
    /// A check (tick) glyph — used by `checkbox`.
    Check,
    /// A filled dot — used by `radio`.
    Dot,
}

#[derive(Debug, Clone)]
pub struct DisplayTextPaint {
    pub text: Arc<str>,
    pub selection: Option<DisplayTextSelectionPaint>,
    pub path: Option<mesh_core_elements::ShapePath>,
}

impl PartialEq for DisplayTextPaint {
    fn eq(&self, other: &Self) -> bool {
        shared_str_eq(&self.text, &other.text)
            && self.selection == other.selection
            && self.path == other.path
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayTextSelectionPaint {
    pub background: Color,
    pub foreground: Color,
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub focus_x: f32,
    pub focus_y: f32,
    pub text_x: f32,
    pub text_y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayInputPreedit {
    pub start: usize,
    pub end: usize,
    pub cursor_begin: usize,
    pub cursor_end: usize,
}

#[derive(Debug, Clone)]
pub struct DisplayInputPaint {
    pub value: Arc<str>,
    pub placeholder: Arc<str>,
    pub mask_text: bool,
    pub focused: bool,
    pub preedit: Option<DisplayInputPreedit>,
    pub cursor: Option<usize>,
    pub selection: Option<(usize, usize)>,
}

impl PartialEq for DisplayInputPaint {
    fn eq(&self, other: &Self) -> bool {
        shared_str_eq(&self.value, &other.value)
            && shared_str_eq(&self.placeholder, &other.placeholder)
            && self.mask_text == other.mask_text
            && self.focused == other.focused
            && self.preedit == other.preedit
            && self.cursor == other.cursor
            && self.selection == other.selection
    }
}

#[derive(Debug, Clone)]
pub struct DisplayIconPaint {
    pub src: Option<Arc<str>>,
    pub name: Option<Arc<str>>,
    pub size: Option<u32>,
    /// Paint the file's own colours instead of tinting it with `color`
    /// (`<image>` and non-symbolic file icons; spec 05 §6 `multicolor`).
    pub multicolor: bool,
}

impl PartialEq for DisplayIconPaint {
    fn eq(&self, other: &Self) -> bool {
        optional_shared_str_eq(&self.src, &other.src)
            && optional_shared_str_eq(&self.name, &other.name)
            && self.size == other.size
            && self.multicolor == other.multicolor
    }
}

pub(super) fn shared_str_eq(left: &Arc<str>, right: &Arc<str>) -> bool {
    Arc::ptr_eq(left, right) || left.as_ref() == right.as_ref()
}

pub(super) fn optional_shared_str_eq(left: &Option<Arc<str>>, right: &Option<Arc<str>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => shared_str_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DisplayScrollbars {
    pub max_x: f32,
    pub max_y: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub content_width: f32,
    pub content_height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPaintCommandKind {
    Node,
    Scrollbars,
    /// Clip to the viewport, then translate unchanged content commands.
    PushScrollContent,
    PopScrollContent,
    /// Opens an isolated compositing group for a node and its descendants.
    /// The node's opacity and blend mode are applied when the group is
    /// composited, rather than being threaded through individual primitives.
    PushCompositingLayer,
    /// Composites the open node group onto its parent.
    PopCompositingLayer,
    /// Opens an offscreen layer that every following command paints into,
    /// until the matching [`DisplayPaintCommandKind::PopFilterLayer`]. Carries
    /// the blurred node, whose `style.filter` is the filter to apply, and a
    /// `clip` already inflated to the subtree's blurred extent.
    PushFilterLayer,
    /// Composites the open filter layer onto its parent.
    PopFilterLayer,
    /// Exports desktop blur to the compositor and filters earlier in-surface
    /// content when it intersects the read region.
    ApplyBackdropFilterCompositor,
    /// Applies local blur and lens displacement to pixels already painted into the
    /// renderer's surface buffer.
    ApplyBackdropFilterInSurface,
    /// Records an explicit rejected backdrop request. The node is painted
    /// without blur and the renderer emits a diagnostic at the lowering seam.
    ApplyBackdropFilterRejected,
    /// Paints the shell backdrop source beneath the node, blurred and
    /// refracted (`backdrop-filter: refract()`). Always client-side: the
    /// compositor can only blur, never displace, what is behind a surface.
    /// Lowered only where the source is what lies beneath the surface.
    ApplyBackdropRefraction,
    /// Paints a glass rim highlight and grain without sampling a source.
    /// Blur follows the selected backdrop-blur policy (04 §11).
    ApplyBackdropRim,
}

impl DisplayPaintCommandKind {
    /// Whether this command draws content rather than managing layer scope.
    pub fn draws_content(self) -> bool {
        matches!(self, Self::Node | Self::Scrollbars)
    }

    /// Whether this command opens or closes a retained layer scope.
    pub fn is_layer_scope(self) -> bool {
        matches!(
            self,
            Self::PushCompositingLayer
                | Self::PushScrollContent
                | Self::PopScrollContent
                | Self::PopCompositingLayer
                | Self::PushFilterLayer
                | Self::PopFilterLayer
        )
    }

    /// Whether this command represents a selected backdrop-blur policy.
    pub fn is_backdrop_filter(self) -> bool {
        matches!(
            self,
            Self::ApplyBackdropFilterCompositor
                | Self::ApplyBackdropFilterInSurface
                | Self::ApplyBackdropFilterRejected
                | Self::ApplyBackdropRefraction
        )
    }
}

/// Where a `backdrop-filter` request is realized for one retained display
/// list. The policy is part of command topology so changing presentation or
/// renderer support cannot reuse a command stream lowered for another mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackdropBlurPolicy {
    /// Export desktop blur to the compositor and filter local content separately.
    CompositorRegion,
    /// Read and filter pixels already painted into this surface buffer.
    InSurfaceFilter,
    /// Paint the node normally and retain an observable diagnostic.
    Rejected,
}

impl BackdropBlurPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CompositorRegion => "compositor_region",
            Self::InSurfaceFilter => "in_surface_filter",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayListClip {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl From<crate::DeviceRect> for DisplayListClip {
    fn from(rect: crate::DeviceRect) -> Self {
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

impl From<DisplayListClip> for crate::DeviceRect {
    fn from(clip: DisplayListClip) -> Self {
        Self::new(clip.x, clip.y, clip.width, clip.height)
    }
}

#[derive(Debug, Clone)]
pub struct SelectedDisplayListPaint<'a> {
    pub(super) commands: &'a PaintSequence<DisplayPaintCommand>,
    pub(super) selection: SelectedDisplayListSelection,
    pub(super) metrics: DisplayListMetrics,
    pub(super) backdrop_regions: &'a [BackdropRegion],
    pub(crate) render_sources: &'a [NamedRenderSource],
}

#[derive(Debug, Clone)]
pub(super) enum SelectedDisplayListSelection {
    All,
    None,
    Spans {
        spans: Vec<SelectedCommandSpan>,
        command_count: usize,
    },
}

pub struct SelectedDisplayListPaintIter<'a> {
    pub(super) commands: PaintSequenceCursor<'a, DisplayPaintCommand>,
    pub(super) state: SelectedDisplayListPaintIterState<'a>,
}

pub struct SelectedDisplayListPaintKindIter<'a> {
    pub(super) commands: PaintSequenceCursor<'a, DisplayPaintCommand>,
    pub(super) state: SelectedDisplayListPaintKindIterState<'a>,
}

pub(super) enum SelectedDisplayListPaintIterState<'a> {
    All(PaintSequenceIter<'a, DisplayPaintCommand>),
    None,
    Spans {
        spans: &'a [SelectedCommandSpan],
        span_index: usize,
        command_index: usize,
    },
}

pub(super) enum SelectedDisplayListPaintKindIterState<'a> {
    All(PaintSequenceIter<'a, DisplayPaintCommand>),
    None,
    Spans {
        spans: &'a [SelectedCommandSpan],
        span_index: usize,
        command_index: usize,
    },
}

impl<'a> Iterator for SelectedDisplayListPaintIter<'a> {
    type Item = &'a DisplayPaintCommand;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.state {
            SelectedDisplayListPaintIterState::All(iter) => iter.next(),
            SelectedDisplayListPaintIterState::None => None,
            SelectedDisplayListPaintIterState::Spans {
                spans,
                span_index,
                command_index,
            } => loop {
                let span = spans.get(*span_index)?;
                if *command_index >= span.end {
                    *span_index = span_index.saturating_add(1);
                    continue;
                }
                if *command_index < span.start {
                    *command_index = span.start;
                }
                let index = *command_index;
                *command_index = (*command_index).saturating_add(1);
                if let Some(command) = self.commands.get(index) {
                    return Some(command);
                }
            },
        }
    }
}

impl<'a> Iterator for SelectedDisplayListPaintKindIter<'a> {
    type Item = (&'a DisplayPaintCommand, DisplayPaintCommandKind);

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.state {
            SelectedDisplayListPaintKindIterState::All(iter) => {
                iter.next().map(|command| (command, command.kind))
            }
            SelectedDisplayListPaintKindIterState::None => None,
            SelectedDisplayListPaintKindIterState::Spans {
                spans,
                span_index,
                command_index,
            } => loop {
                let span = spans.get(*span_index)?;
                if *command_index >= span.end {
                    *span_index = span_index.saturating_add(1);
                    continue;
                }
                if *command_index < span.start {
                    *command_index = span.start;
                }
                let index = *command_index;
                *command_index = (*command_index).saturating_add(1);
                if let Some(command) = self.commands.get(index) {
                    return Some((command, command.kind));
                }
            },
        }
    }
}

impl<'a> SelectedDisplayListPaint<'a> {
    /// Read regions of `backdrop-filter` nodes with painted content beneath
    /// them; see [`RetainedDisplayList::backdrop_filter_regions`].
    pub fn backdrop_regions(&self) -> &'a [BackdropRegion] {
        self.backdrop_regions
    }

    pub fn iter(&self) -> SelectedDisplayListPaintIter<'_> {
        SelectedDisplayListPaintIter {
            commands: PaintSequenceCursor::new(self.commands),
            state: match &self.selection {
                SelectedDisplayListSelection::All => {
                    SelectedDisplayListPaintIterState::All(self.commands.iter())
                }
                SelectedDisplayListSelection::None => SelectedDisplayListPaintIterState::None,
                SelectedDisplayListSelection::Spans { spans, .. } => {
                    SelectedDisplayListPaintIterState::Spans {
                        spans,
                        span_index: 0,
                        command_index: 0,
                    }
                }
            },
        }
    }

    pub fn iter_with_kinds(&self) -> SelectedDisplayListPaintKindIter<'_> {
        SelectedDisplayListPaintKindIter {
            commands: PaintSequenceCursor::new(self.commands),
            state: match &self.selection {
                SelectedDisplayListSelection::All => {
                    SelectedDisplayListPaintKindIterState::All(self.commands.iter())
                }
                SelectedDisplayListSelection::None => SelectedDisplayListPaintKindIterState::None,
                SelectedDisplayListSelection::Spans { spans, .. } => {
                    SelectedDisplayListPaintKindIterState::Spans {
                        spans,
                        span_index: 0,
                        command_index: 0,
                    }
                }
            },
        }
    }

    pub fn len(&self) -> usize {
        match &self.selection {
            SelectedDisplayListSelection::All => self.commands.len(),
            SelectedDisplayListSelection::None => 0,
            SelectedDisplayListSelection::Spans { command_count, .. } => *command_count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn metrics(&self) -> DisplayListMetrics {
        self.metrics
    }
}

use std::collections::{HashMap, HashSet};
use std::hash::Hasher;
use std::sync::Arc;

use mesh_core_elements::style::{BlendMode, Position};
use mesh_core_elements::{
    AffineClipStack, AffineTransform, BoxShadow, InteractionTarget, LayoutRect, NodeId, TextShadow,
    WidgetNode, node_clips_children,
    paint_child_transform, node_eligibility, paint_node_transform, root_transform,
};

use super::paint_node::*;
use super::scroll::{CONTENT_CLIP, can_retain_scroll_content};
use super::signature::*;
use super::subtree::*;
use super::types::*;
use crate::FractionalScale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DisplayListEntry {
    pub(super) bounds: DamageRect,
    pub(super) signature: u64,
    pub(super) batch_signature: u64,
    pub(super) barrier: Option<DisplayBatchBarrier>,
}

pub(super) struct DisplaySignatureHasher(u64);

impl Default for DisplaySignatureHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for DisplaySignatureHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_mix(u64::from(value));
    }
    fn write_u16(&mut self, value: u16) {
        self.write_mix(u64::from(value));
    }
    fn write_u32(&mut self, value: u32) {
        self.write_mix(u64::from(value));
    }
    fn write_u64(&mut self, value: u64) {
        self.write_mix(value);
    }
    fn write_u128(&mut self, value: u128) {
        self.write_mix(value as u64);
        self.write_mix((value >> 64) as u64);
    }
    fn write_usize(&mut self, value: usize) {
        self.write_mix(value as u64);
    }
    fn write_i8(&mut self, value: i8) {
        self.write_mix(value as u8 as u64);
    }
    fn write_i16(&mut self, value: i16) {
        self.write_mix(value as u16 as u64);
    }
    fn write_i32(&mut self, value: i32) {
        self.write_mix(value as u32 as u64);
    }
    fn write_i64(&mut self, value: i64) {
        self.write_mix(value as u64);
    }
    fn write_i128(&mut self, value: i128) {
        self.write_u128(value as u128);
    }
    fn write_isize(&mut self, value: isize) {
        self.write_mix(value as usize as u64);
    }
}

impl DisplaySignatureHasher {
    #[inline]
    pub(super) fn write_mix(&mut self, value: u64) {
        self.0 ^= value;
        self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        self.0 ^= self.0 >> 32;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct PruningMetrics {
    pub(super) omitted_subtrees: u64,
    pub(super) omitted_nodes: u64,
    pub(super) omitted_commands: u64,
    pub(super) preclipped_descendants: u64,
}

impl PruningMetrics {
    pub(super) fn record_omitted_subtree(&mut self, counts: PrunedSubtreeCounts, preclipped: bool) {
        if counts.nodes == 0 && counts.commands == 0 {
            return;
        }
        self.omitted_subtrees = self.omitted_subtrees.saturating_add(1);
        self.omitted_nodes = self.omitted_nodes.saturating_add(counts.nodes);
        self.omitted_commands = self.omitted_commands.saturating_add(counts.commands);
        if preclipped {
            self.preclipped_descendants = self.preclipped_descendants.saturating_add(counts.nodes);
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct PrunedSubtreeCounts {
    pub(super) nodes: u64,
    pub(super) commands: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FloatBounds {
    pub(super) left: f32,
    pub(super) top: f32,
    pub(super) right: f32,
    pub(super) bottom: f32,
}

impl FloatBounds {
    pub(super) fn intersects_clip(self, clip: DisplayListClip) -> bool {
        let clip_left = clip.x as f32;
        let clip_top = clip.y as f32;
        let clip_right = clip.x.saturating_add(clip.width) as f32;
        let clip_bottom = clip.y.saturating_add(clip.height) as f32;
        clip.width > 0
            && clip.height > 0
            && self.right > clip_left
            && self.bottom > clip_top
            && self.left < clip_right
            && self.top < clip_bottom
    }

    fn intersection(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    fn contains(self, other: Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

#[cfg(test)]
pub(super) fn collect_display_entries(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    batch_entries: Option<&mut Vec<DisplayBatchMaterial>>,
    selected_node_ids: Option<&HashSet<NodeId>>,
    next: &mut HashMap<DisplayListKey, DisplayListEntry>,
) {
    collect_display_entries_with_fingerprints(
        node,
        offset_x,
        offset_y,
        batch_entries,
        selected_node_ids,
        next,
        None,
    );
}

pub(super) fn collect_display_entries_with_fingerprints(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    batch_entries: Option<&mut Vec<DisplayBatchMaterial>>,
    selected_node_ids: Option<&HashSet<NodeId>>,
    next: &mut HashMap<DisplayListKey, DisplayListEntry>,
    fingerprints: Option<&super::RetainedFingerprintLookup<'_>>,
) {
    collect_display_entries_with_transform(
        node,
        root_transform(offset_x, offset_y),
        batch_entries,
        selected_node_ids,
        next,
        fingerprints,
        None,
    );
}

/// Emit one node's primitive slots. `selected` decides whether the node's
/// entries reach `next`; `batch_entries`, when present, always receives the
/// node's materials so the ordered stream stays complete for batch metrics.
pub(super) fn collect_node_entries(
    node: &WidgetNode,
    world_transform: AffineTransform,
    mut batch_entries: Option<&mut Vec<DisplayBatchMaterial>>,
    selected: bool,
    next: &mut HashMap<DisplayListKey, DisplayListEntry>,
    fingerprints: Option<&super::RetainedFingerprintLookup<'_>>,
) {
    let Some(bounds) = damage_rect_for_node_with_transform(node, world_transform) else {
        return;
    };
    let retained = fingerprints
        .and_then(|lookup| lookup(node.id))
        .filter(|fingerprint| {
            fingerprint.paint.resource_revision == mesh_core_resources::resource_revision()
        });
    let fresh = (selected && retained.is_none())
        .then(|| crate::paint_input::PaintInput::for_node(node, None));
    let paint = retained
        .map(|fingerprint| &fingerprint.paint)
        .or(fresh.as_ref());
    for_each_primitive_slot(node, |slot| {
        // Batch metrics need the full ordered material stream. A caller
        // that does not request metrics may still skip unselected nodes.
        if !selected && batch_entries.is_none() {
            return;
        }
        let key = DisplayListKey {
            node_id: node.id,
            slot,
        };
        let barrier = batch_barrier(node, slot);
        let batch_signature = barrier.map_or_else(|| batch_signature(node, slot), |_| 0);
        if let Some(entries) = batch_entries.as_deref_mut() {
            entries.push(DisplayBatchMaterial {
                batch_signature,
                barrier,
            });
        }
        if !selected {
            return;
        }
        next.insert(
            key,
            DisplayListEntry {
                bounds,
                signature: primitive_signature_for_paint(paint.expect("selected node paint"), slot)
                    ^ geometry_salt(node, world_transform)
                    ^ content_size_salt(node)
                    ^ scrollbar_salt(node),
                batch_signature,
                barrier,
            },
        );
    });
}

/// Different boxes can share one pixel-aligned bounding box: a card tilted to
/// the left and to the right, or a slanted edge moved by a fraction.
fn geometry_salt(node: &WidgetNode, world: AffineTransform) -> u64 {
    let painted = node.paint_layout();
    let mut hasher = DisplaySignatureHasher::default();
    for value in [
        world.m11, world.m12, world.m21, world.m22, world.tx, world.ty,
        painted.width, painted.height,
    ] {
        hasher.write_u32(value.to_bits());
    }
    hasher.finish()
}

/// Content lays out at the final size while an animated box paints at
/// another one; a final-size change alone must still damage the content.
fn content_size_salt(node: &WidgetNode) -> u64 {
    match node.paint_geometry {
        Some(painted)
            if painted.width != node.layout.width || painted.height != node.layout.height =>
        {
            let mut hasher = DisplaySignatureHasher::default();
            hasher.write_u32(node.layout.width.to_bits());
            hasher.write_u32(node.layout.height.to_bits());
            hasher.finish() | 1
        }
        _ => 0,
    }
}

/// Scroll metrics place a scroll owner's scrollbar thumb but are absent from
/// its paint input. An owner without a retained scroll scope (transformed,
/// inside scroll content, or with content that cannot be retained) gets no
/// viewport damage when it scrolls, so its entry must change for the old
/// thumb to be repainted.
fn scrollbar_salt(node: &WidgetNode) -> u64 {
    let style = &node.computed_style;
    let scroll = node.resolved_scroll_metrics();
    let shows = style.overflow_y.always_shows_scrollbar()
        || style.overflow_x.always_shows_scrollbar()
        || (style.overflow_y.shows_scrollbar_when_overflowing() && scroll.max_y > f32::EPSILON)
        || (style.overflow_x.shows_scrollbar_when_overflowing() && scroll.max_x > f32::EPSILON);
    if !shows {
        return 0;
    }
    let mut hasher = DisplaySignatureHasher::default();
    for value in [
        scroll.x,
        scroll.y,
        scroll.max_x,
        scroll.max_y,
        scroll.content_width,
        scroll.content_height,
    ] {
        hasher.write_u32(value.to_bits());
    }
    hasher.finish() | 2
}

fn collect_display_entries_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    mut batch_entries: Option<&mut Vec<DisplayBatchMaterial>>,
    selected_node_ids: Option<&HashSet<NodeId>>,
    next: &mut HashMap<DisplayListKey, DisplayListEntry>,
    fingerprints: Option<&super::RetainedFingerprintLookup<'_>>,
    scroll_viewport: Option<DamageRect>,
) {
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::DisplayEntries);
    if node_is_explicitly_hidden(node) {
        return;
    }

    let world_transform = paint_node_transform(parent_transform, node);

    let selected = selected_node_ids.is_none_or(|node_ids| node_ids.contains(&node.id));
    collect_node_entries(
        node,
        world_transform,
        batch_entries.as_deref_mut(),
        selected,
        next,
        fingerprints,
    );
    if let Some(viewport) = scroll_viewport {
        for slot in DISPLAY_PRIMITIVE_SLOTS {
            if let Some(entry) = next.get_mut(&DisplayListKey {
                node_id: node.id,
                slot,
            }) {
                entry.bounds = viewport;
            }
        }
    }

    let scroll = node.resolved_scroll_metrics();
    let retain_content =
        scroll_viewport.is_none() && can_retain_scroll_content(node, world_transform);
    let child_transform = paint_child_transform(
        world_transform,
        node,
        if retain_content { 0.0 } else { scroll.x },
        if retain_content { 0.0 } else { scroll.y },
    );
    let viewport = scroll_viewport.or_else(|| {
        retain_content.then(|| {
            let rect = mesh_core_elements::paint_node_layout_bounds(node, world_transform);
            FractionalScale::identity()
                .device_layout_rect(rect)
                .to_nonnegative_damage_rect()
                .unwrap_or_default()
        })
    });

    for child in &node.children {
        let (child_transform, viewport) = child_paint_space(child, child_transform, viewport, None);
        collect_display_entries_with_transform(
            child,
            child_transform,
            batch_entries.as_deref_mut(),
            selected_node_ids,
            next,
            fingerprints,
            viewport,
        );
    }
}

#[cfg(test)]
pub(super) fn collect_dirty_ancestor_ids(
    root: &WidgetNode,
    dirty_node_ids: &HashSet<NodeId>,
) -> HashSet<NodeId> {
    let mut ancestors = HashSet::new();
    let mut path = Vec::new();
    collect_dirty_ancestor_ids_into(root, dirty_node_ids, &mut path, &mut ancestors);
    ancestors
}

pub(super) fn collect_dirty_ancestor_ids_into(
    root: &WidgetNode,
    dirty_node_ids: &HashSet<NodeId>,
    path: &mut Vec<NodeId>,
    ancestors: &mut HashSet<NodeId>,
) {
    if dirty_node_ids.is_empty() {
        return;
    }
    collect_dirty_ancestor_ids_inner(root, dirty_node_ids, dirty_node_ids.len(), path, ancestors);
}

pub(super) fn collect_dirty_ancestor_ids_inner(
    node: &WidgetNode,
    dirty_node_ids: &HashSet<NodeId>,
    remaining_dirty: usize,
    path: &mut Vec<NodeId>,
    ancestors: &mut HashSet<NodeId>,
) -> usize {
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::DisplayAncestors);
    if remaining_dirty == 0 {
        return 0;
    }
    let mut remaining_dirty = remaining_dirty;
    let is_dirty = dirty_node_ids.contains(&node.id);
    if is_dirty {
        for ancestor in path.iter().copied() {
            ancestors.insert(ancestor);
        }
        remaining_dirty -= 1;
        if remaining_dirty == 0 {
            return 0;
        }
    }
    path.push(node.id);
    for child in &node.children {
        remaining_dirty = collect_dirty_ancestor_ids_inner(
            child,
            dirty_node_ids,
            remaining_dirty,
            path,
            ancestors,
        );
        if remaining_dirty == 0 {
            break;
        }
    }
    path.pop();
    remaining_dirty
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_paint_subtree(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    clip: DisplayListClip,
    viewport_clip: DisplayListClip,
    force_rebuild: bool,
    allow_clean_descendant_reuse: bool,
    dirty_node_ids: &HashSet<NodeId>,
    dirty_ancestors: &HashSet<NodeId>,
    previous_subtrees: &HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    next_subtrees: &mut HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    metrics: &mut LocalReuseMetrics,
    backdrop_blur_policy: BackdropBlurPolicy,
    refraction_source: RefractionBackdrop,
    scroll_only: bool,
) -> Arc<RetainedPaintSubtree> {
    build_paint_subtree_with_transform(
        node,
        root_transform(offset_x, offset_y),
        &AffineClipStack::default(),
        clip,
        viewport_clip,
        force_rebuild,
        allow_clean_descendant_reuse,
        dirty_node_ids,
        dirty_ancestors,
        previous_subtrees,
        next_subtrees,
        metrics,
        backdrop_blur_policy,
        refraction_source,
        false,
        scroll_only,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_paint_subtree_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    ancestor_clips: &AffineClipStack,
    clip: DisplayListClip,
    viewport_clip: DisplayListClip,
    force_rebuild: bool,
    allow_clean_descendant_reuse: bool,
    dirty_node_ids: &HashSet<NodeId>,
    dirty_ancestors: &HashSet<NodeId>,
    previous_subtrees: &HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    next_subtrees: &mut HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    metrics: &mut LocalReuseMetrics,
    backdrop_blur_policy: BackdropBlurPolicy,
    refraction_source: RefractionBackdrop,
    in_scroll_content: bool,
    scroll_only: bool,
) -> Arc<RetainedPaintSubtree> {
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::DisplayBuild);
    let node_is_dirty = dirty_node_ids.contains(&node.id);
    let node_is_ancestor = dirty_ancestors.contains(&node.id);
    if !force_rebuild
        && !node_is_dirty
        && !node_is_ancestor
        && let Some(previous) = previous_subtrees.get(&node.id)
    {
        metrics.reused_segments = metrics.reused_segments.saturating_add(1);
        let reused = Arc::clone(previous);
        next_subtrees.insert(node.id, Arc::clone(&reused));
        return reused;
    }

    metrics.rebuilt_segments = metrics.rebuilt_segments.saturating_add(1);
    let generation = previous_subtrees
        .get(&node.id)
        .map_or(1, |previous| previous.generation.saturating_add(1));

    if node_is_explicitly_hidden(node) {
        let mut subtree = RetainedPaintSubtree::default();
        subtree.generation = generation;
        subtree.pruning.record_omitted_subtree(
            count_pruned_subtree_with_transform(node, parent_transform, true),
            false,
        );
        let subtree = Arc::new(subtree);
        next_subtrees.insert(node.id, Arc::clone(&subtree));
        return subtree;
    }

    let world_transform = paint_node_transform(parent_transform, node);
    let previous_paint_node = previous_subtrees
        .get(&node.id)
        .and_then(|subtree| subtree.commands.first())
        .filter(|command| command.node.id == node.id)
        .map(|command| &command.node);
    // Rebuilding a clean ancestor's command topology does not change its own
    // paint payload. Keep its identity when the inherited coordinate space agrees.
    let mut paint_node = if !force_rebuild
        && !node_is_dirty
        && let Some(previous) = previous_paint_node
        // Adding or removing the last child can move opacity between the fill and a group.
        && (node.computed_style.opacity >= 1.0
            || (!node.children.is_empty() && previous.style.opacity == node.computed_style.opacity))
        && previous.transform == world_transform
        && previous.local_layout.width == node.paint_layout().width.max(0.0)
        && previous.local_layout.height == node.paint_layout().height.max(0.0)
        && previous.ancestor_clips.len() == ancestor_clips.as_slice().len()
        && previous
            .ancestor_clips
            .iter()
            .zip(ancestor_clips.as_slice())
            .all(|(a, b)| a == b)
        && previous.in_scroll_content == in_scroll_content
        && previous.style.resource_revision == mesh_core_resources::resource_revision()
    {
        Arc::clone(previous)
    } else {
        let mut paint_node = build_paint_node_with_previous_transform_and_clips(
            node,
            world_transform,
            previous_paint_node.map(Arc::as_ref),
            ancestor_clips,
        );
        paint_node.in_scroll_content = in_scroll_content;
        Arc::new(paint_node)
    };
    let bounds = node_clip_for(&paint_node);
    let visual_bounds = visual_clip_for(&paint_node);
    let node_clip = intersect_display_clip(clip, visual_bounds);
    let paint_self = node_clip.width > 0
        && node_clip.height > 0
        && node.paint_layout().width > 0.0
        && node.paint_layout().height > 0.0;
    let child_mask_changed = paint_node.content.geometry_changes_child_clip(
        previous_paint_node.map(|previous| &previous.content),
    );

    let mut subtree = PaintSubtreeBuilder::default();
    // Opacity, blend mode and masks apply to the element as a single compositing
    // group, including all descendants and non-solid paint. `filter: blur()`
    // likewise operates on the whole subtree, so its layer is nested inside
    // the compositing group when both are present.
    let compositing_layer = paint_node.needs_compositing_group();
    let filter_layer = paint_node.style.filter.blur_radius > 0.0
        || paint_node.style.material.is_some();
    let backdrop = paint_node.style.backdrop_filter;
    let group_backdrop = if paint_self
        && compositing_layer
        && !filter_layer
        && paint_node.style.mix_blend_mode == BlendMode::Normal
        && !paint_node.has_mask()
        && (backdrop.blur_radius > 0.0 || backdrop.refraction_reach() > 0.0)
        && !(backdrop.has_refraction() && refraction_source.source)
        && backdrop_blur_policy != BackdropBlurPolicy::Rejected
        && !node.children.iter().any(subtree_reads_backdrop)
    {
        Some(backdrop_command_kind(backdrop_blur_policy, &paint_node))
    } else {
        None
    };
    if paint_node.group_backdrop != group_backdrop {
        Arc::make_mut(&mut paint_node).group_backdrop = group_backdrop;
    }
    if compositing_layer {
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(&paint_node),
            clip: intersect_display_clip(clip, visual_bounds),
            kind: DisplayPaintCommandKind::PushCompositingLayer,
        });
        metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
    }
    if filter_layer {
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(&paint_node),
            clip: intersect_display_clip(clip, visual_bounds),
            kind: DisplayPaintCommandKind::PushFilterLayer,
        });
        metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
    }
    if paint_self {
        let backdrop = paint_node.style.backdrop_filter;
        // Refraction samples the shell backdrop source only where that source is
        // what lies beneath the surface. Elsewhere its blur takes the ordinary
        // backdrop route so the compositor blurs the real backdrop (04 §11).
        let samples_source = backdrop.has_refraction() && refraction_source.source;
        if samples_source {
            subtree.push_command(DisplayPaintCommand {
                node: Arc::clone(&paint_node),
                clip: node_clip,
                kind: DisplayPaintCommandKind::ApplyBackdropRefraction,
            });
            metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
        } else if backdrop.blur_radius > 0.0 || backdrop.refraction_reach() > 0.0 {
            let kind = backdrop_command_kind(backdrop_blur_policy, &paint_node);
            subtree.push_command(DisplayPaintCommand {
                node: Arc::clone(&paint_node),
                clip: node_clip,
                kind,
            });
            metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
        }
        if !samples_source
            && (backdrop.grain > 0.0
                || (!refraction_source.compositor_glass
                    && backdrop.has_refraction()
                    && backdrop.refract_edge > 0.0))
        {
            subtree.push_command(DisplayPaintCommand {
                node: Arc::clone(&paint_node),
                clip: node_clip,
                kind: DisplayPaintCommandKind::ApplyBackdropRim,
            });
            metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
        }
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(&paint_node),
            clip: node_clip,
            kind: DisplayPaintCommandKind::Node,
        });
        metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
    } else {
        subtree
            .pruning
            .record_omitted_subtree(count_pruned_node(node), true);
    }

    let scroll = node.resolved_scroll_metrics();
    let scroll_x = scroll.x;
    let scroll_y = scroll.y;
    let retain_content = paint_self
        && !in_scroll_content
        && if scroll_only {
            previous_subtrees
                .get(&node.id)
                .is_some_and(|subtree| subtree.scroll_viewport.is_some())
        } else {
            can_retain_scroll_content(node, world_transform)
        };
    let child_transform = paint_child_transform(
        world_transform,
        node,
        if retain_content { 0.0 } else { scroll_x },
        if retain_content { 0.0 } else { scroll_y },
    );
    let clips_contents = node_clips_children(node);
    let child_clip = if retain_content {
        CONTENT_CLIP
    } else if clips_contents {
        intersect_display_clip(clip, bounds)
    } else {
        clip
    };
    let child_ancestor_clips = if retain_content {
        AffineClipStack::default()
    } else if clips_contents {
        ancestor_clips.push(mesh_core_elements::paint_node_clip(node, world_transform))
    } else {
        ancestor_clips.clone()
    };
    let child_order = compute_child_order(node);
    let scroll_viewport_clip = intersect_display_clip(clip, bounds);
    let scope_node = retain_content.then(|| {
        let mut scope_node = (*paint_node).clone();
        scope_node.ancestor_clips = ancestor_clips
            .push(mesh_core_elements::paint_node_clip(node, world_transform))
            .as_slice()
            .into();
        Arc::new(scope_node)
    });
    if retain_content {
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(scope_node.as_ref().unwrap()),
            clip: scroll_viewport_clip,
            kind: DisplayPaintCommandKind::PushScrollContent,
        });
        metrics.rebuilt_commands += 1;
    }
    let viewport_clips = AffineClipStack::default();
    for_children_in_order(node, child_order.as_deref(), |child| {
        let (child_parent_transform, (child_clip, child_clips)) = child_paint_space(
            child,
            child_transform,
            (child_clip, &child_ancestor_clips),
            (viewport_clip, &viewport_clips),
        );
        append_child_paint_subtree(
            &mut subtree,
            child,
            child_parent_transform,
            child_clips,
            child_clip,
            viewport_clip,
            force_rebuild
                || child_mask_changed
                || previous_subtrees
                    .get(&node.id)
                    .is_some_and(|previous| previous.scroll_viewport.is_some() != retain_content)
                || (node_is_dirty && !allow_clean_descendant_reuse),
            allow_clean_descendant_reuse,
            dirty_node_ids,
            dirty_ancestors,
            previous_subtrees,
            next_subtrees,
            metrics,
            backdrop_blur_policy,
            refraction_source,
            in_scroll_content || retain_content,
            scroll_only,
        );
    });

    if retain_content {
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(scope_node.as_ref().unwrap()),
            clip: scroll_viewport_clip,
            kind: DisplayPaintCommandKind::PopScrollContent,
        });
        metrics.rebuilt_commands += 1;
        // Content bounds are in a different coordinate space; replay selection
        // uses the anchored viewport, never the unsigned descendant AABBs.
        let viewport = DamageRect {
            x: scroll_viewport_clip.x.max(0) as u32,
            y: scroll_viewport_clip.y.max(0) as u32,
            width: scroll_viewport_clip.width.max(0) as u32,
            height: scroll_viewport_clip.height.max(0) as u32,
        };
        subtree.bounds = command_bounds(&DisplayPaintCommand {
            node: Arc::clone(&paint_node),
            clip: node_clip,
            kind: DisplayPaintCommandKind::Node,
        })
        .union(viewport);
        subtree.child_bounds = viewport;
    }

    if paint_self && display_node_may_show_scrollbars(&paint_node) {
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(&paint_node),
            clip: node_clip,
            kind: DisplayPaintCommandKind::Scrollbars,
        });
        metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
    }
    let layer_clip = if compositing_layer || filter_layer {
        layer_clip_for_children(clip, viewport_clip, subtree.child_bounds)
    } else {
        clip
    };
    if filter_layer {
        let blur_pad = paint_node.style.filter.blur_radius * 3.0;
        subtree.grow_filter_layer_bounds(layer_clip, blur_pad);
        subtree.push_command(DisplayPaintCommand {
            node: Arc::clone(&paint_node),
            clip: node_clip,
            kind: DisplayPaintCommandKind::PopFilterLayer,
        });
        metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
    }
    if compositing_layer {
        subtree.grow_compositing_layer_bounds(layer_clip);
        subtree.push_command(DisplayPaintCommand {
            node: paint_node,
            clip: node_clip,
            kind: DisplayPaintCommandKind::PopCompositingLayer,
        });
        metrics.rebuilt_commands = metrics.rebuilt_commands.saturating_add(1);
    }
    let mut retained = subtree.into_retained(
        generation,
        compositing_layer || filter_layer || retain_content,
        node.id,
    );
    retained.clips_children = clips_contents;
    if retain_content {
        retained.scroll_viewport = Some(DamageRect {
            x: scroll_viewport_clip.x.max(0) as u32,
            y: scroll_viewport_clip.y.max(0) as u32,
            width: scroll_viewport_clip.width.max(0) as u32,
            height: scroll_viewport_clip.height.max(0) as u32,
        });
        retained.scroll_offset = (scroll_x, scroll_y);
    }
    let subtree = Arc::new(retained);
    next_subtrees.insert(node.id, Arc::clone(&subtree));
    subtree
}

fn subtree_reads_backdrop(node: &WidgetNode) -> bool {
    if node_is_explicitly_hidden(node) {
        return false;
    }
    node.computed_style.backdrop_filter.blur_radius > 0.0
        || node.computed_style.backdrop_filter.refraction_reach() > 0.0
        || node.computed_style.mix_blend_mode != BlendMode::Normal
        || node.children.iter().any(subtree_reads_backdrop)
}

fn backdrop_command_kind(
    backdrop_blur_policy: BackdropBlurPolicy,
    paint_node: &DisplayPaintNode,
) -> DisplayPaintCommandKind {
    match backdrop_blur_policy {
        BackdropBlurPolicy::CompositorRegion
            if paint_node
                .ancestor_clips
                .iter()
                .all(|clip| clip.mask.is_none()) =>
        {
            DisplayPaintCommandKind::ApplyBackdropFilterCompositor
        }
        BackdropBlurPolicy::CompositorRegion | BackdropBlurPolicy::InSurfaceFilter => {
            DisplayPaintCommandKind::ApplyBackdropFilterInSurface
        }
        BackdropBlurPolicy::Rejected => DisplayPaintCommandKind::ApplyBackdropFilterRejected,
    }
}

pub(super) fn display_node_may_show_scrollbars(node: &DisplayPaintNode) -> bool {
    node.style.overflow_y.always_shows_scrollbar()
        || node.style.overflow_x.always_shows_scrollbar()
        || (node.style.overflow_y.shows_scrollbar_when_overflowing()
            && node.scrollbars.max_y > f32::EPSILON)
        || (node.style.overflow_x.shows_scrollbar_when_overflowing()
            && node.scrollbars.max_x > f32::EPSILON)
}

pub(super) fn damage_covers_surface(damage: DamageRect, surface_size: (u32, u32)) -> bool {
    damage.x == 0
        && damage.y == 0
        && damage.width >= surface_size.0
        && damage.height >= surface_size.1
}

pub(super) fn union_damage_rects(damages: &[DamageRect]) -> Option<DamageRect> {
    let first = damages.first().copied()?;
    let mut min_x = first.x;
    let mut min_y = first.y;
    let mut max_x = first.x.saturating_add(first.width);
    let mut max_y = first.y.saturating_add(first.height);
    for damage in &damages[1..] {
        min_x = min_x.min(damage.x);
        min_y = min_y.min(damage.y);
        max_x = max_x.max(damage.x.saturating_add(damage.width));
        max_y = max_y.max(damage.y.saturating_add(damage.height));
    }
    Some(DamageRect {
        x: min_x,
        y: min_y,
        width: max_x.saturating_sub(min_x),
        height: max_y.saturating_sub(min_y),
    })
}

pub(super) fn push_sparse_damage_rect(
    rects: &mut Vec<DamageRect>,
    rect: DamageRect,
    surface: DamageRect,
) {
    const MAX_RETAINED_DAMAGE_RECTS: usize = 16;

    let Some(mut merged) = clip_rect(rect, surface) else {
        return;
    };
    let mut index = 0;
    while index < rects.len() {
        if rects[index].intersects(merged) {
            merged = rects.swap_remove(index).union(merged);
            index = 0;
        } else {
            index += 1;
        }
    }
    rects.push(merged);
    if rects.len() > MAX_RETAINED_DAMAGE_RECTS {
        let union = union_damage_rects(rects).expect("non-empty retained damage list");
        rects.clear();
        rects.push(union);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn append_child_paint_subtree(
    subtree: &mut PaintSubtreeBuilder,
    child: &WidgetNode,
    child_parent_transform: AffineTransform,
    child_ancestor_clips: &AffineClipStack,
    child_clip: DisplayListClip,
    viewport_clip: DisplayListClip,
    force_rebuild: bool,
    allow_clean_descendant_reuse: bool,
    dirty_node_ids: &HashSet<NodeId>,
    dirty_ancestors: &HashSet<NodeId>,
    previous_subtrees: &HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    next_subtrees: &mut HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    metrics: &mut LocalReuseMetrics,
    backdrop_blur_policy: BackdropBlurPolicy,
    refraction_source: RefractionBackdrop,
    in_scroll_content: bool,
    scroll_only: bool,
) {
    if should_preclip_child_subtree_with_transform(
        child,
        child_parent_transform,
        child_clip,
        viewport_clip,
    ) {
        subtree.pruning.record_omitted_subtree(
            count_pruned_subtree_with_transform(child, child_parent_transform, false),
            true,
        );
        return;
    }
    let child_subtree = build_paint_subtree_with_transform(
        child,
        child_parent_transform,
        child_ancestor_clips,
        child_clip,
        viewport_clip,
        force_rebuild,
        allow_clean_descendant_reuse,
        dirty_node_ids,
        dirty_ancestors,
        previous_subtrees,
        next_subtrees,
        metrics,
        backdrop_blur_policy,
        refraction_source,
        in_scroll_content,
        scroll_only,
    );
    subtree.append_child(child.id, &child_subtree);
    subtree.append_pruning(&child_subtree);
}

pub(super) fn for_children_in_order(
    node: &WidgetNode,
    child_order: Option<&[usize]>,
    mut visit: impl FnMut(&WidgetNode),
) {
    let Some(child_order) = child_order else {
        for child in &node.children {
            visit(child);
        }
        return;
    };

    for child_index in child_order {
        visit(&node.children[*child_index]);
    }
}

pub(super) fn compute_child_order(node: &WidgetNode) -> Option<Arc<[usize]>> {
    mesh_core_elements::paint_order_child_indices(node).map(Arc::from)
}

/// Fixed descendants in a surface begin a new viewport-relative paint space.
pub(super) fn child_paint_space<C>(
    child: &WidgetNode,
    parent_transform: AffineTransform,
    inherited_clip: C,
    viewport_clip: C,
) -> (AffineTransform, C) {
    if child.computed_style.position == Position::Fixed {
        (root_transform(0.0, 0.0), viewport_clip)
    } else {
        (parent_transform, inherited_clip)
    }
}

pub(super) fn node_is_explicitly_hidden(node: &WidgetNode) -> bool {
    !node_eligibility(node).allows(InteractionTarget::Paint)
}

#[cfg(test)]
pub(super) fn should_preclip_child_subtree(
    child: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    clip: DisplayListClip,
) -> bool {
    should_preclip_child_subtree_with_transform(
        child,
        root_transform(offset_x, offset_y),
        clip,
        clip,
    )
}

/// Whether `child`'s whole subtree misses its paint clips. Ordinary descendants
/// extend the inherited union and fixed descendants walk a new viewport union.
///
/// Called for every child at every depth of a build, so a full subtree walk
/// here made the build O(nodes × depth). The walk stops as soon as the growing
/// union reaches the clip — the union only grows, so the answer is the same —
/// and a visible child usually reaches it on its own box.
pub(super) fn should_preclip_child_subtree_with_transform(
    child: &WidgetNode,
    parent_transform: AffineTransform,
    clip: DisplayListClip,
    viewport_clip: DisplayListClip,
) -> bool {
    let mut bounds = None;
    !subtree_bounds_reach_clip(child, parent_transform, clip, viewport_clip, &mut bounds)
        && bounds.is_some()
}

/// Union `node`'s subtree visual bounds into `bounds`, returning `true` as soon
/// as the union intersects `clip`.
fn subtree_bounds_reach_clip(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    clip: DisplayListClip,
    viewport_clip: DisplayListClip,
    bounds: &mut Option<FloatBounds>,
) -> bool {
    if node_is_explicitly_hidden(node) {
        return false;
    }
    let world_transform = paint_node_transform(parent_transform, node);
    if let Some(own) = node_visual_bounds_at_with_transform(node, world_transform) {
        let union = bounds.map_or(own, |existing| existing.union(own));
        *bounds = Some(union);
        if union.intersects_clip(clip) {
            return true;
        }
    }
    let scroll = node.resolved_scroll_metrics();
    let child_transform = paint_child_transform(world_transform, node, scroll.x, scroll.y);
    node.children.iter().any(|child| {
        let mut fixed_bounds = None;
        let (transform, (child_clip, child_bounds)) = child_paint_space(
            child,
            child_transform,
            (clip, &mut *bounds),
            (viewport_clip, &mut fixed_bounds),
        );
        subtree_bounds_reach_clip(child, transform, child_clip, viewport_clip, child_bounds)
    })
}

#[cfg(test)]
pub(super) fn subtree_bounds_at(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
) -> Option<FloatBounds> {
    subtree_bounds_at_with_visit(node, offset_x, offset_y, &mut || {})
}

pub(super) fn subtree_bounds_at_with_visit(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    visit: &mut impl FnMut(),
) -> Option<FloatBounds> {
    subtree_bounds_at_with_transform(
        node,
        root_transform(offset_x, offset_y),
        None,
        visit,
        &|_| true,
    )
}

/// The same union as [`subtree_bounds_at_with_visit`], without walking a
/// child whose paint clip the union already contains: every bound beneath it
/// is intersected with that clip, so the union cannot change. Only a
/// `position: fixed` descendant leaves the clip, so `may_contain_fixed` must
/// return `true` for every node that is or contains one.
pub(super) fn subtree_bounds_skipping_covered_clips(
    node: &WidgetNode,
    visit: &mut impl FnMut(),
    may_contain_fixed: &impl Fn(&WidgetNode) -> bool,
) -> Option<FloatBounds> {
    subtree_bounds_at_with_transform(node, root_transform(0.0, 0.0), None, visit, may_contain_fixed)
}

fn subtree_bounds_at_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    ancestor_clip: Option<FloatBounds>,
    visit: &mut impl FnMut(),
    may_contain_fixed: &impl Fn(&WidgetNode) -> bool,
) -> Option<FloatBounds> {
    visit();
    if node_is_explicitly_hidden(node) {
        return None;
    }

    let world_transform = paint_node_transform(parent_transform, node);
    let mut bounds = node_visual_bounds_at_with_transform(node, world_transform)
        .map(|bounds| ancestor_clip.map_or(bounds, |clip| bounds.intersection(clip)))
        .filter(|bounds| bounds.right > bounds.left && bounds.bottom > bounds.top);
    let child_clip = if node_clips_children(node) {
        let rect = world_transform.transform_rect(LayoutRect {
            x: 0.0,
            y: 0.0,
            width: node.paint_layout().width.max(0.0),
            height: node.paint_layout().height.max(0.0),
        });
        let clip = FloatBounds {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.width,
            bottom: rect.y + rect.height,
        };
        Some(ancestor_clip.map_or(clip, |ancestor| clip.intersection(ancestor)))
    } else {
        ancestor_clip
    };
    let scroll = node.resolved_scroll_metrics();
    let child_transform = paint_child_transform(world_transform, node, scroll.x, scroll.y);
    for child in &node.children {
        let (transform, clip) = child_paint_space(child, child_transform, child_clip, None);
        if let (Some(clip), Some(bounds)) = (clip, bounds)
            && bounds.contains(clip)
            && !may_contain_fixed(child)
        {
            continue;
        }
        if let Some(child_bounds) =
            subtree_bounds_at_with_transform(child, transform, clip, visit, may_contain_fixed)
        {
            bounds = Some(match bounds {
                Some(existing) => existing.union(child_bounds),
                None => child_bounds,
            });
        }
    }
    bounds
}

pub(super) fn node_visual_bounds_at(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
) -> Option<FloatBounds> {
    node_visual_bounds_at_with_transform(
        node,
        paint_node_transform(root_transform(offset_x, offset_y), node),
    )
}

fn node_visual_bounds_at_with_transform(
    node: &WidgetNode,
    world_transform: AffineTransform,
) -> Option<FloatBounds> {
    (node.paint_layout().width > 0.0 && node.paint_layout().height > 0.0 && world_transform.inverse().is_some())
        .then(|| {
            // The same box `visual_clip_for` computes for this node's paint
            // node, without building one (it clones fonts and text content).
            let style = &node.computed_style;
            let visual = visual_layout_from_parts(
                world_transform,
                {
                    let (width, height) = painted_content_extent(node);
                    LayoutRect {
                        x: 0.0,
                        y: 0.0,
                        width,
                        height,
                    }
                },
                style.box_shadow,
                &style.additional_box_shadows,
                painted_text_shadows(node),
                style.outline.extent(),
                style.filter.blur_radius,
            );
            FloatBounds {
                left: visual.x,
                top: visual.y,
                right: visual.x + visual.width,
                bottom: visual.y + visual.height,
            }
        })
}

fn count_pruned_subtree_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    include_hidden_root: bool,
) -> PrunedSubtreeCounts {
    if node_is_explicitly_hidden(node) && !include_hidden_root {
        return PrunedSubtreeCounts::default();
    }

    let mut counts = count_pruned_node(node);
    let scroll = node.resolved_scroll_metrics();
    let world_transform = paint_node_transform(parent_transform, node);
    let child_transform = paint_child_transform(world_transform, node, scroll.x, scroll.y);
    for child in &node.children {
        let child_counts = count_pruned_subtree_with_transform(child, child_transform, false);
        counts.nodes = counts.nodes.saturating_add(child_counts.nodes);
        counts.commands = counts.commands.saturating_add(child_counts.commands);
    }
    counts
}

fn count_pruned_node(node: &WidgetNode) -> PrunedSubtreeCounts {
    if node.paint_layout().width > 0.0 && node.paint_layout().height > 0.0 {
        PrunedSubtreeCounts {
            nodes: 1,
            commands: 2,
        }
    } else {
        PrunedSubtreeCounts::default()
    }
}

pub(super) fn surface_clip(surface: DamageRect) -> DisplayListClip {
    DisplayListClip {
        x: surface.x as i32,
        y: surface.y as i32,
        width: surface.width as i32,
        height: surface.height as i32,
    }
}

pub(super) fn layer_clip_for_children(
    clip: DisplayListClip,
    viewport: DisplayListClip,
    child_bounds: DamageRect,
) -> DisplayListClip {
    // Only viewport-fixed descendants can paint beyond the group's inherited clip.
    let coverage = surface_clip(child_bounds);
    if coverage.width > 0
        && coverage.height > 0
        && intersect_display_clip(clip, coverage) != coverage
    {
        viewport
    } else {
        clip
    }
}

pub(super) fn node_clip_for(node: &DisplayPaintNode) -> DisplayListClip {
    layout_to_display_clip(node.layout)
}

pub(super) fn visual_clip_for(node: &DisplayPaintNode) -> DisplayListClip {
    let mut local_layout = node.local_layout;
    if let Some((width, height)) = node.content_size {
        local_layout.width = local_layout.width.max(width);
        local_layout.height = local_layout.height.max(height);
    }
    visual_clip_from_parts(
        node.transform,
        local_layout,
        node.style.box_shadow,
        &node.style.additional_box_shadows,
        &node.style.text_shadows,
        node.style.outline.extent(),
        node.style.filter.blur_radius,
    )
}

/// The `text-shadow` layers a widget node paints: only text draws glyphs.
pub(super) fn painted_text_shadows(node: &WidgetNode) -> &[TextShadow] {
    if node.tag == "text" {
        &node.computed_style.text_shadows
    } else {
        &[]
    }
}

fn visual_clip_from_parts(
    transform: AffineTransform,
    local_layout: LayoutRect,
    shadow: BoxShadow,
    additional_shadows: &[BoxShadow],
    text_shadows: &[TextShadow],
    outline_extent: f32,
    filter_blur_radius: f32,
) -> DisplayListClip {
    layout_to_display_clip(visual_layout_from_parts(
        transform,
        local_layout,
        shadow,
        additional_shadows,
        text_shadows,
        outline_extent,
        filter_blur_radius,
    ))
}

pub(super) fn visual_layout_from_parts(
    transform: AffineTransform,
    local_layout: LayoutRect,
    shadow: BoxShadow,
    additional_shadows: &[BoxShadow],
    text_shadows: &[TextShadow],
    outline_extent: f32,
    filter_blur_radius: f32,
) -> LayoutRect {
    let mut layout = transform.transform_rect(local_layout);
    if outline_extent > 0.0 {
        let outline_layout = transform.transform_rect(LayoutRect {
            x: -outline_extent,
            y: -outline_extent,
            width: local_layout.width + outline_extent * 2.0,
            height: local_layout.height + outline_extent * 2.0,
        });
        layout = union_layout_rect(layout, outline_layout);
    }
    for shadow in std::iter::once(&shadow).chain(additional_shadows) {
        if !shadow.is_none() && !shadow.inset {
            let pad = shadow.spread_radius + shadow.blur_radius * 3.0;
            let shadow_layout = transform.transform_rect(LayoutRect {
                x: shadow.offset_x - pad,
                y: shadow.offset_y - pad,
                width: local_layout.width + pad * 2.0,
                height: local_layout.height + pad * 2.0,
            });
            layout = union_layout_rect(layout, shadow_layout);
        }
    }
    for shadow in text_shadows.iter().filter(|shadow| shadow.paints()) {
        let pad = shadow.blur_extent();
        let shadow_layout = transform.transform_rect(LayoutRect {
            x: shadow.offset_x - pad,
            y: shadow.offset_y - pad,
            width: local_layout.width + pad * 2.0,
            height: local_layout.height + pad * 2.0,
        });
        layout = union_layout_rect(layout, shadow_layout);
    }
    // Backdrop kernels read beyond the node but only foreground filters extend its painted output.
    let filter_pad = (filter_blur_radius * 3.0).min(i32::MAX as f32);
    if filter_pad > 0.0 {
        layout.x -= filter_pad;
        layout.y -= filter_pad;
        layout.width += filter_pad * 2.0;
        layout.height += filter_pad * 2.0;
    }
    layout
}

pub(super) fn layout_to_display_clip(layout: LayoutRect) -> DisplayListClip {
    let device = FractionalScale::identity().device_layout_rect(layout);
    DisplayListClip {
        x: device.x,
        y: device.y,
        width: device.width.max(0),
        height: device.height.max(0),
    }
}

fn union_layout_rect(left: LayoutRect, right: LayoutRect) -> LayoutRect {
    let x = left.x.min(right.x);
    let y = left.y.min(right.y);
    let right_edge = (left.x + left.width).max(right.x + right.width);
    let bottom_edge = (left.y + left.height).max(right.y + right.height);
    LayoutRect {
        x,
        y,
        width: (right_edge - x).max(0.0),
        height: (bottom_edge - y).max(0.0),
    }
}

pub(super) fn command_bounds(command: &DisplayPaintCommand) -> DamageRect {
    let bounds = visual_clip_for(&command.node);
    let clip = intersect_display_clip(bounds, command.clip);
    DamageRect {
        x: clip.x.max(0) as u32,
        y: clip.y.max(0) as u32,
        width: clip.width.max(0) as u32,
        height: clip.height.max(0) as u32,
    }
}

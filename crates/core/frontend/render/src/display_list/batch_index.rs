//! Retained batch-material metadata for the ordered primitive stream.
//!
//! Batch metrics describe maximal runs of adjacent primitives that share a
//! material, which is a property of the *whole* ordered stream: a run can span
//! any number of nodes. Recomputing them the obvious way therefore costs a full
//! tree walk plus one entry per primitive slot, on every frame — including
//! frames where a handful of nodes changed colour.
//!
//! This index keeps that stream in a segment tree over `(node, slot)` leaves in
//! paint order. [`Summary::join`] merges two adjacent ranges in constant time by
//! carrying each range's leading and trailing run, so patching one leaf costs
//! `O(log n)` and the root summary is the same answer
//! [`compute_batch_metrics`](super::signature::compute_batch_metrics) computes
//! by scanning.
//!
//! Sparse changes repair the affected leaves. Any other frame has to visit
//! every node for its display entries, and that same walk records positions,
//! coordinate spaces and materials here. Its metrics come from one scan of the
//! materials; the segment tree is built by the first sparse change after it.

use std::collections::HashSet;

use mesh_core_elements::{
    AffineTransform, NodeId, WidgetNode, paint_child_transform, paint_node_transform, root_transform,
};

use super::{build::*, types::*};

/// Batch statistics for one contiguous range of the primitive stream, plus the
/// leading and trailing runs needed to merge it with its neighbours.
///
/// `prefix`/`suffix` are `(batch signature, run length)` for the run at each
/// end, or `None` when that end is a barrier. A range of `len == 0` is the join
/// identity: it stands for slots a node does not emit.
#[derive(Clone, Copy, Debug, Default)]
struct Summary {
    len: usize,
    prefix: Option<(u64, u64)>,
    suffix: Option<(u64, u64)>,
    batches: u64,
    primitives: u64,
    barriers: DisplayBatchBarrierCounts,
    barrier_count: u64,
}

impl Summary {
    fn leaf(material: Option<DisplayBatchMaterial>) -> Self {
        let Some(material) = material else {
            return Self::default();
        };
        let mut result = Self {
            len: 1,
            ..Self::default()
        };
        if let Some(reason) = material.barrier {
            reason.record(&mut result.barriers);
            result.barrier_count = 1;
        } else {
            // A lone primitive is not yet a batch; `compute_batch_metrics`
            // counts a run only once it reaches two.
            result.prefix = Some((material.batch_signature, 1));
            result.suffix = result.prefix;
        }
        result
    }

    fn join(left: Self, right: Self) -> Self {
        if left.len == 0 {
            return right;
        }
        if right.len == 0 {
            return left;
        }
        let mut joined = Self {
            len: left.len + right.len,
            prefix: left.prefix,
            suffix: right.suffix,
            batches: left.batches + right.batches,
            primitives: left.primitives + right.primitives,
            barrier_count: left.barrier_count + right.barrier_count,
            barriers: DisplayBatchBarrierCounts {
                text: left.barriers.text + right.barriers.text,
                icon: left.barriers.icon + right.barriers.icon,
                opacity: left.barriers.opacity + right.barriers.opacity,
                clip: left.barriers.clip + right.barriers.clip,
                translucency: left.barriers.translucency + right.barriers.translucency,
                material_change: left.barriers.material_change + right.barriers.material_change,
            },
        };
        // Only the seam between the two ranges is unaccounted for. A barrier on
        // either side of it resets the run, exactly as the scanning form does.
        let (Some((left_signature, left_run)), Some((right_signature, right_run))) =
            (left.suffix, right.prefix)
        else {
            return joined;
        };
        if left_signature != right_signature {
            joined.barrier_count += 1;
            joined.barriers.material_change += 1;
            return joined;
        }
        // The two runs are one run. Withdraw whichever of them was already
        // counted as a batch on its own side, then count the merged run once.
        joined.batches -= u64::from(left_run > 1) + u64::from(right_run > 1);
        joined.primitives -=
            if left_run > 1 { left_run } else { 0 } + if right_run > 1 { right_run } else { 0 };
        joined.batches += 1;
        joined.primitives += left_run + right_run;
        let merged = left_run + right_run;
        if left.prefix.is_some_and(|(_, run)| run == left.len as u64) {
            joined.prefix = Some((left_signature, merged));
        }
        if right.suffix.is_some_and(|(_, run)| run == right.len as u64) {
            joined.suffix = Some((right_signature, merged));
        }
        joined
    }
}

/// Where one node's primitive slots sit in the ordered stream, and what it
/// takes to re-collect that node's entries without walking the tree.
#[derive(Debug)]
struct NodeLocation {
    /// Child indices from the root, for direct descent to the live node.
    path: Box<[usize]>,
    /// The node's parent transform at the last rebuild. Valid only while the
    /// dirty summary reports no transform change and geometry changes satisfy
    /// [`BatchIndex::changes_are_local`].
    parent_transform: AffineTransform,
    /// Index of this node's first slot leaf.
    start: usize,
    /// Whether the node and all its ancestors were visible at the last rebuild.
    visible: bool,
    /// Whether the node itself was hidden at the last rebuild.
    hidden: bool,
    viewport: Option<DamageRect>,
    retains_content: bool,
    /// Whether the node itself allows a scroll container above it to retain
    /// its content.
    plain: bool,
    /// Whether the node itself would retain content that is all plain.
    may_retain: bool,
    /// Orders the node among its siblings.
    z_index: i32,
    border_bounds: mesh_core_elements::LayoutRect,
    /// The walk that last recorded this node.
    walk: u64,
}

/// A recorded node found again in the live tree.
struct LiveLocation<'s, 't> {
    recorded: &'s NodeLocation,
    node: &'t WidgetNode,
    parent_space: AffineTransform,
    /// Whether the node and all its ancestors are visible now.
    visible: bool,
}

/// Paint order within a node, matching `for_each_primitive_slot`. `Text` and
/// `Icon` are mutually exclusive, and `Generic` is emitted only when no other
/// slot is, so absent slots simply leave identity leaves behind.
const SLOTS: [DisplayPrimitiveSlot; 5] = DISPLAY_PRIMITIVE_SLOTS;

#[derive(Debug, Default)]
pub(super) struct BatchIndex {
    nodes: NodeMap<NodeId, NodeLocation>,
    /// The ordered stream: one item per `(node, slot)`, `None` for a slot the
    /// node does not emit.
    materials: Vec<Option<DisplayBatchMaterial>>,
    /// Implicit segment tree over `materials`; `summaries[1]` is the whole
    /// stream and the leaves start at `base`. Empty until a sparse change.
    summaries: Vec<Summary>,
    base: usize,
    metrics: DisplayListMetrics,
    walk: u64,
    root_id: Option<NodeId>,
    #[cfg(test)]
    pub(super) rebuilds: usize,
}

struct IndexWalk<'a, 'f> {
    index: &'a mut BatchIndex,
    path: Vec<usize>,
    count: usize,
    materials_changed: bool,
    entries: &'a mut EntryMap,
    fingerprints: Option<&'a super::RetainedFingerprintLookup<'f>>,
}

impl IndexWalk<'_, '_> {
    fn visit(
        &mut self,
        node: &WidgetNode,
        parent_transform: AffineTransform,
        parent_visible: bool,
        viewport: Option<DamageRect>,
    ) {
        if parent_visible {
            mesh_core_elements::frame_work::visit(
                mesh_core_elements::frame_work::Pass::DisplayEntries,
            );
        }
        let hidden = node_is_explicitly_hidden(node);
        let visible = parent_visible && !hidden;
        let world = paint_node_transform(parent_transform, node);
        let start = self.count * SLOTS.len();
        self.count += 1;

        let mut materials = [None; SLOTS.len()];
        if visible {
            let entries = &mut *self.entries;
            node_entries(node, world, viewport, self.fingerprints, |slot, entry| {
                materials[slot as usize] = Some(entry.material());
                entries.insert(
                    DisplayListKey {
                        node_id: node.id,
                        slot,
                    },
                    entry,
                );
            });
        }
        let stream = &mut self.index.materials;
        if let Some(recorded) = stream.get_mut(start..start + SLOTS.len()) {
            if *recorded != materials {
                recorded.copy_from_slice(&materials);
                self.materials_changed = true;
            }
        } else {
            stream.extend(materials);
            self.materials_changed = true;
        }

        let border_bounds = mesh_core_elements::paint_node_layout_bounds(node, world);
        let may_retain = super::scroll::may_retain_scroll_content(node, world);
        let retains_content =
            viewport.is_none() && may_retain && super::scroll::plain_content(node);
        let previous = self.index.nodes.get_mut(&node.id);
        let location = |path| NodeLocation {
            path,
            parent_transform,
            start,
            visible,
            hidden,
            viewport,
            retains_content,
            plain: hidden || super::scroll::is_plain(node),
            may_retain,
            z_index: node.computed_style.z_index,
            border_bounds,
            walk: self.index.walk,
        };
        match previous {
            Some(previous) if *previous.path == *self.path => {
                let path = std::mem::take(&mut previous.path);
                *previous = location(path);
            }
            Some(previous) => *previous = location(self.path.as_slice().into()),
            None => {
                let location = location(self.path.as_slice().into());
                self.index.nodes.insert(node.id, location);
            }
        }

        let scroll = node.resolved_scroll_metrics();
        let child_transform = paint_child_transform(
            world,
            node,
            if retains_content { 0.0 } else { scroll.x },
            if retains_content { 0.0 } else { scroll.y },
        );
        let viewport = viewport.or_else(|| {
            retains_content.then(|| {
                crate::FractionalScale::identity()
                    .device_layout_rect(border_bounds)
                    .to_nonnegative_damage_rect()
                    .unwrap_or_default()
            })
        });
        for (index, child) in node.children.iter().enumerate() {
            self.path.push(index);
            let (space, viewport) = child_paint_space(child, child_transform, viewport, None);
            self.visit(child, space, visible, viewport);
            self.path.pop();
        }
    }
}

impl BatchIndex {
    pub(super) fn node_path(&self, id: NodeId) -> Option<&[usize]> {
        self.nodes.get(&id).map(|location| location.path.as_ref())
    }

    #[cfg(test)]
    pub(super) fn retains_content(&self, id: NodeId) -> bool {
        self.nodes[&id].retains_content
    }

    /// Whether `id`, which lies in no retained content, retains its own.
    /// `None` for an unknown node or one inside retained content.
    pub(super) fn scroll_retention(&self, id: NodeId) -> Option<bool> {
        self.nodes
            .get(&id)
            .filter(|location| location.viewport.is_none())
            .map(|location| location.retains_content)
    }

    /// Whether this index still describes `root` and can be patched rather than
    /// recorded again. The caller is responsible for the dirty-summary
    /// conditions.
    pub(super) fn matches_root(&self, root: &WidgetNode) -> bool {
        self.root_id == Some(root.id) && !self.nodes.is_empty()
    }

    /// Collect the display entries of every visible node under `root` into
    /// `entries`, and record each node's position, coordinate space and
    /// materials in the same walk.
    pub(super) fn collect_entries(
        &mut self,
        root: &WidgetNode,
        offset_x: f32,
        offset_y: f32,
        fingerprints: Option<&super::RetainedFingerprintLookup<'_>>,
        entries: &mut EntryMap,
    ) {
        self.walk += 1;
        let mut walk = IndexWalk {
            index: self,
            path: Vec::new(),
            count: 0,
            materials_changed: false,
            entries,
            fingerprints,
        };
        walk.visit(root, root_transform(offset_x, offset_y), true, None);
        let (count, mut materials_changed) = (walk.count, walk.materials_changed);
        self.root_id = Some(root.id);
        if self.nodes.len() != count {
            let walk = self.walk;
            self.nodes.retain(|_, location| location.walk == walk);
        }
        if self.materials.len() > count * SLOTS.len() {
            self.materials.truncate(count * SLOTS.len());
            materials_changed = true;
        }
        if materials_changed {
            self.summaries.clear();
            self.metrics =
                super::signature::compute_batch_metrics(self.materials.iter().flatten());
            #[cfg(test)]
            {
                self.rebuilds += 1;
            }
        }
    }

    fn build_summaries(&mut self) {
        self.base = self.materials.len().max(1).next_power_of_two();
        self.summaries.resize(self.base * 2, Summary::default());
        for (index, material) in self.materials.iter().enumerate() {
            self.summaries[self.base + index] = Summary::leaf(*material);
        }
        for index in (1..self.base).rev() {
            self.summaries[index] =
                Summary::join(self.summaries[index * 2], self.summaries[index * 2 + 1]);
        }
    }

    /// Resolve `ids` through retained paths in path order, stepping through
    /// shared prefixes once. `ancestor` receives each node above a target
    /// once; `None` when an ID is unknown or a path no longer matches.
    fn live_locations<'s, 't>(
        &'s self,
        root: &'t WidgetNode,
        ids: &HashSet<NodeId>,
        mut visit: impl FnMut(),
        mut ancestor: impl FnMut(&'t WidgetNode),
    ) -> Option<Vec<LiveLocation<'s, 't>>> {
        let mut targets = ids
            .iter()
            .map(|id| self.nodes.get(id).map(|location| (location, *id)))
            .collect::<Option<Vec<_>>>()?;
        targets.sort_unstable_by(|left, right| left.0.path.cmp(&right.0.path));
        if !targets.is_empty() {
            visit();
        }
        let mut stack = vec![(
            root,
            self.nodes.get(&root.id)?.parent_transform,
            !node_is_explicitly_hidden(root),
        )];
        let mut previous: &[usize] = &[];
        let mut located = Vec::with_capacity(targets.len());
        for (location, id) in targets {
            let path = location.path.as_ref();
            let shared = previous
                .iter()
                .zip(path)
                .take_while(|(left, right)| left == right)
                .count();
            stack.truncate(shared + 1);
            for &index in &path[shared..] {
                visit();
                let &(parent, parent_space, parent_visible) = stack.last()?;
                let child = parent.children.get(index)?;
                let scroll = parent.resolved_scroll_metrics();
                let retained = self.nodes.get(&parent.id)?.retains_content;
                let content_transform = paint_child_transform(
                    paint_node_transform(parent_space, parent),
                    parent,
                    if retained { 0.0 } else { scroll.x },
                    if retained { 0.0 } else { scroll.y },
                );
                let (space, ()) = child_paint_space(child, content_transform, (), ());
                let visible = parent_visible && !node_is_explicitly_hidden(child);
                stack.push((child, space, visible));
            }
            for (node, _, _) in &stack[shared..path.len()] {
                ancestor(node);
            }
            let &(node, parent_space, visible) = stack.last()?;
            if node.id != id {
                return None;
            }
            located.push(LiveLocation {
                recorded: location,
                node,
                parent_space,
                visible,
            });
            previous = path;
        }
        Some(located)
    }

    /// Resolve dirty ancestors through retained paths. Invalid paths leave
    /// the caller on the conservative topology-discovery path.
    pub(super) fn collect_dirty_ancestors(
        &self,
        root: &WidgetNode,
        dirty: &HashSet<NodeId>,
        ancestors: &mut HashSet<NodeId>,
    ) -> bool {
        self.matches_root(root)
            && self
                .live_locations(
                    root,
                    dirty,
                    || {
                        mesh_core_elements::frame_work::visit(
                            mesh_core_elements::frame_work::Pass::DisplayAncestors,
                        )
                    },
                    |node| {
                        ancestors.insert(node.id);
                    },
                )
                .is_some()
    }

    /// Whether changes to `dirty` leave every clean node's entries and
    /// recorded coordinate space valid. No node may be hidden or shown together
    /// with clean descendants, whose entries come and go with it, and none may
    /// change whether a scroll container retains its content, which decides
    /// the bounds of every entry inside. A changed `z-index` reorders clean
    /// siblings. With `geometry_changed`, a changed
    /// node with children must also have a size-independent CSS transform, so
    /// its children's coordinate space does not depend on its box.
    pub(super) fn changes_are_local(
        &self,
        root: &WidgetNode,
        dirty: &HashSet<NodeId>,
        geometry_changed: bool,
    ) -> bool {
        self.live_locations(root, dirty, || {}, |_| {})
            .is_some_and(|located| {
                located.iter().all(|live| {
                    let (recorded, node) = (live.recorded, live.node);
                    let hidden = node_is_explicitly_hidden(node);
                    let world = paint_node_transform(live.parent_space, node);
                    (node.children.is_empty() || recorded.hidden == hidden)
                        && recorded.z_index == node.computed_style.z_index
                        && recorded.plain == (hidden || super::scroll::is_plain(node))
                        && recorded.may_retain
                            == super::scroll::may_retain_scroll_content(node, world)
                        && (!geometry_changed
                            || (!recorded.retains_content
                                || recorded.border_bounds
                                    == mesh_core_elements::paint_node_layout_bounds(node, world))
                                && (node.children.is_empty()
                                    || size_independent_transform(node.computed_style.transform)))
                })
            })
    }

    /// Re-record the coordinate spaces below every node of `dirty` after a
    /// change to nothing but transforms and paint. Returns the nodes whose
    /// entries can differ: `dirty` and all its descendants. `None` when more
    /// than `limit` nodes moved, a path no longer matches, or a scroll container
    /// retains the moved content, or may start to; the index then needs a
    /// rebuild.
    pub(super) fn move_subtrees(
        &mut self,
        root: &WidgetNode,
        dirty: &HashSet<NodeId>,
        limit: usize,
    ) -> Option<HashSet<NodeId>> {
        if !self.matches_root(root) {
            return None;
        }
        let targets = self
            .live_locations(root, dirty, || {}, |_| {})?
            .into_iter()
            .map(|live| (live.node, live.parent_space))
            .collect::<Vec<_>>();
        let mut moved = HashSet::with_capacity(targets.len());
        // Parents come first, so a target below another one is already moved.
        for (node, parent_space) in targets {
            if !moved.contains(&node.id) {
                self.move_subtree(node, parent_space, limit, &mut moved)?;
            }
        }
        Some(moved)
    }

    fn move_subtree(
        &mut self,
        node: &WidgetNode,
        parent_transform: AffineTransform,
        limit: usize,
        moved: &mut HashSet<NodeId>,
    ) -> Option<()> {
        moved.insert(node.id);
        if moved.len() > limit {
            return None;
        }
        let world = paint_node_transform(parent_transform, node);
        let location = self.nodes.get_mut(&node.id)?;
        let plain = node_is_explicitly_hidden(node) || super::scroll::is_plain(node);
        // A container above that retains nothing may do so once all it holds
        // is plain.
        if location.viewport.is_some()
            || location.retains_content
            || (plain && !location.plain)
            || location.z_index != node.computed_style.z_index
            || super::scroll::can_retain_scroll_content(node, world)
        {
            return None;
        }
        location.plain = plain;
        location.may_retain = super::scroll::may_retain_scroll_content(node, world);
        location.parent_transform = parent_transform;
        location.border_bounds = mesh_core_elements::paint_node_layout_bounds(node, world);
        let scroll = node.resolved_scroll_metrics();
        let child_transform = paint_child_transform(world, node, scroll.x, scroll.y);
        for child in &node.children {
            let (space, ()) = child_paint_space(child, child_transform, (), ());
            self.move_subtree(child, space, limit, moved)?;
        }
        Some(())
    }

    /// Re-collect display entries for `dirty` alone, descending to each node by
    /// its recorded path instead of walking the tree. Returns `false` when any
    /// node has moved, disappeared, or flipped visibility, in which case the
    /// caller must fall back to a full collection.
    #[cfg(test)]
    pub(super) fn collect_dirty_entries(
        &self,
        root: &WidgetNode,
        dirty: &HashSet<NodeId>,
        next: &mut EntryMap,
    ) -> bool {
        self.collect_dirty_entries_with_fingerprints(root, dirty, next, None)
    }

    pub(super) fn collect_dirty_entries_with_fingerprints(
        &self,
        root: &WidgetNode,
        dirty: &HashSet<NodeId>,
        next: &mut EntryMap,
        fingerprints: Option<&super::RetainedFingerprintLookup<'_>>,
    ) -> bool {
        let Some(located) = self.live_locations(root, dirty, || {}, |_| {}) else {
            return false;
        };
        for live in located {
            let LiveLocation {
                recorded: location,
                node,
                parent_space,
                visible,
            } = live;
            if location.visible != visible {
                return false;
            }
            // Nothing below a hidden node has entries. A promoted popup's
            // content is hidden like this on its parent surface.
            if visible {
                let world = paint_node_transform(parent_space, node);
                node_entries(node, world, location.viewport, fingerprints, |slot, entry| {
                    next.insert(
                        DisplayListKey {
                            node_id: node.id,
                            slot,
                        },
                        entry,
                    );
                });
            }
        }
        true
    }

    /// Re-summarize the slots of every node in `dirty` from the reconciled
    /// entry map, then repair the path to the root. Returns `false` when a
    /// node is unknown to the index.
    pub(super) fn patch(
        &mut self,
        dirty: &HashSet<NodeId>,
        entries: &EntryMap,
    ) -> bool {
        if self.summaries.is_empty() {
            self.build_summaries();
        }
        for node_id in dirty {
            let Some(start) = self.nodes.get(node_id).map(|location| location.start) else {
                return false;
            };
            for (offset, slot) in SLOTS.iter().enumerate() {
                let material = entries
                    .get(&DisplayListKey {
                        node_id: *node_id,
                        slot: *slot,
                    })
                    .map(DisplayListEntry::material);
                self.materials[start + offset] = material;
                let mut index = self.base + start + offset;
                self.summaries[index] = Summary::leaf(material);
                index /= 2;
                while index > 0 {
                    self.summaries[index] =
                        Summary::join(self.summaries[index * 2], self.summaries[index * 2 + 1]);
                    index /= 2;
                }
            }
        }
        let summary = self.summaries[1];
        self.metrics = DisplayListMetrics {
            batch_count: summary.batches,
            batched_primitives: summary.primitives,
            barrier_count: summary.barrier_count,
            barriers: summary.barriers,
            ..Default::default()
        };
        true
    }

    pub(super) fn metrics(&self) -> DisplayListMetrics {
        self.metrics
    }
}

/// Scale, rotation and skew pivot on the node's box; translation alone does not.
pub(super) fn size_independent_transform(transform: mesh_core_elements::Transform2D) -> bool {
    transform.is_translation_only()
}

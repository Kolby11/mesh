use smallvec::SmallVec;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mesh_core_elements::{NodeId, WidgetNode};

use crate::RenderObjectDirtySummary;
#[cfg(debug_assertions)]
use crate::render_object::caller_lineage_fingerprint;

mod batch_index;
mod blur;
mod build;
mod coverage;
mod paint_node;
pub(crate) use paint_node::indicator_mark;
mod render_sources;
mod scroll;
mod scroll_shift;
mod sequence;
mod signature;
mod sparse;
pub use sequence::PaintSequence;
mod spans;
pub use spans::PaintSpanSequence;
mod subtree;
mod types;

pub use blur::{
    backdrop_blur_regions, backdrop_blur_regions_from_tree, backdrop_read_extent,
    backdrop_source_covers,
};
pub use scroll_shift::ScrollShift;
pub use types::*;

use blur::*;
use build::*;
use signature::*;
use spans::*;
use subtree::*;

/// Lookup into the caller's authoritative retained diff for this generation.
pub type RetainedFingerprintLookup<'a> =
    dyn Fn(NodeId) -> Option<&'a crate::RenderObjectFingerprint> + 'a;

impl RetainedDisplayList {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Select how `backdrop-filter` commands are lowered on the next update.
    /// A policy change is a command-topology change even when the widget tree
    /// and retained render-object generation are unchanged.
    pub fn set_backdrop_blur_policy(&mut self, policy: BackdropBlurPolicy) {
        self.backdrop_blur_policy = policy;
    }

    pub fn backdrop_blur_policy(&self) -> BackdropBlurPolicy {
        self.backdrop_blur_policy
    }

    /// Select whether `backdrop-filter: refract()` samples the shell backdrop
    /// source on the next update. Without the source, a refracting element's
    /// blur follows the backdrop-blur policy and only its rim is painted.
    /// A change is a command-topology change, like a policy change.
    pub fn set_refraction_source(&mut self, source_beneath: bool) {
        self.refraction_source.source = source_beneath;
    }

    /// Select whether the compositor draws glass edges behind this surface,
    /// which leaves MESH's rim unpainted. A change is a command-topology change.
    pub fn set_compositor_glass(&mut self, compositor_glass: bool) {
        self.refraction_source.compositor_glass = compositor_glass;
    }

    /// Stays stable when paint work elsewhere in the surface changes, so a
    /// promoted child surface can skip repainting for unrelated parent updates.
    pub fn subtree_generation(&self, node_id: NodeId) -> Option<u64> {
        self.subtrees
            .get(&node_id)
            .map(|subtree| subtree.generation)
    }

    /// Bounds of everything `node_id`'s subtree painted in the last build, or
    /// `None` when it painted nothing or was never built. Descendants of a
    /// retained scroll owner report unscrolled content-space bounds; see
    /// [`Self::is_retained_scroll_owner`].
    pub fn painted_subtree_bounds(&self, node_id: NodeId) -> Option<DamageRect> {
        let bounds = self.subtrees.get(&node_id)?.command_span?.bounds;
        (bounds.width > 0 && bounds.height > 0).then_some(bounds)
    }

    /// Whether `node_id` replays its content at its scroll offset, leaving the
    /// bounds of everything below it in content space.
    pub fn is_retained_scroll_owner(&self, node_id: NodeId) -> bool {
        self.subtrees
            .get(&node_id)
            .is_some_and(|subtree| subtree.scroll_viewport.is_some())
    }

    pub fn update(
        &mut self,
        root: &WidgetNode,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            None,
            None,
            None,
            0.0,
            0.0,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            None,
        )
    }

    /// Build for `root` in a target-local viewport, letting a promoted child
    /// surface retain its own command stream even when the authored subtree
    /// lies outside its parent. The origin is part of the cache key, so moving
    /// the subtree cannot replay commands built for an older position.
    pub fn update_at(
        &mut self,
        root: &WidgetNode,
        offset_x: f32,
        offset_y: f32,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            None,
            None,
            None,
            offset_x,
            offset_y,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            None,
        )
    }

    /// Generation-gated [`Self::update_at`]: an unchanged generation, viewport,
    /// and origin skip both entry collection and command reconstruction.
    pub fn update_at_for_retained_generation(
        &mut self,
        root: &WidgetNode,
        retained_tree_generation: u64,
        offset_x: f32,
        offset_y: f32,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            Some(retained_tree_generation),
            None,
            None,
            offset_x,
            offset_y,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_at_for_retained_generation_with_dirty_nodes(
        &mut self,
        root: &WidgetNode,
        retained_tree_generation: u64,
        dirty_summary: RenderObjectDirtySummary,
        dirty_node_ids: &HashSet<NodeId>,
        offset_x: f32,
        offset_y: f32,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            Some(retained_tree_generation),
            Some(dirty_summary),
            Some(dirty_node_ids),
            offset_x,
            offset_y,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            None,
        )
    }

    pub fn update_with_dirty_nodes(
        &mut self,
        root: &WidgetNode,
        dirty_summary: RenderObjectDirtySummary,
        dirty_node_ids: &HashSet<NodeId>,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            None,
            Some(dirty_summary),
            Some(dirty_node_ids),
            0.0,
            0.0,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            None,
        )
    }

    pub fn update_for_retained_generation(
        &mut self,
        root: &WidgetNode,
        retained_tree_generation: u64,
        dirty_summary: RenderObjectDirtySummary,
        dirty_node_ids: &HashSet<NodeId>,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            Some(retained_tree_generation),
            Some(dirty_summary),
            Some(dirty_node_ids),
            0.0,
            0.0,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            None,
        )
    }

    /// Consume fingerprints from the same authoritative diff as the dirty IDs.
    /// Every supplied fingerprint must describe the corresponding node in
    /// `root` at `retained_tree_generation`. Missing entries and resource
    /// revision changes rebuild paint inputs from the live node.
    pub fn update_for_retained_fingerprints<'a>(
        &mut self,
        root: &WidgetNode,
        retained_tree_generation: u64,
        dirty_summary: RenderObjectDirtySummary,
        dirty_node_ids: &HashSet<NodeId>,
        fingerprints: &RetainedFingerprintLookup<'a>,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        self.update_inner(
            root,
            Some(retained_tree_generation),
            Some(dirty_summary),
            Some(dirty_node_ids),
            0.0,
            0.0,
            surface_width,
            surface_height,
            force_full_damage,
            partial_present_supported,
            Some(fingerprints),
        )
    }

    pub(in crate::display_list) fn update_inner(
        &mut self,
        root: &WidgetNode,
        retained_tree_generation: Option<u64>,
        dirty_summary: Option<RenderObjectDirtySummary>,
        dirty_node_ids: Option<&HashSet<NodeId>>,
        offset_x: f32,
        offset_y: f32,
        surface_width: u32,
        surface_height: u32,
        force_full_damage: bool,
        partial_present_supported: bool,
        fingerprints: Option<&RetainedFingerprintLookup<'_>>,
    ) -> DisplayListMetrics {
        let surface = DamageRect {
            x: 0,
            y: 0,
            width: surface_width.max(1),
            height: surface_height.max(1),
        };
        let painted_base = self.painted_generation == Some(self.generation);
        self.scroll_shifts.clear();
        let resource_revision = mesh_core_resources::resource_revision();
        let resource_revision_changed = self.resource_revision != resource_revision;
        let paint_origin = (offset_x.to_bits(), offset_y.to_bits());
        let caller_lineage_valid = match retained_tree_generation {
            Some(generation) if self.retained_tree_generation == Some(generation) => {
                self.caller_lineage_is_valid(root, generation)
            }
            _ => true,
        };
        let caller_lineage_changed = retained_tree_generation.is_some()
            && self.retained_tree_generation == retained_tree_generation
            && !caller_lineage_valid;
        // The retained tree's dirty set describes only its latest generation.
        // A display list that missed one (a promoted popup skipping a frame
        // while its parent painted) cannot patch from it.
        let generations_skipped = matches!(
            (self.retained_tree_generation, retained_tree_generation),
            (Some(seen), Some(now)) if now > seen.saturating_add(1)
        );
        if retained_tree_generation.is_some()
            && self.retained_tree_generation == retained_tree_generation
            && caller_lineage_valid
            && self.surface_size == Some((surface.width, surface.height))
            && self.paint_origin == paint_origin
            && self.built_backdrop_blur_policy == self.backdrop_blur_policy
            && self.built_refraction_source == self.refraction_source
            && !resource_revision_changed
        {
            return self.update_metrics_without_rebuild(
                surface,
                force_full_damage,
                partial_present_supported,
            );
        }

        let policy_changed = self.built_backdrop_blur_policy != self.backdrop_blur_policy
            || self.built_refraction_source != self.refraction_source;
        let has_authoritative_dirty_summary = dirty_summary.is_some();
        let dirty_summary = dirty_summary.unwrap_or_default();
        let empty_dirty_nodes = HashSet::new();
        let dirty_node_ids = dirty_node_ids.unwrap_or(&empty_dirty_nodes);
        self.render_source_inputs.update(
            root,
            &self.batch_index,
            dirty_node_ids,
            !has_authoritative_dirty_summary
                || caller_lineage_changed
                || generations_skipped
                || self.root_id != Some(root.id)
                || dirty_summary.inserted > 0
                || dirty_summary.removed > 0
                || dirty_summary.reordered > 0
                || (dirty_summary.any() && dirty_node_ids.is_empty()),
        );
        let scroll_only = dirty_summary.scroll > 0
            && !resource_revision_changed
            && !caller_lineage_changed
            && !generations_skipped
            && !policy_changed
            && self.root_id == Some(root.id)
            && self.surface_size == Some((surface.width, surface.height))
            && self.paint_origin == paint_origin
            && dirty_summary
                == RenderObjectDirtySummary {
                    scroll: dirty_summary.scroll,
                    ..Default::default()
                }
            && !dirty_node_ids.is_empty()
            && dirty_node_ids.iter().all(|id| {
                self.subtrees
                    .get(id)
                    .is_some_and(|subtree| subtree.scroll_viewport.is_some())
            });
        let blur_metadata_reuse_candidate = has_authoritative_dirty_summary
            && !generations_skipped
            && self.root_id == Some(root.id)
            && self.surface_size == Some((surface.width, surface.height))
            && self.paint_origin == paint_origin
            && dirty_summary_preserves_blur_metadata(dirty_summary);
        let sparse_inputs_valid = !resource_revision_changed
            && !caller_lineage_changed
            && !generations_skipped
            && self.can_patch_sparse_entries(
                root,
                dirty_summary,
                dirty_node_ids,
                surface.width,
                surface.height,
            );
        // Every entry below a changed transform moves with it, so those nodes
        // join the ones whose entries are collected again.
        let moved_node_ids = (!sparse_inputs_valid
            && !resource_revision_changed
            && !caller_lineage_changed
            && !generations_skipped
            && !policy_changed
            && self.paint_origin == paint_origin
            && self.root_id == Some(root.id)
            && self.surface_size == Some((surface.width, surface.height))
            && !self.entries.is_empty()
            && dirty_summary_moves_subtrees_only(dirty_summary))
        .then(|| {
            let limit = (self.subtrees.len() / 4).max(8);
            self.batch_index.move_subtrees(root, dirty_node_ids, limit)
        })
        .flatten();
        let patch_sparse_entries = (sparse_inputs_valid || moved_node_ids.is_some())
            && (!cfg!(debug_assertions) || cfg!(test));
        let entry_node_ids = moved_node_ids.as_ref().unwrap_or(dirty_node_ids);

        let mut next = std::mem::take(&mut self.next_entries_scratch);
        next.clear();
        // A sparse frame only needs the dirty nodes' entries, but batch metrics
        // are a property of the whole ordered stream. The retained index keeps
        // that stream summarized, so when it applies, neither the entry
        // collection nor the metrics has to touch a clean node. Anything the
        // index cannot answer falls back to the tree walk below, which reseeds
        // it from the reconciled map.
        let collect_dirty_only = patch_sparse_entries || scroll_only;
        let patch_batch_index = collect_dirty_only
            && self.batch_index.matches_root(root)
            && self.batch_index.collect_dirty_entries_with_fingerprints(
                root,
                entry_node_ids,
                &mut next,
                fingerprints,
            );
        if !patch_batch_index {
            next.clear();
            collect_display_entries_with_fingerprints(
                root,
                offset_x,
                offset_y,
                None,
                collect_dirty_only.then_some(entry_node_ids),
                &mut next,
                fingerprints,
            );
        }
        if self.root_id == Some(root.id)
            && self.surface_size == Some((surface.width, surface.height))
            && self.paint_origin == paint_origin
            && self.entries == next
            && !policy_changed
            && !resource_revision_changed
            && !dirty_summary.any()
            && self.render_source_inputs.is_empty()
            && !self.render_sources.iter().any(render_sources::is_extended_source)
        {
            next.clear();
            self.next_entries_scratch = next;
            return self.update_metrics_without_rebuild(
                surface,
                force_full_damage,
                partial_present_supported,
            );
        }
        let origin_changed = self.paint_origin != paint_origin;
        let decision = if resource_revision_changed || policy_changed || generations_skipped {
            LocalReuseDecision::FallbackFull { broad_dirty: false }
        } else if origin_changed {
            LocalReuseDecision::FallbackFull { broad_dirty: false }
        } else {
            self.local_reuse_decision(
                root,
                dirty_summary,
                dirty_node_ids,
                surface.width,
                surface.height,
            )
        };
        let sparse_patch = (sparse_inputs_valid
            && has_authoritative_dirty_summary
            && self.batch_index.matches_root(root)
            && matches!(decision, LocalReuseDecision::RebuildDirtySubtrees)
            && dirty_summary_allows_command_patch(dirty_summary))
        .then(|| {
            self.patch_stable_commands(
                root,
                dirty_node_ids,
                surface_clip(surface),
                (offset_x, offset_y),
            )
        })
        .flatten();
        let patched_commands = sparse_patch.is_some();
        let scroll_content_moved = sparse_patch
            .as_ref()
            .is_some_and(|patch| patch.scroll_content_moved);
        let patch_damage = sparse_patch
            .as_ref()
            .map(|patch| patch.damage.clone())
            .unwrap_or_default();
        let (
            paint_commands,
            command_kinds,
            command_spans,
            effect_overflow_count,
            pruning,
            subtrees,
            local_metrics,
        ) = if let Some(patch) = sparse_patch {
            let subtree = &patch.subtrees[&root.id];
            (
                Arc::clone(&subtree.commands),
                Arc::clone(&subtree.kinds),
                Arc::clone(&subtree.spans),
                subtree.effect_overflow_count,
                subtree.pruning,
                patch.subtrees,
                patch.metrics,
            )
        } else {
            match decision {
                LocalReuseDecision::RebuildDirtySubtrees => {
                    let mut rebuild_ancestors = std::mem::take(&mut self.dirty_ancestors_scratch);
                    rebuild_ancestors.clear();
                    let mut ancestor_path = std::mem::take(&mut self.ancestor_path_scratch);
                    ancestor_path.clear();
                    if !self.batch_index.collect_dirty_ancestors(
                        root,
                        dirty_node_ids,
                        &mut rebuild_ancestors,
                    ) {
                        rebuild_ancestors.clear();
                        collect_dirty_ancestor_ids_into(
                            root,
                            dirty_node_ids,
                            &mut ancestor_path,
                            &mut rebuild_ancestors,
                        );
                    }
                    let mut next_subtrees = std::mem::take(&mut self.next_subtrees_scratch);
                    next_subtrees.clear();
                    let mut local_metrics = LocalReuseMetrics::default();
                    let vclip = surface_clip(surface);
                    // A transform or overflow-clip change changes every
                    // descendant's cumulative affine geometry even when their
                    // own layout/material slots are clean. Reusing those child
                    // subtrees would retain stale world transforms and clip
                    // stacks.
                    let allow_clean_descendant_reuse = (changed_layout_count(dirty_summary) == 0
                        || scroll_only)
                        && dirty_summary.transform == 0
                        && dirty_summary.clip == 0;
                    let subtree = build_paint_subtree(
                        root,
                        offset_x,
                        offset_y,
                        vclip,
                        vclip,
                        false,
                        allow_clean_descendant_reuse,
                        dirty_node_ids,
                        &rebuild_ancestors,
                        &self.subtrees,
                        &mut next_subtrees,
                        &mut local_metrics,
                        self.backdrop_blur_policy,
                        self.refraction_source,
                        scroll_only,
                    );
                    self.dirty_ancestors_scratch = rebuild_ancestors;
                    self.ancestor_path_scratch = ancestor_path;
                    let command_spans = build_command_spans(root, &next_subtrees);
                    (
                        Arc::clone(&subtree.commands),
                        Arc::clone(&subtree.kinds),
                        command_spans,
                        subtree.effect_overflow_count,
                        subtree.pruning,
                        next_subtrees,
                        local_metrics,
                    )
                }
                LocalReuseDecision::FallbackFull { .. } => {
                    let mut next_subtrees = std::mem::take(&mut self.next_subtrees_scratch);
                    next_subtrees.clear();
                    let mut local_metrics = LocalReuseMetrics::default();
                    let vclip = surface_clip(surface);
                    let subtree = build_paint_subtree(
                        root,
                        offset_x,
                        offset_y,
                        vclip,
                        vclip,
                        true,
                        false,
                        dirty_node_ids,
                        &HashSet::new(),
                        &HashMap::new(),
                        &mut next_subtrees,
                        &mut local_metrics,
                        self.backdrop_blur_policy,
                        self.refraction_source,
                        false,
                    );
                    let command_spans = build_command_spans(root, &next_subtrees);
                    (
                        Arc::clone(&subtree.commands),
                        Arc::clone(&subtree.kinds),
                        command_spans,
                        subtree.effect_overflow_count,
                        subtree.pruning,
                        next_subtrees,
                        local_metrics,
                    )
                }
            }
        };

        let topology_changed = !patched_commands
            && paint_topology_changed(self.paint_commands.as_ref(), paint_commands.as_ref());

        let (mut damage, mut damage_rects, reused, rebuilt, removed) = if scroll_only {
            // The viewport's own damage covers the scrollbar. The entries still
            // take the new offset, or the next reconcile would find the owner
            // changed and damage its whole box.
            for node_id in dirty_node_ids {
                for slot in DISPLAY_PRIMITIVE_SLOTS {
                    let key = DisplayListKey {
                        node_id: *node_id,
                        slot,
                    };
                    match next.remove(&key) {
                        Some(entry) => self.entries.insert(key, entry),
                        None => self.entries.remove(&key),
                    };
                }
            }
            (None, Vec::new(), self.entries.len() as u64, 0, 0)
        } else {
            self.reconcile_entries(&mut next, patch_sparse_entries, entry_node_ids, surface)
        };
        for rect in patch_damage {
            damage = union_damage(damage, rect);
            push_sparse_damage_rect(&mut damage_rects, rect, surface);
        }
        // Entries hold a node's own box. Its opacity, blend, mask, filter and
        // overflow clip also reach descendants painted outside that box.
        let mut group_changed = false;
        for rect in changed_group_bounds(&self.subtrees, &subtrees, surface) {
            group_changed = true;
            damage = union_damage(damage, rect);
            push_sparse_damage_rect(&mut damage_rects, rect, surface);
        }
        // Offsets are absent from immutable content signatures. Damage an
        // anchored viewport explicitly when its owner's subtree was rebuilt;
        // viewports a layout change did not reach keep their pixels.
        let scoped_geometry_change = changed_layout_count(dirty_summary) > 0;
        let local_rebuild =
            !patched_commands && decision == LocalReuseDecision::RebuildDirtySubtrees;
        let retired = if local_rebuild {
            retired_subtree_ids(&self.subtrees, &subtrees)
        } else if scoped_geometry_change && !patched_commands {
            self.subtrees
                .keys()
                .filter(|id| !subtrees.contains_key(id))
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        if scoped_geometry_change && !patched_commands {
            for viewport in changed_scroll_viewports(&self.subtrees, &subtrees, &retired) {
                damage = union_damage(damage, viewport);
                push_sparse_damage_rect(&mut damage_rects, viewport, surface);
            }
        }

        // A text change can share a frame with a visibility annotation the
        // summary does not classify as primitive; the command count catches
        // that topology change before blur regions are preserved.
        // A sparse geometry patch can move earlier content into an otherwise
        // empty backdrop kernel while preserving every command position.
        let can_reuse_blur_metadata = !resource_revision_changed
            && (blur_metadata_reuse_candidate
                || (patched_commands && !self.sparse_paint_index.has_backdrop_filters))
            && removed == 0
            && self.paint_commands.len() == paint_commands.len()
            && !policy_changed;
        let updated_blur_metadata = (!can_reuse_blur_metadata).then(|| {
            let (reads, corners) = compute_backdrop_regions(paint_commands.as_ref(), surface);
            (
                reads,
                corners,
                // From the full `root` tree, not `paint_commands`, so scoped
                // updates never drop blur nodes (see field docs).
                (self.backdrop_blur_policy == BackdropBlurPolicy::CompositorRegion)
                    .then(|| {
                        backdrop_blur_regions_from_tree(
                            root,
                            offset_x,
                            offset_y,
                            surface,
                            self.refraction_source.source,
                        )
                    })
                    .unwrap_or_default(),
            )
        });

        if let Some((backdrop, _, _)) = &updated_blur_metadata {
            if *backdrop != self.backdrop_regions
                && self.built_backdrop_blur_policy != BackdropBlurPolicy::Rejected
            {
                // A former read region can still contain the previous frame's blur.
                for old in self
                    .backdrop_regions
                    .iter()
                    .filter(|old| !backdrop.contains(old))
                {
                    damage = union_damage(damage, old.region);
                    push_sparse_damage_rect(&mut damage_rects, old.region, surface);
                }
            }
        }

        let had_render_sources = !self.render_sources.is_empty();
        let mut render_sources_changed = false;
        if !patched_commands
            || had_render_sources
            || !self.render_source_inputs.is_empty()
            || subtrees.iter().any(|(owner, subtree)| {
                subtree.commands.first().is_some_and(|command| {
                    command.node.id == *owner && command.node.render_source.is_some()
                })
            })
        {
            let next_sources = self.render_source_inputs.collect(
                root,
                &paint_commands,
                &subtrees,
                &self.render_sources,
            );
            render_sources_changed =
                !render_sources::same_sources(&self.render_sources, &next_sources);
            if render_sources_changed {
                self.render_sources = next_sources;
            }
        }
        // A changed source can influence disjoint consumers and arbitrary
        // samples within those consumers' boxes.
        let named_source_damage = render_sources_changed
            || scroll_only && (had_render_sources || !self.render_sources.is_empty());
        let full_surface_damage = resource_revision_changed
            || policy_changed
            || force_full_damage
            || named_source_damage
            || damage.is_none() && self.entries.is_empty();
        let damage_rect = if full_surface_damage {
            surface
        } else {
            damage.unwrap_or_default()
        };
        let damage_rect = clip_rect(damage_rect, surface).unwrap_or_default();
        if full_surface_damage {
            damage_rects.clear();
            damage_rects.push(surface);
        }
        let damage_area = damage_rect.area();
        let surface_area = surface.area();
        let skipped_paint_pixels = if partial_present_supported {
            surface_area.saturating_sub(damage_area)
        } else {
            0
        };
        // `reconcile_entries` has merged this frame's entries, so the retained
        // index can be repaired from the authoritative map. A sparse frame
        // patches the dirty nodes' leaves; anything else reseeds the index from
        // the complete map it just built.
        let mut batch_index = std::mem::take(&mut self.batch_index);
        if scroll_only {
            // Offsets cannot change the ordered material stream.
        } else if patch_sparse_entries {
            if !(patch_batch_index && batch_index.patch(entry_node_ids, &self.entries)) {
                batch_index.rebuild(root, offset_x, offset_y, &self.entries);
            }
        } else if dirty_summary.geometry == 0
            || self.entries.len() != next.len()
            || !next.iter().all(|(key, entry)| {
                self.entries.get(key).is_some_and(|previous| {
                    previous.batch_signature == entry.batch_signature
                        && previous.barrier == entry.barrier
                })
            })
            || !batch_index.refresh_geometry(root, offset_x, offset_y)
        {
            batch_index.rebuild(root, offset_x, offset_y, &next);
        }
        let batch_metrics = batch_index.metrics();
        self.batch_index = batch_index;

        if resource_revision_changed
            || render_sources_changed
            || rebuilt > 0
            || removed > 0
            || group_changed
            || force_full_damage
            || topology_changed
            || policy_changed
            || scroll_only
            || (scoped_geometry_change && damage.is_some())
        {
            self.generation = self.generation.saturating_add(1);
        }
        if collect_dirty_only {
            next.clear();
            self.next_entries_scratch = next;
        } else {
            let mut previous_entries = std::mem::replace(&mut self.entries, next);
            previous_entries.clear();
            self.next_entries_scratch = previous_entries;
        }
        let shift_candidates: SmallVec<[(NodeId, DamageRect, (f32, f32)); 2]> =
            if scroll_only && painted_base && !named_source_damage {
                dirty_node_ids
                    .iter()
                    .filter_map(|id| {
                        let previous = self.subtrees.get(id)?;
                        let next = subtrees.get(id)?;
                        let viewport = next.scroll_viewport?;
                        (previous.scroll_viewport == Some(viewport)).then_some((
                            *id,
                            viewport,
                            (
                                next.scroll_offset.0 - previous.scroll_offset.0,
                                next.scroll_offset.1 - previous.scroll_offset.1,
                            ),
                        ))
                    })
                    .collect()
            } else {
                SmallVec::new()
            };
        if patched_commands {
            self.subtrees.extend(subtrees);
        } else {
            if local_rebuild {
                for id in retired {
                    self.subtrees.remove(&id);
                }
                let mut updates = subtrees;
                self.subtrees.extend(updates.drain());
                self.next_subtrees_scratch = updates;
            } else {
                let mut previous = std::mem::replace(&mut self.subtrees, subtrees);
                previous.clear();
                self.next_subtrees_scratch = previous;
            }
            self.sparse_paint_index.rebuild(&paint_commands);
        }
        self.command_spans = command_spans;
        self.paint_commands = paint_commands;
        self.command_kinds = command_kinds;
        self.resource_revision = resource_revision;
        self.built_backdrop_blur_policy = self.backdrop_blur_policy;
        self.built_refraction_source = self.refraction_source;
        if !patched_commands {
            self.layer_scopes = collect_layer_scopes(self.paint_commands.as_ref());
        }
        if let Some((backdrop_regions, corners, blur_regions)) = updated_blur_metadata {
            if self.refraction_corners.as_ref() != corners.as_slice() {
                self.refraction_corners = corners.into();
            }
            self.backdrop_regions = backdrop_regions;
            self.blur_regions = blur_regions;
        }
        // Every candidate must qualify, or the frame keeps ordinary repaint:
        // a partially shifted surface would mix two damage models.
        let shifts = shift_candidates
            .iter()
            .map(|&(owner, viewport, delta)| {
                scroll_shift::plan_scroll_shift(
                    &self.paint_commands,
                    &self.backdrop_regions,
                    owner,
                    viewport,
                    delta,
                )
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
        self.scroll_shifts = shifts;
        self.filter_layer_regions =
            filter_layer_regions(self.paint_commands.as_ref(), &self.layer_scopes, surface);
        self.root_id = Some(root.id);
        self.retained_tree_generation = retained_tree_generation;
        #[cfg(debug_assertions)]
        {
            self.retained_caller_lineage = Some(caller_lineage_fingerprint(root));
        }
        self.surface_size = Some((surface.width, surface.height));
        self.paint_origin = paint_origin;
        let (full_fallback_count, broad_dirty_fallback_count) = match decision {
            LocalReuseDecision::FallbackFull { broad_dirty } => (1, u64::from(broad_dirty)),
            _ => (0, 0),
        };
        self.last_metrics = DisplayListMetrics {
            retained_generation: self.generation,
            entries_total: self.entries.len() as u64,
            entries_reused: reused,
            entries_rebuilt: rebuilt,
            entries_removed: removed,
            subtree_segments_reused: local_metrics.reused_segments,
            subtree_segments_rebuilt: local_metrics.rebuilt_segments,
            subtree_commands_rebuilt: local_metrics.rebuilt_commands,
            changed_layout_count: changed_layout_count(dirty_summary),
            changed_paint_count: changed_paint_count(dirty_summary),
            effect_overflow_count,
            fallback_promotion_count: u64::from(full_surface_damage)
                + full_fallback_count
                + broad_dirty_fallback_count,
            full_fallback_count,
            broad_dirty_fallback_count,
            damage_rect,
            damage_rect_count: u64::from(damage_area > 0),
            damage_area,
            surface_area,
            full_surface_damage,
            partial_present_supported,
            skipped_paint_pixels,
            omitted_subtrees: pruning.omitted_subtrees,
            omitted_nodes: pruning.omitted_nodes,
            omitted_commands: pruning.omitted_commands,
            preclipped_descendants: pruning.preclipped_descendants,
            repaint_policy: DisplayListRepaintPolicy::FullSurface,
            filtered_span_count: 0,
            filtered_command_count: self.paint_commands.len() as u64,
            filtered_commands_skipped: 0,
            filtered_fallback_count: 0,
            batch_count: batch_metrics.batch_count,
            batched_primitives: batch_metrics.batched_primitives,
            barrier_count: batch_metrics.barrier_count,
            barriers: batch_metrics.barriers,
        };
        self.last_damage_rects = damage_rects;
        if patched_commands {
            let mut plan = (*self.frame_plan).clone();
            plan.inputs.retained_tree_generation = self.retained_tree_generation;
            plan.topology.generation = self.generation;
            plan.topology.commands = Arc::clone(&self.paint_commands);
            plan.effects.render_sources = Arc::clone(&self.render_sources);
            plan.effects.refraction_corners = Arc::clone(&self.refraction_corners);
            plan.replay.spans = Arc::clone(&self.command_spans);
            if scroll_content_moved {
                plan.replay.scroll_content = Default::default();
            }
            if plan.effects.backdrop_regions.as_ref() != self.backdrop_regions.as_slice() {
                plan.effects.backdrop_regions = self.backdrop_regions.clone().into();
            }
            if plan.effects.blur_regions.as_ref() != self.blur_regions.as_slice() {
                plan.effects.blur_regions = self.blur_regions.clone().into();
            }
            if plan.effects.filter_layer_regions.as_ref() != self.filter_layer_regions.as_slice() {
                plan.effects.filter_layer_regions = self.filter_layer_regions.clone().into();
            }
            plan.damage = FramePaintDamage {
                logical: self.last_damage_rects.clone().into(),
                logical_bounds: self.last_metrics.damage_rect,
                surface,
                full_surface: self.last_metrics.full_surface_damage,
                partial_present_supported,
            };
            self.frame_plan = Arc::new(plan);
        } else {
            self.refresh_frame_plan(surface);
        }
        self.last_metrics
    }

    pub(in crate::display_list) fn reconcile_entries(
        &mut self,
        next: &mut HashMap<DisplayListKey, DisplayListEntry>,
        patch_sparse_entries: bool,
        dirty_node_ids: &HashSet<NodeId>,
        surface: DamageRect,
    ) -> (Option<DamageRect>, Vec<DamageRect>, u64, u64, u64) {
        let mut damage: Option<DamageRect> = None;
        let mut damage_rects = std::mem::take(&mut self.last_damage_rects);
        damage_rects.clear();
        let (reused, rebuilt, removed) = if patch_sparse_entries {
            let mut rebuilt = 0u64;
            let mut removed = 0u64;
            for node_id in dirty_node_ids {
                for slot in DISPLAY_PRIMITIVE_SLOTS {
                    let key = DisplayListKey {
                        node_id: *node_id,
                        slot,
                    };
                    let previous = self.entries.get(&key).copied();
                    let next_entry = next.remove(&key);
                    match (previous, next_entry) {
                        (Some(previous), Some(next_entry)) if previous == next_entry => {}
                        (Some(previous), Some(next_entry)) => {
                            rebuilt = rebuilt.saturating_add(1);
                            damage = union_damage(damage, previous.bounds);
                            damage = union_damage(damage, next_entry.bounds);
                            push_sparse_damage_rect(&mut damage_rects, previous.bounds, surface);
                            push_sparse_damage_rect(&mut damage_rects, next_entry.bounds, surface);
                            self.entries.insert(key, next_entry);
                        }
                        (None, Some(next_entry)) => {
                            rebuilt = rebuilt.saturating_add(1);
                            damage = union_damage(damage, next_entry.bounds);
                            push_sparse_damage_rect(&mut damage_rects, next_entry.bounds, surface);
                            self.entries.insert(key, next_entry);
                        }
                        (Some(previous), None) => {
                            removed = removed.saturating_add(1);
                            damage = union_damage(damage, previous.bounds);
                            push_sparse_damage_rect(&mut damage_rects, previous.bounds, surface);
                            self.entries.remove(&key);
                        }
                        (None, None) => {}
                    }
                }
            }
            debug_assert!(
                next.is_empty(),
                "sparse display-entry collection emitted an unknown primitive slot"
            );
            let reused = (self.entries.len() as u64).saturating_sub(rebuilt);
            (reused, rebuilt, removed)
        } else {
            let mut reused = 0u64;
            let mut rebuilt = 0u64;
            let mut inserted = 0u64;
            for (key, next_entry) in next.iter() {
                match self.entries.get(key) {
                    Some(previous) if previous == next_entry => reused = reused.saturating_add(1),
                    Some(previous) => {
                        rebuilt = rebuilt.saturating_add(1);
                        damage = union_damage(damage, previous.bounds);
                        damage = union_damage(damage, next_entry.bounds);
                        push_sparse_damage_rect(&mut damage_rects, previous.bounds, surface);
                        push_sparse_damage_rect(&mut damage_rects, next_entry.bounds, surface);
                    }
                    None => {
                        inserted = inserted.saturating_add(1);
                        rebuilt = rebuilt.saturating_add(1);
                        damage = union_damage(damage, next_entry.bounds);
                        push_sparse_damage_rect(&mut damage_rects, next_entry.bounds, surface);
                    }
                }
            }

            let mut removed = 0u64;
            if inserted > 0 || next.len() != self.entries.len() {
                for (key, previous) in &self.entries {
                    if !next.contains_key(key) {
                        removed = removed.saturating_add(1);
                        damage = union_damage(damage, previous.bounds);
                        push_sparse_damage_rect(&mut damage_rects, previous.bounds, surface);
                    }
                }
            }
            (reused, rebuilt, removed)
        };
        (damage, damage_rects, reused, rebuilt, removed)
    }

    pub(in crate::display_list) fn update_metrics_without_rebuild(
        &mut self,
        surface: DamageRect,
        force_full_damage: bool,
        partial_present_supported: bool,
    ) -> DisplayListMetrics {
        let damage_rect = if force_full_damage {
            surface
        } else {
            DamageRect::default()
        };
        let damage_rect = clip_rect(damage_rect, surface).unwrap_or_default();
        self.last_damage_rects.clear();
        if force_full_damage {
            self.last_damage_rects.push(surface);
        }
        let damage_area = damage_rect.area();
        let surface_area = surface.area();
        let skipped_paint_pixels = if partial_present_supported {
            surface_area.saturating_sub(damage_area)
        } else {
            0
        };
        let effect_overflow_count = self.last_metrics.effect_overflow_count;
        self.last_metrics = DisplayListMetrics {
            retained_generation: self.generation,
            entries_total: self.entries.len() as u64,
            entries_reused: self.entries.len() as u64,
            entries_rebuilt: 0,
            entries_removed: 0,
            subtree_segments_reused: self.subtrees.len() as u64,
            subtree_segments_rebuilt: 0,
            subtree_commands_rebuilt: 0,
            changed_layout_count: 0,
            changed_paint_count: 0,
            effect_overflow_count,
            fallback_promotion_count: u64::from(force_full_damage),
            full_fallback_count: 0,
            broad_dirty_fallback_count: 0,
            damage_rect,
            damage_rect_count: u64::from(damage_area > 0),
            damage_area,
            surface_area,
            full_surface_damage: force_full_damage,
            partial_present_supported,
            skipped_paint_pixels,
            omitted_subtrees: self.last_metrics.omitted_subtrees,
            omitted_nodes: self.last_metrics.omitted_nodes,
            omitted_commands: self.last_metrics.omitted_commands,
            preclipped_descendants: self.last_metrics.preclipped_descendants,
            repaint_policy: DisplayListRepaintPolicy::FullSurface,
            filtered_span_count: 0,
            filtered_command_count: self.paint_commands.len() as u64,
            filtered_commands_skipped: 0,
            filtered_fallback_count: 0,
            batch_count: self.last_metrics.batch_count,
            batched_primitives: self.last_metrics.batched_primitives,
            barrier_count: self.last_metrics.barrier_count,
            barriers: self.last_metrics.barriers,
        };
        self.refresh_frame_plan(surface);
        self.last_metrics
    }

    /// Current painted bounds in surface coordinates, including ancestor
    /// transforms, retained scroll offsets, effect overflow and paint clips.
    pub fn visual_damage_rects(&self, surface: DamageRect) -> HashMap<NodeId, DamageRect> {
        let mut bounds = HashMap::new();
        visual_damage_rects_into(&self.paint_commands, surface, |_| true, &mut bounds);
        bounds
    }

    /// The current command sequence. It is immutable, so a caller may keep it
    /// to query a previous frame's [`visual_damage_rects_into`] later.
    pub fn paint_commands_snapshot(&self) -> Arc<PaintSequence<DisplayPaintCommand>> {
        Arc::clone(&self.paint_commands)
    }

    /// Scroll scopes whose composed viewport pixels may be moved in place
    /// this frame. Non-empty only for a scroll-only update whose previous
    /// state the caller confirmed with [`Self::mark_painted`]; every changed
    /// scope qualifies, or the list is empty.
    pub fn scroll_shifts(&self) -> &[ScrollShift] {
        &self.scroll_shifts
    }

    /// Record that the caller's buffer now holds this list's current state,
    /// which later [`Self::scroll_shifts`] use as their base.
    pub fn mark_painted(&mut self) {
        self.painted_generation = Some(self.generation);
    }

    pub fn last_metrics(&self) -> DisplayListMetrics {
        self.last_metrics
    }

    /// Immutable snapshot of the current frame's paint inputs and all
    /// downstream decisions. The snapshot remains valid while a caller holds
    /// it, even if the retained list is updated for a later frame.
    pub fn frame_paint_plan(&self) -> &FramePaintPlan {
        self.frame_plan.as_ref()
    }

    fn refresh_frame_plan(&mut self, surface: DamageRect) {
        let spans = Arc::clone(&self.command_spans);
        let damage = FramePaintDamage {
            logical: self.last_damage_rects.clone().into(),
            logical_bounds: self.last_metrics.damage_rect,
            surface,
            full_surface: self.last_metrics.full_surface_damage,
            partial_present_supported: self.last_metrics.partial_present_supported,
        };
        self.frame_plan = Arc::new(FramePaintPlan::new(
            FramePaintInputs {
                resource_revision: self.resource_revision,
                retained_tree_generation: self.retained_tree_generation,
                root_id: self.root_id,
                surface_size: self.surface_size,
                paint_origin: (
                    f32::from_bits(self.paint_origin.0),
                    f32::from_bits(self.paint_origin.1),
                ),
                backdrop_blur_policy: self.built_backdrop_blur_policy,
            },
            FramePaintTopology {
                generation: self.generation,
                commands: Arc::clone(&self.paint_commands),
                kinds: Arc::clone(&self.command_kinds),
            },
            FramePaintEffects {
                backdrop_regions: self.backdrop_regions.clone().into(),
                blur_regions: self.blur_regions.clone().into(),
                filter_layer_regions: self.filter_layer_regions.clone().into(),
                refraction_corners: Arc::clone(&self.refraction_corners),
                render_sources: Arc::clone(&self.render_sources),
            },
            FramePaintReplay {
                spans,
                layer_scopes: self.layer_scopes.clone().into(),
                scroll_content: Default::default(),
            },
            damage,
        ));
    }

    fn caller_lineage_is_valid(&self, root: &WidgetNode, retained_tree_generation: u64) -> bool {
        #[cfg(not(debug_assertions))]
        let _ = (root, retained_tree_generation);

        #[cfg(debug_assertions)]
        {
            let caller_lineage = caller_lineage_fingerprint(root);
            if self.retained_caller_lineage != Some(caller_lineage) {
                tracing::warn!(
                    retained_tree_generation,
                    root_id = root.id,
                    root_module = ?root.module_id(),
                    root_key = ?root.mesh_key(),
                    expected_lineage = ?self.retained_caller_lineage,
                    actual_lineage = caller_lineage,
                    "retained display-list generation changed caller lineage; rebuilding"
                );
                return false;
            }
        }

        true
    }

    pub fn damage_rects(&self) -> &[DamageRect] {
        self.frame_plan.damage.logical.as_ref()
    }

    /// Clipped kernel input regions for elements that blur earlier surface pixels.
    pub fn backdrop_filter_regions(&self) -> &[BackdropRegion] {
        self.frame_plan.effects.backdrop_regions.as_ref()
    }

    /// Extents of `filter: blur()` layers, inflated by the kernel reach. Every
    /// pixel of a layer is a function of every other, so partial damage inside
    /// one must grow to the whole region.
    pub fn filter_layer_regions(&self) -> &[DamageRect] {
        self.frame_plan.effects.filter_layer_regions.as_ref()
    }

    /// Grows damage so a blur re-reads fresh pixels rather than mixing frames,
    /// and returns whether any rect grew. Runs to a fixpoint so overlapping
    /// regions cascade.
    ///
    /// Damage touching a `backdrop-filter` read region grows to the whole
    /// region (04 §10): the buffer under the element holds last frame's
    /// blurred output, not the raw backdrop, so only a complete repaint of the
    /// region gives the blur its input. Read regions exist only for elements
    /// with in-surface content beneath them, so a frosted root over an empty
    /// buffer — the shipped navigation bar — keeps partial repaints partial.
    /// [`BackdropBlurPolicy::Rejected`] disables damage growth for in-surface
    /// backdrop blur. Wallpaper-backed lenses repaint their full painted bounds
    /// when a clip touches a rounded corner so its edge coverage stays stable.
    ///
    /// A `filter: blur()` layer is rasterized as a unit before compositing, so
    /// any damage inside it takes the whole layer region under every policy.
    pub fn expand_damage_for_blur_regions(&self, rects: &mut [DamageRect]) -> bool {
        let effects = &self.frame_plan.effects;
        let backdrops =
            if self.frame_plan.inputs.backdrop_blur_policy == BackdropBlurPolicy::Rejected {
                &[]
            } else {
                effects.backdrop_regions.as_ref()
            };
        let regions = effects
            .filter_layer_regions
            .iter()
            .copied()
            .chain(backdrops.iter().map(|backdrop| backdrop.region))
            .map(|rect| (rect, rect))
            .chain(
                effects
                    .refraction_corners
                    .iter()
                    .map(|arc| (arc.corner, arc.lens)),
            );
        let mut expanded = false;
        // Repainting a higher layer can expose part of a lower layer whose
        // original blur input has already been overwritten in the buffer.
        for rect in rects {
            loop {
                let previous = *rect;
                for (trigger, region) in regions.clone() {
                    if rect.intersects(trigger) {
                        *rect = rect.union(region);
                    }
                }
                if previous == *rect {
                    break;
                }
                expanded = true;
            }
        }
        expanded
    }

    pub fn first_paint_command(&self) -> Option<&DisplayPaintCommand> {
        self.frame_plan.topology.commands.first()
    }

    pub fn paint_commands(&self) -> &[DisplayPaintCommand] {
        self.frame_plan.topology.commands.as_slice()
    }

    /// Derived from the full widget tree at the last rebuild and handed to
    /// the compositor blur protocol; empty means the surface has no blur.
    pub fn blur_regions(&self) -> &[DamageRect] {
        self.frame_plan.effects.blur_regions.as_ref()
    }

    pub fn paint_command_kinds(&self) -> &[DisplayPaintCommandKind] {
        self.frame_plan.topology.kinds.as_slice()
    }

    pub fn select_paint_commands(
        &self,
        damage: Option<DamageRect>,
        policy: DisplayListRepaintPolicy,
    ) -> SelectedDisplayListPaint<'_> {
        let plan = self.frame_plan.as_ref();
        let mut metrics = self.last_metrics;
        metrics.repaint_policy = policy;
        metrics.filtered_span_count = 0;
        metrics.filtered_command_count = 0;
        metrics.filtered_commands_skipped = 0;
        metrics.filtered_fallback_count = 0;

        let full_commands = plan.topology.commands.len() as u64;
        if plan.topology.commands.is_empty() {
            metrics.filtered_commands_skipped = 0;
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: SelectedDisplayListSelection::None,
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        }

        let Some(damage) = damage else {
            metrics.repaint_policy = DisplayListRepaintPolicy::MinimalDamage;
            metrics.filtered_commands_skipped = full_commands;
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: SelectedDisplayListSelection::None,
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        };

        if matches!(policy, DisplayListRepaintPolicy::FullSurface) {
            metrics.filtered_span_count = plan.replay.spans.len() as u64;
            metrics.filtered_command_count = full_commands;
            metrics.filtered_fallback_count = u64::from(!plan.topology.commands.is_empty());
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: self.select_all(),
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        }

        if self
            .frame_plan
            .inputs
            .surface_size
            .is_some_and(|surface_size| damage_covers_surface(damage, surface_size))
        {
            metrics.repaint_policy = DisplayListRepaintPolicy::FullSurface;
            metrics.filtered_span_count = plan.replay.spans.len() as u64;
            metrics.filtered_command_count = full_commands;
            metrics.filtered_fallback_count = u64::from(!plan.topology.commands.is_empty());
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: self.select_all(),
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        }

        let (selected_spans, matched_spans, selected_command_count) =
            self.select_matching_command_spans(|bounds| bounds.intersects(damage));

        metrics.filtered_span_count = matched_spans;
        metrics.filtered_command_count = selected_command_count as u64;
        metrics.filtered_commands_skipped =
            full_commands.saturating_sub(selected_command_count as u64);

        SelectedDisplayListPaint {
            commands: plan.topology.commands.as_ref(),
            kinds: plan.topology.kinds.as_ref(),
            selection: SelectedDisplayListSelection::Spans {
                spans: selected_spans,
                command_count: selected_command_count,
            },
            metrics,
            backdrop_regions: plan.effects.backdrop_regions.as_ref(),
            render_sources: plan.effects.render_sources.as_ref(),
        }
    }

    pub fn select_paint_commands_for_rects(
        &self,
        damages: &[DamageRect],
        policy: DisplayListRepaintPolicy,
    ) -> SelectedDisplayListPaint<'_> {
        const MAX_SPARSE_DAMAGE_RECTS: usize = 8;

        let plan = self.frame_plan.as_ref();
        let mut metrics = self.last_metrics;
        metrics.repaint_policy = policy;
        metrics.filtered_span_count = 0;
        metrics.filtered_command_count = 0;
        metrics.filtered_commands_skipped = 0;
        metrics.filtered_fallback_count = 0;

        if damages.len() == 1 {
            return self.select_paint_commands(damages.first().copied(), policy);
        }
        if damages.len() > MAX_SPARSE_DAMAGE_RECTS {
            return self.select_paint_commands(union_damage_rects(damages), policy);
        }

        let full_commands = plan.topology.commands.len() as u64;
        if plan.topology.commands.is_empty() {
            metrics.filtered_commands_skipped = 0;
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: SelectedDisplayListSelection::None,
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        }

        let Some(_) = damages.first() else {
            metrics.repaint_policy = DisplayListRepaintPolicy::MinimalDamage;
            metrics.filtered_commands_skipped = full_commands;
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: SelectedDisplayListSelection::None,
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        };

        if matches!(policy, DisplayListRepaintPolicy::FullSurface) {
            metrics.filtered_span_count = plan.replay.spans.len() as u64;
            metrics.filtered_command_count = full_commands;
            metrics.filtered_fallback_count = u64::from(!plan.topology.commands.is_empty());
            return SelectedDisplayListPaint {
                commands: plan.topology.commands.as_ref(),
                kinds: plan.topology.kinds.as_ref(),
                selection: self.select_all(),
                metrics,
                backdrop_regions: plan.effects.backdrop_regions.as_ref(),
                render_sources: plan.effects.render_sources.as_ref(),
            };
        }

        let (selected_spans, matched_spans, selected_command_count) =
            self.select_matching_command_spans(|bounds| rects_intersect_any(bounds, damages));

        metrics.filtered_span_count = matched_spans;
        metrics.filtered_command_count = selected_command_count as u64;
        metrics.filtered_commands_skipped =
            full_commands.saturating_sub(selected_command_count as u64);

        SelectedDisplayListPaint {
            commands: plan.topology.commands.as_ref(),
            kinds: plan.topology.kinds.as_ref(),
            selection: SelectedDisplayListSelection::Spans {
                spans: selected_spans,
                command_count: selected_command_count,
            },
            metrics,
            backdrop_regions: plan.effects.backdrop_regions.as_ref(),
            render_sources: plan.effects.render_sources.as_ref(),
        }
    }

    pub(in crate::display_list) fn select_matching_command_spans(
        &self,
        matches: impl Fn(DamageRect) -> bool,
    ) -> (Vec<SelectedCommandSpan>, u64, usize) {
        let plan = self.frame_plan.as_ref();
        let mut selected = Vec::with_capacity(plan.replay.spans.len().min(32));
        let mut matched_spans = 0u64;
        for span in plan.replay.spans.iter() {
            if !matches(span.bounds) {
                continue;
            }
            matched_spans = matched_spans.saturating_add(1);
            insert_selected_command_span(
                &mut selected,
                SelectedCommandSpan {
                    start: span.start,
                    end: span.end,
                },
            );
        }
        if selected.is_empty() {
            for (index, command) in plan.topology.commands.iter().enumerate() {
                if matches(command_bounds(command)) {
                    insert_selected_command_span(
                        &mut selected,
                        SelectedCommandSpan {
                            start: index,
                            end: index.saturating_add(1),
                        },
                    );
                }
            }
        }
        self.widen_selection_to_layer_scopes(&mut selected);
        self.skip_offscreen_scroll_content(&mut selected);
        let command_count = selected
            .iter()
            .map(|span| span.end.saturating_sub(span.start))
            .sum();
        (selected, matched_spans, command_count)
    }

    /// Every command, minus content a retained scroll owner would replay
    /// outside its viewport.
    fn select_all(&self) -> SelectedDisplayListSelection {
        let plan = self.frame_plan.as_ref();
        if self.scroll_content_scopes().is_empty() {
            return SelectedDisplayListSelection::All;
        }
        let mut selected = vec![SelectedCommandSpan {
            start: 0,
            end: plan.topology.commands.len(),
        }];
        self.skip_offscreen_scroll_content(&mut selected);
        let command_count = selected.iter().map(|span| span.end - span.start).sum();
        SelectedDisplayListSelection::Spans {
            spans: selected,
            command_count,
        }
    }

    fn scroll_content_scopes(&self) -> &[ScrollContentScope] {
        let plan = self.frame_plan.as_ref();
        plan.replay.scroll_content.get_or_init(|| {
            let mut scopes = Vec::new();
            let mut open: Option<ScrollContentScope> = None;
            let mut nested: Vec<usize> = Vec::new();
            for (index, command) in plan.topology.commands.iter().enumerate() {
                let Some(scope) = open.as_mut() else {
                    if command.kind == DisplayPaintCommandKind::PushScrollContent {
                        open = Some(ScrollContentScope {
                            push: index,
                            pop: index,
                            entries: Vec::new(),
                        });
                    }
                    continue;
                };
                match command.kind {
                    DisplayPaintCommandKind::PushScrollContent
                    | DisplayPaintCommandKind::PushCompositingLayer
                    | DisplayPaintCommandKind::PushFilterLayer => nested.push(index),
                    DisplayPaintCommandKind::PopScrollContent if nested.is_empty() => {
                        scope.pop = index;
                        scopes.extend(open.take());
                    }
                    DisplayPaintCommandKind::PopScrollContent
                    | DisplayPaintCommandKind::PopCompositingLayer
                    | DisplayPaintCommandKind::PopFilterLayer => {
                        if let Some(start) = nested.pop()
                            && nested.is_empty()
                        {
                            let bounds = plan
                                .topology
                                .commands
                                .get(start)
                                .map_or(DamageRect::default(), |command| {
                                    let clip = command.clip;
                                    DamageRect {
                                        x: clip.x.max(0) as u32,
                                        y: clip.y.max(0) as u32,
                                        width: clip.width.max(0) as u32,
                                        height: clip.height.max(0) as u32,
                                    }
                                });
                            scope.entries.push((start, index + 1, bounds));
                        }
                    }
                    _ if nested.is_empty() => {
                        scope
                            .entries
                            .push((index, index + 1, command_bounds(command)));
                    }
                    _ => {}
                }
            }
            scopes
        })
    }

    /// Drops the content commands of each fully selected retained scroll
    /// owner whose content-space bounds miss the scrolled viewport. The push,
    /// the pop and everything outside the scope stay, so layers stay balanced.
    pub(in crate::display_list) fn skip_offscreen_scroll_content(
        &self,
        selected: &mut Vec<SelectedCommandSpan>,
    ) {
        let commands = &self.frame_plan.topology.commands;
        for scope in self.scroll_content_scopes() {
            let Some(at) = selected
                .iter()
                .position(|span| span.start <= scope.push && span.end > scope.pop)
            else {
                continue;
            };
            let Some(push) = commands.get(scope.push) else {
                continue;
            };
            // Whole pixels and one of slack on each side cover the rounding of
            // the recorded bounds.
            let scrolls = &push.node.scrollbars;
            let left = push.clip.x as f32 + scrolls.scroll_x - 1.0;
            let top = push.clip.y as f32 + scrolls.scroll_y - 1.0;
            let right = push.clip.x.saturating_add(push.clip.width) as f32 + scrolls.scroll_x + 1.0;
            let bottom =
                push.clip.y.saturating_add(push.clip.height) as f32 + scrolls.scroll_y + 1.0;
            let mut kept: Vec<SelectedCommandSpan> = Vec::new();
            for &(start, end, bounds) in &scope.entries {
                let empty = bounds.width == 0 || bounds.height == 0;
                let visible = (bounds.x as f32) < right
                    && (bounds.x as f32 + bounds.width as f32) > left
                    && (bounds.y as f32) < bottom
                    && (bounds.y as f32 + bounds.height as f32) > top;
                if !(empty || visible) {
                    continue;
                }
                match kept.last_mut() {
                    Some(last) if last.end == start => last.end = end,
                    _ => kept.push(SelectedCommandSpan { start, end }),
                }
            }
            let span = selected[at];
            let mut replacement = vec![SelectedCommandSpan {
                start: span.start,
                end: scope.push + 1,
            }];
            replacement.extend(kept);
            replacement.push(SelectedCommandSpan {
                start: scope.pop,
                end: span.end,
            });
            selected.splice(at..=at, replacement);
        }
    }

    /// Replaying half an effect layer would drop either its push (changing the
    /// compositing/filter semantics) or its pop (leaking the layer into later
    /// commands).
    pub(in crate::display_list) fn widen_selection_to_layer_scopes(
        &self,
        selected: &mut Vec<SelectedCommandSpan>,
    ) {
        if self.frame_plan.replay.layer_scopes.is_empty() || selected.is_empty() {
            return;
        }
        loop {
            let mut widened = None;
            for &(start, end) in self.frame_plan.replay.layer_scopes.iter() {
                if let Some(span) = selected
                    .iter()
                    .find(|span| span.start < end && start < span.end)
                    .filter(|span| span.start > start || span.end < end)
                {
                    widened = Some(SelectedCommandSpan {
                        start: span.start.min(start),
                        end: span.end.max(end),
                    });
                    break;
                }
            }
            let Some(span) = widened else {
                return;
            };
            insert_selected_command_span(selected, span);
        }
    }

    pub(in crate::display_list) fn local_reuse_decision(
        &self,
        root: &WidgetNode,
        dirty_summary: RenderObjectDirtySummary,
        dirty_node_ids: &HashSet<NodeId>,
        surface_width: u32,
        surface_height: u32,
    ) -> LocalReuseDecision {
        if self.surface_size == Some((surface_width, surface_height))
            && self.root_id == Some(root.id)
            && !self.subtrees.is_empty()
            && dirty_summary.any()
        {
            if dirty_node_ids.is_empty() {
                return LocalReuseDecision::FallbackFull { broad_dirty: false };
            }
            let broad_limit = (self.subtrees.len() / 2).max(8);
            if dirty_node_ids.len() > broad_limit {
                return LocalReuseDecision::FallbackFull { broad_dirty: true };
            }
            return LocalReuseDecision::RebuildDirtySubtrees;
        }

        if self.surface_size == Some((surface_width, surface_height))
            && self.root_id == Some(root.id)
            && !self.subtrees.is_empty()
        {
            return LocalReuseDecision::FallbackFull {
                broad_dirty: dirty_node_ids.is_empty(),
            };
        }

        LocalReuseDecision::FallbackFull { broad_dirty: false }
    }

    pub(in crate::display_list) fn can_patch_sparse_entries(
        &self,
        root: &WidgetNode,
        dirty_summary: RenderObjectDirtySummary,
        dirty_node_ids: &HashSet<NodeId>,
        surface_width: u32,
        surface_height: u32,
    ) -> bool {
        self.root_id == Some(root.id)
            && self.surface_size == Some((surface_width, surface_height))
            && !self.entries.is_empty()
            && !dirty_node_ids.is_empty()
            && dirty_node_ids.len() <= (self.subtrees.len() / 4).max(8)
            && dirty_summary.any()
            && dirty_summary.inserted == 0
            && dirty_summary.removed == 0
            && dirty_summary.reordered == 0
            && dirty_summary.transform == 0
            && dirty_summary.opacity == 0
            && self.batch_index.keeps_visibility(root, dirty_node_ids)
            && (dirty_summary.geometry == 0 && dirty_summary.clip == 0
                || self
                    .batch_index
                    .dirty_geometry_is_local(root, dirty_node_ids))
            && (!self.sparse_paint_index.has_scroll_viewports
                || (dirty_summary.material == 0 && dirty_summary.primitive == 0))
            && (dirty_summary.scroll == 0 || self.scroll_metrics_are_local(root, dirty_node_ids))
    }
}

fn paint_topology_changed(
    previous: &PaintSequence<DisplayPaintCommand>,
    next: &PaintSequence<DisplayPaintCommand>,
) -> bool {
    previous.len() != next.len()
        || previous
            .iter()
            .zip(next)
            .any(|(previous, next)| previous.node.id != next.node.id || previous.kind != next.kind)
}

#[cfg(test)]
mod tests;

/// Conservative standalone widget bounds computed by the display-list geometry.
pub fn widget_visual_bounds(node: &WidgetNode) -> Option<mesh_core_elements::LayoutRect> {
    node_visual_bounds_at(node, 0.0, 0.0).map(|bounds| mesh_core_elements::LayoutRect {
        x: bounds.left,
        y: bounds.top,
        width: bounds.right - bounds.left,
        height: bounds.bottom - bounds.top,
    })
}

/// How far a node's own effects (box shadows, outline, filter blur) paint
/// past its laid-out box on each side, as `(left, top, right, bottom)`.
/// Ignores transforms and layout animation, so it stays constant while a
/// surface animates in.
pub fn widget_effect_overshoot(node: &WidgetNode) -> (f32, f32, f32, f32) {
    let (width, height) = (node.layout.width, node.layout.height);
    if width <= 0.0 || height <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let style = &node.computed_style;
    let visual = build::visual_layout_from_parts(
        mesh_core_elements::AffineTransform::IDENTITY,
        mesh_core_elements::LayoutRect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        },
        style.box_shadow,
        &style.additional_box_shadows,
        &[],
        style.outline.extent(),
        style.filter.blur_radius,
    );
    (
        (-visual.x).max(0.0),
        (-visual.y).max(0.0),
        (visual.x + visual.width - width).max(0.0),
        (visual.y + visual.height - height).max(0.0),
    )
}

/// Conservative subtree bounds for allocating a promoted surface buffer.
pub fn widget_subtree_visual_bounds(node: &WidgetNode) -> Option<mesh_core_elements::LayoutRect> {
    widget_subtree_visual_bounds_with_visit(node, || {})
}

/// Painted subtree bounds, calling `visit` once per examined node, including
/// hidden roots. Uses the same transforms and effect extents as painting.
pub fn widget_subtree_visual_bounds_with_visit(
    node: &WidgetNode,
    mut visit: impl FnMut(),
) -> Option<mesh_core_elements::LayoutRect> {
    subtree_bounds_at_with_visit(node, 0.0, 0.0, &mut visit).map(|bounds| {
        mesh_core_elements::LayoutRect {
            x: bounds.left,
            y: bounds.top,
            width: bounds.right - bounds.left,
            height: bounds.bottom - bounds.top,
        }
    })
}

/// [`widget_subtree_visual_bounds_with_visit`], skipping each child whose
/// paint clip the bounds already contain. `may_contain_fixed` must return
/// `true` for every node that is, or has a descendant that is,
/// `position: fixed`; the result is then identical.
pub fn widget_subtree_visual_bounds_skipping_covered_clips(
    node: &WidgetNode,
    mut visit: impl FnMut(),
    may_contain_fixed: impl Fn(&WidgetNode) -> bool,
) -> Option<mesh_core_elements::LayoutRect> {
    build::subtree_bounds_skipping_covered_clips(node, &mut visit, &may_contain_fixed).map(
        |bounds| mesh_core_elements::LayoutRect {
            x: bounds.left,
            y: bounds.top,
            width: bounds.right - bounds.left,
            height: bounds.bottom - bounds.top,
        },
    )
}

/// Painted bounds of the nodes `include` accepts, in surface coordinates,
/// merged into `bounds`. Ancestor transforms, retained scroll offsets, effect
/// overflow and paint clips are applied as in the paint pass.
pub fn visual_damage_rects_into(
    commands: &PaintSequence<DisplayPaintCommand>,
    surface: DamageRect,
    include: impl Fn(NodeId) -> bool,
    bounds: &mut HashMap<NodeId, DamageRect>,
) {
    let mut scroll = None;
    for command in commands.iter() {
        match command.kind {
            DisplayPaintCommandKind::PushScrollContent => {
                scroll = Some((
                    -command.node.scrollbars.scroll_x,
                    -command.node.scrollbars.scroll_y,
                    command.clip,
                ));
            }
            DisplayPaintCommandKind::PopScrollContent => {
                scroll = None;
            }
            _ => {}
        }
        if !command.kind.draws_content() || !include(command.node.id) {
            continue;
        }
        let mut rect =
            paint_node::intersect_display_clip(visual_clip_for(&command.node), command.clip);
        if command.node.in_scroll_content {
            if let Some((x, y, viewport)) = scroll {
                let left = (rect.x as f32 + x).floor();
                let top = (rect.y as f32 + y).floor();
                let right = (rect.x as f32 + rect.width as f32 + x).ceil();
                let bottom = (rect.y as f32 + rect.height as f32 + y).ceil();
                rect = paint_node::intersect_display_clip(
                    DisplayListClip {
                        x: left as i32,
                        y: top as i32,
                        width: (right - left).max(0.0) as i32,
                        height: (bottom - top).max(0.0) as i32,
                    },
                    viewport,
                );
            }
        }
        let rect = crate::FractionalScale::identity()
            .device_layout_rect(mesh_core_elements::LayoutRect {
                x: rect.x as f32,
                y: rect.y as f32,
                width: rect.width as f32,
                height: rect.height as f32,
            })
            .to_nonnegative_damage_rect()
            .and_then(|rect| clip_rect(rect, surface));
        if let Some(rect) = rect {
            bounds
                .entry(command.node.id)
                .and_modify(|old| *old = union_damage(Some(*old), rect).unwrap())
                .or_insert(rect);
        }
    }
}

/// A rebuilt parent's immediate children are all present in the update, even
/// when reused. Missing child roots have been clipped out, hidden or removed.
/// Descendants of an intact reused child keep their previous index entries.
fn retired_subtree_ids(
    previous: &HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    updated: &HashMap<NodeId, Arc<RetainedPaintSubtree>>,
) -> Vec<NodeId> {
    let mut retired = Vec::new();
    let append_missing = |subtree: &RetainedPaintSubtree, retired: &mut Vec<NodeId>| {
        subtree.child_coverage.for_each_child(|child| {
            if !updated.contains_key(&child) {
                retired.push(child);
            }
        });
    };
    for (id, subtree) in updated {
        if let Some(old) = previous.get(id)
            && !Arc::ptr_eq(old, subtree)
        {
            append_missing(old, &mut retired);
        }
    }
    let mut index = 0;
    while let Some(id) = retired.get(index) {
        if let Some(old) = previous.get(id) {
            append_missing(old, &mut retired);
        }
        index += 1;
    }
    retired
}

/// The areas painted before and after by every subtree whose group effects
/// changed, or which started or stopped clipping its children.
fn changed_group_bounds<'a>(
    previous: &'a HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    next: &'a HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    surface: DamageRect,
) -> impl Iterator<Item = DamageRect> + 'a {
    fn group(id: NodeId, subtree: &RetainedPaintSubtree) -> Option<&DisplayPaintNode> {
        let first = subtree.commands.first()?;
        (first.node.id == id
            && matches!(
                first.kind,
                DisplayPaintCommandKind::PushCompositingLayer
                    | DisplayPaintCommandKind::PushFilterLayer
            ))
        .then(|| &*first.node)
    }
    fn same_effects(left: &DisplayPaintNode, right: &DisplayPaintNode) -> bool {
        let (left, right) = (&left.style, &right.style);
        left.opacity == right.opacity
            && left.mix_blend_mode == right.mix_blend_mode
            && left.mask_image == right.mask_image
            && left.filter == right.filter
            && left.material == right.material
    }
    next.iter()
        .filter_map(move |(id, subtree)| {
            let old = previous.get(id)?;
            if Arc::ptr_eq(old, subtree) {
                return None;
            }
            let (before, after) = (group(*id, old), group(*id, subtree));
            let same = match (before, after) {
                (None, None) => true,
                (Some(before), Some(after)) => same_effects(before, after),
                _ => false,
            };
            let clip_changed = old.clips_children != subtree.clips_children;
            if same && !clip_changed {
                return None;
            }
            // Scroll content is bounded in content space. A changed entry
            // damages its whole viewport, but an empty box has no entry.
            let painted = before.or(after).or_else(|| {
                let first = old.commands.first().or(subtree.commands.first())?;
                Some(&*first.node)
            });
            if let Some(node) = painted.filter(|node| node.in_scroll_content) {
                if clip_changed {
                    return Some([Some(surface), None]);
                }
                let empty = node.layout.width <= 0.0 || node.layout.height <= 0.0;
                return Some([empty.then_some(surface), None]);
            }
            Some([old, subtree].map(|subtree| subtree.command_span.map(|span| span.bounds)))
        })
        .flatten()
        .flatten()
        .filter(|bounds| bounds.width > 0 && bounds.height > 0)
}

/// The previous and next viewports of every retained scroll owner whose
/// subtree was rebuilt, appeared, or disappeared. A rebuilt owner may have
/// moved, scrolled, or changed geometry inside its content; a reused owner
/// replays its content unchanged at the same anchor.
fn changed_scroll_viewports<'a>(
    previous: &'a HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    next: &'a HashMap<NodeId, Arc<RetainedPaintSubtree>>,
    retired: &'a [NodeId],
) -> impl Iterator<Item = DamageRect> + 'a {
    let changed = next.iter().flat_map(move |(id, subtree)| {
        let old = previous.get(id);
        let same = old.is_some_and(|old| Arc::ptr_eq(old, subtree));
        [
            old.and_then(|old| old.scroll_viewport),
            subtree.scroll_viewport,
        ]
        .into_iter()
        .flatten()
        .filter(move |_| !same)
    });
    changed.chain(
        retired
            .iter()
            .filter_map(|id| previous.get(id)?.scroll_viewport),
    )
}

//! Drives the painted-rect layout animation from each frame's layout changes.
//!
//! Layout runs once at the final state; the animator moves each changed
//! node's painted box from its previous on-screen rect. Samples are written
//! onto the retained tree as paint geometry, so animation-only frames stay on
//! the retained path without another Taffy pass.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mesh_core_animation::Easing;
use mesh_core_animation::layout::LayoutTiming;
use mesh_core_elements::style::{BlendMode, Display, Position, VisualFilter};
use mesh_core_elements::{
    ControlPart, FrameSnapshot, LayoutChange, LayoutRect, NodeId, PopoverPlacement, Prop,
    TransitionProperties, WidgetNode, for_each_node_at_paths_mut,
};
use mesh_core_theme::Theme;

use super::rendering::lifecycle_node_by_id_mut;
use super::{ComponentDirtyFlags, FrontendSurfaceComponent};

const FALLBACK_DURATION: Duration = Duration::from_millis(250);
const FALLBACK_EASING: Easing = Easing::CubicBezier(0.2, 0.0, 0.0, 1.0);

/// Why this frame's layout changes land at once instead of animating.
fn snap_reason(component: &FrontendSurfaceComponent, style_geometry_sampled: bool) -> bool {
    // A style animation that moves layout (font-size, keyframes) already
    // changes geometry every frame; interpolating it again would fight it.
    style_geometry_sampled
        // After a reset there is no on-screen frame to animate from.
        || component.last_frame_snapshot.is_none()
        || component.surface_entering
        || component.surface_exiting
        || component.motion_policy.reduced_motion
}

/// A sampled rect with its edges on device pixels. A frame whose samples
/// land on the pixels already painted then changes no node, so a short glide
/// (a meter moving two pixels) paints two frames instead of one per refresh.
fn snap_to_device_pixels(rect: LayoutRect, scale: f32) -> LayoutRect {
    let snap = |value: f32| (value * scale).round() / scale;
    let (left, top) = (snap(rect.x), snap(rect.y));
    LayoutRect {
        x: left,
        y: top,
        width: (snap(rect.x + rect.width) - left).max(0.0),
        height: (snap(rect.y + rect.height) - top).max(0.0),
    }
}

#[derive(Clone, Copy)]
struct PaintedBox {
    rect: Option<LayoutRect>,
    rigid: bool,
}

/// Collapse only exact translations *after* pixel snapping. Fractional
/// scale, a retarget, or an independently resizing child can break a group
/// on any frame. Each track keeps its own timing and popup envelope.
fn paint_translated_subtrees(
    tree: &mut WidgetNode,
    snapshot: &FrameSnapshot,
    boxes: &mut HashMap<NodeId, PaintedBox>,
    painted: &mut Vec<NodeId>,
) -> Option<()> {
    let nodes = snapshot.live_nodes(tree, boxes.keys(), || {
        mesh_core_elements::frame_work::visit(
            mesh_core_elements::frame_work::Pass::AnimationLookup,
        );
    })?;
    if nodes.len() != boxes.len() {
        return None;
    }
    for &(_, node) in nodes.iter().rev() {
        let Some(rect) = boxes[&node.id].rect else {
            continue;
        };
        let (dx, dy) = (rect.x - node.layout.x, rect.y - node.layout.y);
        if rect.width == node.layout.width
            && rect.height == node.layout.height
            && (dx != 0.0 || dy != 0.0)
            && node.children.iter().all(|child| {
                child.computed_style.position != Position::Fixed
                    && boxes.get(&child.id).is_some_and(|sample| {
                        sample.rigid
                            && sample.rect.is_some_and(|child_rect| {
                                child_rect.x == child.layout.x + dx
                                    && child_rect.y == child.layout.y + dy
                                    && child_rect.x - child.layout.x == dx
                                    && child_rect.y - child.layout.y == dy
                            })
                    })
            })
        {
            boxes.get_mut(&node.id).unwrap().rigid = true;
        }
    }

    let mut group: Option<&[usize]> = None;
    let mut writes = Vec::new();
    for (path, node) in nodes {
        let sample = boxes.get_mut(&node.id).unwrap();
        if group.is_some_and(|root| path.starts_with(root)) {
            sample.rect = None;
            sample.rigid = false;
        } else {
            sample.rect = sample.rect.filter(|rect| *rect != node.layout);
            sample.rigid &= !node.children.is_empty();
            group = sample.rigid.then_some(path);
        }
        if node.paint_geometry != sample.rect || node.translate_paint_children != sample.rigid {
            writes.push(path);
        }
    }
    for_each_node_at_paths_mut(tree, &writes, |_, node| {
        let sample = boxes[&node.id];
        node.paint_geometry = sample.rect;
        node.translate_paint_children = sample.rigid;
        painted.push(node.id);
    });
    Some(())
}

fn unlayered_parent(node: &WidgetNode) -> bool {
    let style = &node.computed_style;
    !mesh_core_elements::node_clips_children(node)
        && node.open_motion().is_none()
        && style.transform.is_translation_only()
        && style.opacity == 1.0
        && style.mix_blend_mode == BlendMode::Normal
        && style.mask_image.is_none()
        && style.filter == VisualFilter::NONE
        && style.backdrop_filter == VisualFilter::NONE
}

/// How long after input a surface's layout changes still count as a
/// response to it.
const INTERACTION_WINDOW: Duration = Duration::from_secs(1);
/// Largest edge movement, in logical pixels, an unattended change lands
/// without animating.
const AMBIENT_SNAP_DISTANCE: f32 = 8.0;

/// Whether no edge of any changed box moves as far as
/// [`AMBIENT_SNAP_DISTANCE`]. A meter following a polled value moves a few
/// pixels every poll; gliding each of those presents a run of frames nobody
/// is watching for.
fn moves_only_slightly(changes: &[LayoutChange]) -> bool {
    changes.iter().all(|change| {
        let (before, after) = (change.before, change.after);
        [
            before.x - after.x,
            before.y - after.y,
            (before.x + before.width) - (after.x + after.width),
            (before.y + before.height) - (after.y + after.height),
        ]
        .into_iter()
        .all(|delta| delta.abs() < AMBIENT_SNAP_DISTANCE)
    })
}

fn center(rect: LayoutRect) -> (f32, f32) {
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn centered_on(rect: LayoutRect, (cx, cy): (f32, f32)) -> LayoutRect {
    LayoutRect {
        x: cx - rect.width / 2.0,
        y: cy - rect.height / 2.0,
        ..rect
    }
}

impl FrontendSurfaceComponent {
    /// Pointer-driven geometry follows the pointer exactly.
    fn direct_manipulation_active(&self) -> bool {
        self.gesture_capture.is_some()
            || self.active_slider_id.is_some()
            || self.active_scrollbar_drag.is_some()
            || self.selection.as_ref().is_some_and(|selection| selection.dragging)
            || self
                .pointer_down_target
                .as_ref()
                .is_some_and(|pressed| pressed.dragged)
    }

    /// Start, retarget or snap layout animations for this frame's layout
    /// changes, then write every changed painted rect onto `tree`. Returns the
    /// nodes whose painted geometry changed this frame.
    pub(super) fn advance_layout_animation(
        &mut self,
        tree: &mut WidgetNode,
        theme: &Theme,
        style_geometry_sampled: bool,
        now: Instant,
    ) -> Vec<NodeId> {
        let animating_before: Vec<NodeId> = self.layout_animator.animating_ids().collect();
        let painted = self.advance_layout_tracks(tree, theme, style_geometry_sampled, now);
        // A track can end without changing its node's painted rect: its last
        // samples snap onto the final layout, or a snap removes it. Its
        // envelope still ends, and a promoted popup sized to that envelope
        // shrinks back only when it is told. This stays apart from `painted`,
        // which the retained sync treats as paint-only geometry moves.
        self.ended_layout_tracks.extend(
            animating_before
                .into_iter()
                .filter(|id| !self.layout_animator.contains(*id)),
        );
        painted
    }

    fn advance_layout_tracks(
        &mut self,
        tree: &mut WidgetNode,
        theme: &Theme,
        style_geometry_sampled: bool,
        now: Instant,
    ) -> Vec<NodeId> {
        let mut changes = std::mem::take(&mut self.layout_state.layout_changes);
        let origin_shift = std::mem::take(&mut self.surface_origin_shift);
        if origin_shift != (0.0, 0.0) {
            let (dx, dy) = origin_shift;
            // Pure origin shifts from envelope padding moves every laid-out box
            // uniformly; running tracks already follow via
            // `layout_animation_origin_offset` and must not snap or retarget.
            changes.retain(|change| {
                (change.after.x - change.before.x - dx).abs() >= 0.01
                    || (change.after.y - change.before.y - dy).abs() >= 0.01
                    || (change.after.width - change.before.width).abs() >= 0.01
                    || (change.after.height - change.before.height).abs() >= 0.01
            });
            for change in &mut changes {
                change.before.x += dx;
                change.before.y += dy;
            }
        }
        let mut changed: Vec<NodeId> = changes.iter().map(|change| change.id).collect();
        // A resized surface follows its new size, as a drag does the pointer.
        let surface_resized = std::mem::take(&mut self.surface_resized);
        if surface_resized {
            let active: Vec<NodeId> = self.layout_animator.animating_ids().collect();
            self.layout_animator.snap(active.iter().copied());
            self.layout_animator
                .snap(changes.iter().map(|change| change.id));
            changed.extend(active);
        } else if !changes.is_empty() {
            let press_glides = std::mem::take(&mut self.slider_press_glides);
            let unattended = self
                .last_user_input
                .is_none_or(|at| now.saturating_duration_since(at) > INTERACTION_WINDOW);
            if snap_reason(self, style_geometry_sampled)
                || (unattended
                    && !press_glides
                    && self.layout_animator.is_idle()
                    && moves_only_slightly(&changes))
            {
                self.layout_animator
                    .snap(changes.iter().map(|change| change.id));
            } else if self.direct_manipulation_active() && !press_glides {
                self.follow_direct_manipulation(tree, theme, changes, now);
            } else {
                let (animated, snapped) = self.partition_layout_changes(tree, changes);
                self.layout_animator
                    .snap(snapped.iter().map(|change| change.id));
                if !animated.is_empty() {
                    let timing = self.layout_timing(tree, theme, &animated);
                    let animated = self.pin_layer_surface_origins(tree, animated);
                    let mut animated = self.pin_promoted_popover_origins(tree, animated);
                    let (ox, oy) = self.layout_animation_origin_offset;
                    if ox != 0.0 || oy != 0.0 {
                        for change in &mut animated {
                            change.before.x -= ox;
                            change.before.y -= oy;
                            change.after.x -= ox;
                            change.after.y -= oy;
                        }
                    }
                    self.layout_animator.start(&animated, timing, now);
                }
            }
        }
        // A node snapped while it was animating keeps the painted rect its last
        // sample wrote; it must paint its layout again, or it stays drawn at
        // the old place (stale copies of a dragged card, a seek thumb behind
        // its track).
        let mut painted = Vec::new();
        for id in changed {
            if self.layout_animator.contains(id) {
                continue;
            }
            if let Some(node) =
                lifecycle_node_by_id_mut(tree, self.last_frame_snapshot.as_ref(), id)
                && node.paint_geometry.take().is_some()
            {
                node.translate_paint_children = false;
                painted.push(id);
            }
        }
        if self.layout_animator.is_idle() {
            self.layout_animation_origin_offset = (0.0, 0.0);
            return painted;
        }
        let samples = self.layout_animator.sample(now);
        painted.reserve(samples.len());
        let scale = self.paint_scale.max(f32::EPSILON);
        let (ox, oy) = self.layout_animation_origin_offset;
        let mut boxes: HashMap<_, _> = samples
            .into_iter()
            .map(|sample| {
                let rect = sample.rect.map(|mut rect| {
                    rect.x += ox;
                    rect.y += oy;
                    snap_to_device_pixels(rect, scale)
                });
                (sample.id, PaintedBox { rect, rigid: false })
            })
            .collect();
        let snapshot = self.last_frame_snapshot.as_ref();
        if boxes.len() < 2
            || snapshot
                .and_then(|frame| paint_translated_subtrees(tree, frame, &mut boxes, &mut painted))
                .is_none()
        {
            // Previous paths may no longer be valid after a keyed reorder.
            for (id, sample) in boxes {
                let Some(node) = lifecycle_node_by_id_mut(tree, snapshot, id) else {
                    continue;
                };
                let rect = sample.rect.filter(|rect| *rect != node.layout);
                if node.paint_geometry != rect || node.translate_paint_children {
                    node.paint_geometry = rect;
                    node.translate_paint_children = false;
                    painted.push(id);
                }
            }
        }
        if self.layout_animator.is_animating() {
            self.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
        } else if self.layout_animator.is_idle() {
            self.layout_animation_origin_offset = (0.0, 0.0);
        }
        painted
    }

    /// Damage a rigid subtree at its previous and current command bounds
    /// when no ancestor clips or composites them. Keep the unmoved parent
    /// for other changes, or the whole surface for stale or root paths.
    pub(super) fn layout_motion_anchor_chains(
        &self,
        tree: &WidgetNode,
        moved: &[NodeId],
    ) -> Option<Vec<Vec<NodeId>>> {
        let snapshot = self.last_frame_snapshot.as_ref()?;
        let mut paths = moved
            .iter()
            .map(|id| snapshot.node_path(*id).map(|path| (path, *id)))
            .collect::<Option<Vec<_>>>()?;
        paths.sort_unstable();
        let mut chains: Vec<Vec<NodeId>> = Vec::new();
        let mut topmost: Option<&[usize]> = None;
        for (path, id) in paths {
            if topmost.is_some_and(|top| path.starts_with(top)) {
                continue;
            }
            topmost = Some(path);
            let (last, parent) = path.split_last()?;
            let mut node = tree;
            let mut chain = Vec::with_capacity(path.len() + 1);
            let mut plain = unlayered_parent(node);
            chain.push(node.id);
            for &index in parent {
                node = node.children.get(index)?;
                plain &= unlayered_parent(node);
                chain.push(node.id);
            }
            // Snapshot paths describe the previous frame's structure.
            let moved_root = node.children.get(*last)?;
            if moved_root.id != id {
                return None;
            }
            if plain
                && moved_root.translate_paint_children
                && self
                    .retained_display_list
                    .painted_subtree_bounds(id)
                    .is_some()
            {
                chain.push(id);
            }
            if chains.last() != Some(&chain) {
                chains.push(chain);
            }
        }
        Some(chains)
    }

    /// Geometry a drag moves follows the pointer at once. A thumb that also
    /// resizes for the pressed state resizes about its final centre, and
    /// keeps resizing there while the drag moves it.
    fn follow_direct_manipulation(
        &mut self,
        tree: &WidgetNode,
        theme: &Theme,
        changes: Vec<LayoutChange>,
        now: Instant,
    ) {
        let mut resized = Vec::new();
        for change in changes {
            let size_changed = change.before.width != change.after.width
                || change.before.height != change.after.height;
            let part = tree.find(change.id).is_some_and(|node| {
                matches!(
                    node.control_part(),
                    Some(ControlPart::SliderThumb | ControlPart::SwitchThumb)
                )
            });
            if part && size_changed {
                let current = self
                    .layout_animator
                    .current(change.id, now)
                    .unwrap_or(change.before);
                resized.push(LayoutChange {
                    before: centered_on(current, center(change.after)),
                    ..change
                });
            } else if part && self.layout_animator.contains(change.id) {
                self.layout_animator.recentre(change.id, center(change.after));
            } else {
                self.layout_animator.snap([change.id]);
            }
        }
        if !resized.is_empty() {
            let timing = self.layout_timing(tree, theme, &resized);
            self.layout_animator.start(&resized, timing, now);
        }
    }

    /// Changes that animate, and those that land at once: synthetic surface
    /// wrappers, windowed list spacers and everything their window moves, and
    /// subtrees of child surfaces that are entering or exiting.
    fn partition_layout_changes(
        &self,
        tree: &WidgetNode,
        changes: Vec<LayoutChange>,
    ) -> (Vec<LayoutChange>, Vec<LayoutChange>) {
        let surface_wrapper_id = (tree.tag == "surface").then_some(tree.id);
        let Some(snapshot) = self.last_frame_snapshot.as_ref() else {
            return changes
                .into_iter()
                .partition(|change| Some(change.id) != surface_wrapper_id);
        };
        let mut excluded: Vec<Vec<usize>> = Vec::new();
        for change in &changes {
            let Some(path) = snapshot.node_path(change.id) else {
                continue;
            };
            if snapshot
                .node_by_id(change.id)
                .is_some_and(|node| node.attributes().get(Prop::DataMeshVirtualList).is_some())
            {
                excluded.push(path[..path.len().saturating_sub(1)].to_vec());
            }
        }
        for key in self.entering_child_keys.iter().chain(&self.closing_child_keys) {
            if let Some(path) =
                snapshot.node_path(crate::runtime_node_id_for_key(key))
            {
                excluded.push(path.to_vec());
            }
        }
        changes.into_iter().partition(|change| {
            Some(change.id) != surface_wrapper_id
                && !snapshot.node_path(change.id).is_some_and(|path| {
                    excluded
                        .iter()
                        .any(|prefix| path.len() >= prefix.len() && path.starts_with(prefix))
                })
        })
    }

    /// One timing for the whole change: the box-geometry `transition` entry
    /// of the topmost changed node, or the theme's medium standard motion.
    /// A slider's value glide falls back to its lead's entry (the thumb's
    /// `margin` glide) and then to the theme's short motion. An authored
    /// `transition: none` on the topmost node lands the change at once.
    fn layout_timing(&self, tree: &WidgetNode, theme: &Theme, changes: &[LayoutChange]) -> LayoutTiming {
        let depth = |id: NodeId| {
            self.last_frame_snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.node_path(id))
                .map_or(usize::MAX, <[usize]>::len)
        };
        let topmost = changes
            .iter()
            .map(|change| change.id)
            .min_by_key(|&id| depth(id))
            .and_then(|id| tree.find(id));
        let geometry = TransitionProperties::box_geometry();
        let geometry_entry = |node: &WidgetNode| {
            node.computed_style
                .transitions
                .iter()
                .rev()
                .find(|entry| !entry.properties.intersection(geometry).is_empty())
                .copied()
        };
        if topmost.is_some_and(|node| {
            let source = node.computed_style.transition_longhands.as_ref();
            source.is_some_and(|source| source.is_none())
        }) {
            return LayoutTiming {
                duration: Duration::ZERO,
                delay: Duration::ZERO,
                easing: Easing::Linear,
            };
        }
        let slider = topmost.is_some_and(|node| is_slider_part(node.control_part()));
        let authored = topmost.and_then(geometry_entry).or_else(|| {
            slider
                .then(|| {
                    changes
                        .iter()
                        .filter_map(|change| tree.find(change.id))
                        .filter(|node| node.control_part() == Some(ControlPart::SliderLead))
                        .find_map(geometry_entry)
                })
                .flatten()
        });
        match authored {
            Some(entry) => LayoutTiming {
                duration: Duration::from_millis(u64::from(entry.duration_ms)),
                delay: Duration::from_millis(u64::from(entry.delay_ms)),
                easing: entry.easing.into(),
            },
            None if slider => theme_layout_timing(theme, "var(--animation-duration-short)"),
            None => theme_layout_timing(theme, "var(--animation-duration-medium)"),
        }
    }
}

fn is_slider_part(part: Option<ControlPart>) -> bool {
    matches!(
        part,
        Some(
            ControlPart::SliderTrack
                | ControlPart::SliderFill
                | ControlPart::SliderThumb
                | ControlPart::SliderRail
                | ControlPart::SliderLead
                | ControlPart::SliderAnchor
        )
    )
}

/// The theme's `duration` token with `--animation-curves-bezier-standard`.
pub(super) fn theme_layout_timing(theme: &Theme, duration: &str) -> LayoutTiming {
    let duration = theme
        .resolve_token_references(duration)
        .ok()
        .and_then(|value| parse_duration(&value))
        .unwrap_or(FALLBACK_DURATION);
    let easing = theme
        .resolve_token_references("var(--animation-curves-bezier-standard)")
        .ok()
        .and_then(|value| mesh_core_component::style::parse_easing(&value))
        .map_or(FALLBACK_EASING, Easing::from);
    LayoutTiming::new(duration, easing)
}

fn parse_duration(value: &str) -> Option<Duration> {
    let value = value.trim();
    let millis = if let Some(ms) = value.strip_suffix("ms") {
        ms.trim().parse::<f32>().ok()?
    } else if let Some(seconds) = value.strip_suffix('s') {
        seconds.trim().parse::<f32>().ok()? * 1000.0
    } else {
        value.parse::<f32>().ok()?
    };
    (millis.is_finite() && millis >= 0.0)
        .then(|| Duration::from_micros((f64::from(millis) * 1000.0).round() as u64))
}

impl FrontendSurfaceComponent {
    /// Express a non-spanning layer surface's previous content in its resized
    /// layout coordinates. A centered top/bottom drawer or end-anchored side/
    /// bottom layer moves its top-left buffer origin on screen by the anchor's
    /// share of `(after - before)` when its measured root size changes;
    /// shifting `before` (and any active mid-flight tracks) across the visible
    /// root subtree makes the animation start at the exact pre-resize screen
    /// pixels without an off-center jump.
    fn pin_layer_surface_origins(
        &mut self,
        tree: &WidgetNode,
        mut changes: Vec<LayoutChange>,
    ) -> Vec<LayoutChange> {
        use mesh_core_elements::Dimension;
        use mesh_core_wayland::{Edge, SurfaceRole};
        if self.surface_layout.role != SurfaceRole::Layer
            || self.popup_promoted
            || self.surface_fills_output
        {
            return changes;
        }
        let Some(root) = (if tree.tag == "surface" {
            tree.children.first()
        } else {
            Some(tree)
        }) else {
            return changes;
        };
        let Some(root_change) = changes.iter().find(|change| change.id == root.id) else {
            return changes;
        };
        let fills_output = matches!(self.surface_layout.edge, Edge::Top | Edge::Bottom)
            && matches!(root.computed_style.height, Dimension::Percent(p) if p >= 100.0);
        if fills_output {
            return changes;
        }
        let spans_width = matches!(self.surface_layout.edge, Edge::Top | Edge::Bottom)
            && match root.computed_style.width {
                Dimension::Auto => true,
                Dimension::Percent(p) => p >= 100.0,
                _ => false,
            };
        let spans_height = self.surface_spans_height;
        let before_x = if spans_width {
            0.0
        } else {
            match self.surface_layout.edge {
                Edge::Top | Edge::Bottom => 0.5,
                Edge::Right | Edge::TopRight | Edge::BottomRight => 1.0,
                _ => 0.0,
            }
        };
        let before_y = if spans_height {
            0.0
        } else {
            match self.surface_layout.edge {
                Edge::Bottom | Edge::BottomLeft | Edge::BottomRight => 1.0,
                Edge::Left | Edge::Right if self.surface_layout.center => 0.5,
                _ => 0.0,
            }
        };
        let dx = (root_change.after.width - root_change.before.width) * before_x;
        let dy = (root_change.after.height - root_change.before.height) * before_y;
        if dx.abs() < 0.01 && dy.abs() < 0.01 {
            return changes;
        }
        self.surface_envelope_reserve = None;
        let mut subtree = HashMap::new();
        collect_visible_layouts(root, &mut subtree);
        if let Some(snapshot) = self.last_frame_snapshot.as_ref() {
            subtree.retain(|id, _| snapshot.node_by_id(*id).is_some());
        }
        for id in subtree.keys() {
            self.layout_animator.translate(*id, (dx, dy));
        }
        for change in &mut changes {
            if subtree.remove(&change.id).is_some() {
                change.before.x += dx;
                change.before.y += dy;
            }
        }
        changes.extend(subtree.into_iter().map(|(id, layout)| LayoutChange {
            id,
            before: LayoutRect {
                x: layout.x + dx,
                y: layout.y + dy,
                ..layout
            },
            after: layout,
        }));
        changes
    }

    /// Express each promoted popup's previous content in its new layout
    /// coordinates. A popup is placed by its anchor and gravity, not by its
    /// position in the parent tree, so resizing it moves its content on
    /// screen by the gravity's share of the size change. Shifting the start
    /// rects of the popup and of every descendant by that amount makes the
    /// animation begin exactly where the old content was.
    fn pin_promoted_popover_origins(
        &mut self,
        tree: &WidgetNode,
        mut changes: Vec<LayoutChange>,
    ) -> Vec<LayoutChange> {
        let mut shifts = Vec::new();
        for change in &changes {
            // The promoted wrapper is collapsed to 0×0. The popover itself
            // owns the placement, content bounds and animation envelope.
            let Some(node) = tree.find(change.id).filter(|node| {
                node.is_popover() && (node.is_popover_open() || node.id == tree.id)
            }) else {
                continue;
            };
            let gravity = PopoverPlacement::from_node(node)
                .map(|placement| placement.gravity)
                .unwrap_or_default();
            let (before_x, before_y) = gravity.extent_before_anchor();
            let shift = (
                change.after.x - change.before.x
                    + (change.after.width - change.before.width) * before_x,
                change.after.y - change.before.y
                    + (change.after.height - change.before.height) * before_y,
            );
            if shift != (0.0, 0.0) {
                shifts.push((change.id, shift));
            }
        }
        for (popover, (dx, dy)) in shifts {
            let Some(node) = tree.find(popover) else {
                continue;
            };
            let mut subtree = HashMap::new();
            collect_visible_layouts(node, &mut subtree);
            // Content that first appears with the new layout had no previous
            // place on screen; it lands where it is laid out.
            if let Some(snapshot) = self.last_frame_snapshot.as_ref() {
                subtree.retain(|id, _| snapshot.node_by_id(*id).is_some());
            }
            // A retarget starts from the active sample instead of `before`.
            // Move that sample into the new surface's coordinates as well.
            for id in subtree.keys() {
                self.layout_animator.translate(*id, (dx, dy));
            }
            for change in &mut changes {
                if subtree.remove(&change.id).is_some() {
                    change.before.x += dx;
                    change.before.y += dy;
                }
            }
            changes.extend(subtree.into_iter().map(|(id, layout)| LayoutChange {
                id,
                before: LayoutRect {
                    x: layout.x + dx,
                    y: layout.y + dy,
                    ..layout
                },
                after: layout,
            }));
        }
        changes
    }
}

fn collect_visible_layouts(node: &WidgetNode, layouts: &mut HashMap<NodeId, LayoutRect>) {
    if node.computed_style.display == Display::None {
        return;
    }
    layouts.insert(node.id, node.layout);
    for child in &node.children {
        if !child.is_promoted_popover() && !child.is_promoted_window() && !child.is_popover() {
            collect_visible_layouts(child, layouts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_rigid_subtree_inherits_its_parents_paint_offset() {
        let mut tree = WidgetNode::new("column");
        tree.id = 1;
        tree.layout.y = 90.0;
        let mut row = WidgetNode::new("row");
        row.id = 2;
        row.layout.y = 100.0;
        let mut label = WidgetNode::new("text");
        label.id = 3;
        label.layout.y = 110.0;
        row.children.push(label);
        tree.children.push(row);
        let snapshot = FrameSnapshot::complete(&tree, 1, None).unwrap();
        let apply = |tree: &mut WidgetNode, label_offset: f32| {
            let mut boxes = HashMap::new();
            for node in [&*tree, &tree.children[0], &tree.children[0].children[0]] {
                let mut rect = node.layout;
                rect.y += if node.id == 3 { label_offset } else { -40.0 };
                boxes.insert(
                    node.id,
                    PaintedBox {
                        rect: Some(rect),
                        rigid: false,
                    },
                );
            }
            let mut painted = Vec::new();
            paint_translated_subtrees(tree, &snapshot, &mut boxes, &mut painted).unwrap();
            painted
        };
        assert_eq!(apply(&mut tree, -40.0), [1]);
        assert_eq!(tree.child_paint_offset(), (0.0, -40.0));
        assert_eq!(tree.children[0].paint_geometry, None);
        assert_eq!(tree.children[0].children[0].paint_geometry, None);
        assert!(apply(&mut tree, -40.0).is_empty());

        assert_eq!(apply(&mut tree, -39.5), [1, 2, 3]);
        assert!(!tree.translate_paint_children);
        assert_eq!(tree.children[0].children[0].paint_layout().y, 70.5);
        assert_eq!(apply(&mut tree, -40.0), [1, 2, 3]);
        tree.children[0].computed_style.position = Position::Fixed;
        assert_eq!(apply(&mut tree, -40.0), [1, 2]);
        assert!(!tree.translate_paint_children);
        assert_eq!(tree.children[0].child_paint_offset(), (0.0, -40.0));
    }

    #[test]
    fn durations_parse_like_css_times() {
        assert_eq!(parse_duration("280"), Some(Duration::from_millis(280)));
        assert_eq!(parse_duration("280ms"), Some(Duration::from_millis(280)));
        assert_eq!(parse_duration("0.3s"), Some(Duration::from_millis(300)));
        assert_eq!(parse_duration("fast"), None);
    }

    #[test]
    fn samples_snap_edges_to_device_pixels() {
        let rect = LayoutRect {
            x: 10.3,
            y: 4.0,
            width: 100.4,
            height: 4.0,
        };
        assert_eq!(
            snap_to_device_pixels(rect, 1.0),
            LayoutRect {
                x: 10.0,
                y: 4.0,
                width: 101.0,
                height: 4.0,
            }
        );
        assert_eq!(
            snap_to_device_pixels(rect, 2.0),
            LayoutRect {
                x: 10.5,
                y: 4.0,
                width: 100.0,
                height: 4.0,
            }
        );
    }
}

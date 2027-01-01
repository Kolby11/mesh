mod overflow_cache;
pub use overflow_cache::RetainedOverflow;

use super::*;
use mesh_core_elements::NodeId;
use std::collections::HashMap;

pub fn find_scrollable_at(node: &WidgetNode, x: f32, y: f32) -> Option<NodeId> {
    find_scrollable_at_with_limits(node, x, y).map(|hit| hit.node_id)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollableHit {
    pub node_id: NodeId,
    pub max_x: f32,
    pub max_y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarAxis {
    Horizontal,
    Vertical,
}

/// Logical geometry for a painted scrollbar under the pointer. The renderer
/// paints a narrow six-pixel bar; hit testing adds a small inward slop so the
/// thumb remains practical to grab without changing its visual weight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarHit {
    pub node_id: NodeId,
    pub axis: ScrollbarAxis,
    /// Pointer coordinate projected onto the scrollbar's transformed main axis.
    /// For an untransformed node this is the screen-space x/y coordinate used
    /// by the original scrollbar interaction contract.
    pub pointer_coordinate: f32,
    pub axis_origin: (f32, f32),
    pub axis_direction: (f32, f32),
    pub track_start: f32,
    pub track_extent: f32,
    pub thumb_start: f32,
    pub thumb_extent: f32,
    pub max_scroll: f32,
    pub on_thumb: bool,
}

const SCROLLBAR_INSET: f32 = 4.0;
const SCROLLBAR_THICKNESS: f32 = 6.0;
const SCROLLBAR_MIN_THUMB: f32 = 18.0;
const SCROLLBAR_HIT_SLOP: f32 = 4.0;

pub fn find_scrollbar_at(node: &WidgetNode, x: f32, y: f32) -> Option<ScrollbarHit> {
    find_scrollbar_at_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
    )
}

pub fn find_scrollable_at_with_limits(node: &WidgetNode, x: f32, y: f32) -> Option<ScrollableHit> {
    find_scrollable_at_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
    )
}

pub fn scroll_limits(node: &WidgetNode) -> (f32, f32) {
    let scroll = node.resolved_scroll_metrics();
    (scroll.max_x, scroll.max_y)
}

/// Root-to-target node chain, inclusive of both ends, or `None` if the key is
/// absent. `[..len-1]` are the target's ancestors, outer to inner.
fn node_path_by_key<'a>(
    node: &'a WidgetNode,
    target_key: &str,
    parent: NodeEligibility,
) -> Option<Vec<&'a WidgetNode>> {
    let policy = parent.target_child(node);
    if !policy.is_visible() || policy.is_disabled() || policy.is_inert() {
        return None;
    }
    if node.mesh_key() == Some(target_key) {
        return policy.allows(InteractionTarget::Scroll).then(|| vec![node]);
    }
    for child in &node.children {
        if let Some(mut path) = node_path_by_key(child, target_key, policy) {
            path.insert(0, node);
            return Some(path);
        }
    }
    None
}

/// Accumulated on-screen offset per node along `path`, mirroring the painter:
/// `transform.translate` shifts the node's own box, scroll offset shifts its
/// children. `offsets` carries live scroll state, since tree attributes lag.
fn path_screen_transforms(
    path: &[&WidgetNode],
    offsets: &HashMap<NodeId, ScrollOffsetState>,
) -> Vec<AffineTransform> {
    let mut incoming = root_transform(0.0, 0.0);
    let mut result = Vec::with_capacity(path.len());
    for node in path {
        let screen = node_world_transform(incoming, node);
        result.push(screen);
        let scroll = offsets.get(&node.id).copied().unwrap_or_default();
        incoming = child_transform(screen, node, scroll.x, scroll.y);
    }
    result
}

/// Minimal scroll adjustments bringing `target_key` into view within each
/// scrollable ancestor on its own surface, as changed `(container_key, new_offset)` pairs.
///
/// The math mirrors the wheel handler so results compose with manual scrolling.
/// Containers settle deepest-first: adjusting an inner region moves the target,
/// then outer regions re-evaluate. Implements the CSS `scroll-into-view`
/// "nearest" rule — reveal the leading edge, then the trailing one — for the
/// target's border box grown by its scroll margin and outline.
pub fn scroll_into_view_offsets(
    root: &WidgetNode,
    target_key: &str,
    current_offsets: &HashMap<NodeId, ScrollOffsetState>,
) -> Vec<(NodeId, ScrollOffsetState)> {
    let Some(path) = node_path_by_key(root, target_key, NodeEligibility::ROOT) else {
        return Vec::new();
    };
    // The trigger's scroll position does not move content in the child surface.
    let boundary = path
        .iter()
        .rposition(|node| {
            node.is_promoted_popover()
                || node.is_promoted_window()
                || (node.is_popover() && node.is_popover_open())
        })
        .unwrap_or(0);
    let path = &path[boundary..];
    let target_idx = path.len() - 1;
    if target_idx == 0 {
        return Vec::new();
    }

    // Scrollable ancestors, deepest-first.
    let mut scrollable: Vec<usize> = (0..target_idx)
        .filter(|&i| {
            let (max_x, max_y) = scroll_limits(path[i]);
            max_x > f32::EPSILON || max_y > f32::EPSILON
        })
        .collect();
    scrollable.reverse();

    let mut offsets = current_offsets.clone();
    let mut changed = Vec::new();

    for i in scrollable {
        let container = path[i];
        let node_id = container.id;

        let screens = path_screen_transforms(path, &offsets);
        let Some(to_container) = screens[i].inverse() else {
            continue;
        };
        let target_transform = screens[target_idx];
        let target = path[target_idx];
        let pad = &container.computed_style.padding;

        // Scroll offsets are in the container's local space, so measure there:
        // a scaled or rotated container would otherwise turn screen distances
        // into overshoot or movement along the wrong axis.
        let (target_w, target_h) = (target.layout.width.max(0.0), target.layout.height.max(0.0));
        let margin = reveal_margin(target);
        let (left, top) = (-margin.left, -margin.top);
        let (right, bottom) = (target_w + margin.right, target_h + margin.bottom);
        let corners = [(left, top), (right, top), (left, bottom), (right, bottom)]
            .map(|(x, y)| {
                let (screen_x, screen_y) = target_transform.transform_point(x, y);
                to_container.transform_point(screen_x, screen_y)
            });
        let t_left = corners.iter().map(|corner| corner.0).fold(f32::INFINITY, f32::min);
        let t_top = corners.iter().map(|corner| corner.1).fold(f32::INFINITY, f32::min);
        let t_w = corners.iter().map(|corner| corner.0).fold(f32::NEG_INFINITY, f32::max) - t_left;
        let t_h = corners.iter().map(|corner| corner.1).fold(f32::NEG_INFINITY, f32::max) - t_top;
        let view_left = pad.left;
        let view_top = pad.top;
        let view_w = (container.layout.width - pad.horizontal()).max(0.0);
        let view_h = (container.layout.height - pad.vertical()).max(0.0);

        // A positive delta moves children up/left, reducing the target's
        // screen position by the same amount.
        let dx = edge_delta(t_left - view_left, (t_left + t_w) - (view_left + view_w));
        let dy = edge_delta(t_top - view_top, (t_top + t_h) - (view_top + view_h));

        let (max_x, max_y) = scroll_limits(container);
        let mut offset = offsets.get(&node_id).copied().unwrap_or_default();
        let next_x = (offset.x + dx).clamp(0.0, max_x);
        let next_y = (offset.y + dy).clamp(0.0, max_y);
        if (next_x - offset.x).abs() > f32::EPSILON || (next_y - offset.y).abs() > f32::EPSILON {
            offset.x = next_x;
            offset.y = next_y;
            offsets.insert(node_id, offset);
            changed.push((node_id, offset));
        }
    }

    changed
}

/// The area beyond the border box kept in view: `scroll-margin`, and at least
/// the extent of a drawn outline, so a focus ring is not clipped.
fn reveal_margin(node: &WidgetNode) -> mesh_core_elements::style::Edges {
    let style = &node.computed_style;
    let ring = if style.outline.width > 0.0 {
        (style.outline.width + style.outline.offset).max(0.0)
    } else {
        0.0
    };
    let mut margin = style.scroll_margin;
    for side in [
        &mut margin.top,
        &mut margin.right,
        &mut margin.bottom,
        &mut margin.left,
    ] {
        *side = side.max(ring);
    }
    margin
}

/// Minimal delta along one axis: `lead` is negative when the target sits before
/// the viewport, `trail` positive when it spills past the end. Leading edge
/// wins, matching CSS "nearest" alignment.
fn edge_delta(lead: f32, trail: f32) -> f32 {
    if lead < 0.0 {
        lead
    } else if trail > 0.0 {
        trail
    } else {
        0.0
    }
}

fn node_is_scrollable(node: &WidgetNode) -> bool {
    let (max_x, max_y) = scroll_limits(node);
    max_x > f32::EPSILON || max_y > f32::EPSILON
}

fn scrollbar_thumb_extent(raw_extent: f32, track_extent: f32, ui_scale: f32) -> f32 {
    let track_extent = track_extent.max(1.0);
    raw_extent.round().clamp(
        (SCROLLBAR_MIN_THUMB * ui_scale).min(track_extent),
        track_extent,
    )
}

/// Measure a surface's content size for the compositor.
///
/// Sizing is fully CSS-driven: the layout engine already resolved the root's
/// `width`/`height` and `min-*`/`max-*` clamps against the available space
/// (`docs/spec/03-components.md` §2). `fallback_*` applies only when the root
/// has no positive extent yet, as on a degenerate first frame.
///
/// The compiled root is a synthetic `surface` wrapper pinned to the paint-input
/// size, so its own box only echoes the input back — circular for content-sized
/// surfaces, which then stick at whatever the first paint assumed (the shipped
/// symptom: a panel permanently mapped at the 1x1 protocol clamp). For a
/// `surface` wrapper, measure the first component root instead; its layout box
/// is the single CSS-authoritative surface geometry.
pub fn measure_content_size(
    tree: &WidgetNode,
    fallback_width: u32,
    fallback_height: u32,
) -> (u32, u32) {
    let root = tree
        .tag
        .eq("surface")
        .then(|| tree.children.first())
        .flatten()
        .unwrap_or(tree);
    let (content_width, content_height) = (root.layout.width, root.layout.height);
    let width = if content_width >= 1.0 {
        content_width.ceil() as u32
    } else {
        fallback_width
    };
    let height = if content_height >= 1.0 {
        content_height.ceil() as u32
    } else {
        fallback_height
    };
    (width, height)
}

pub fn annotate_overflow_tree(
    node: &mut WidgetNode,
    scroll_offsets: &mut HashMap<NodeId, ScrollOffsetState>,
) -> Option<ContentBounds> {
    let mut children_bounds: Option<ContentBounds> = None;

    for child in &mut node.children {
        if let Some(child_bounds) = annotate_overflow_tree(child, scroll_offsets) {
            children_bounds = Some(union_bounds(children_bounds, child_bounds));
        }
    }

    annotate_overflow_node(node, scroll_offsets, children_bounds)
}

/// Annotates one node after its children and returns its propagated bounds, so
/// a caller already walking pre-order can fold this into the same traversal.
pub fn annotate_overflow_node(
    node: &mut WidgetNode,
    scroll_offsets: &mut HashMap<NodeId, ScrollOffsetState>,
    children_bounds: Option<ContentBounds>,
) -> Option<ContentBounds> {
    if node.is_render_target() {
        node.scroll_metrics = None;
        return None;
    }
    let gutter = node.computed_style.scrollbar_gutter_insets();
    let content_origin_x = node.layout.x + node.computed_style.padding.left + gutter.left;
    let content_origin_y = node.layout.y + node.computed_style.padding.top + gutter.top;
    let viewport_width = (node.layout.width
        - node.computed_style.padding.horizontal()
        - gutter.horizontal())
    .max(0.0);
    let viewport_height = (node.layout.height
        - node.computed_style.padding.vertical()
        - gutter.vertical())
    .max(0.0);

    let content_width = children_bounds
        .map(|(_, _, max_x, _)| (max_x - content_origin_x).max(0.0))
        .unwrap_or(0.0);
    let content_height = children_bounds
        .map(|(_, _, _, max_y)| (max_y - content_origin_y).max(0.0))
        .unwrap_or(0.0);

    let scrollable_x = node.computed_style.overflow_x.is_scrollable();
    let scrollable_y = node.computed_style.overflow_y.is_scrollable();
    let max_x = if scrollable_x {
        (content_width - viewport_width).max(0.0)
    } else {
        0.0
    };
    let max_y = if scrollable_y {
        (content_height - viewport_height).max(0.0)
    } else {
        0.0
    };

    // A node that scrolls on neither axis always settles at (0, 0), and every
    // reader treats a missing entry as that default — so skip the entry.
    let (offset_x, offset_y) = if scrollable_x || scrollable_y {
        let offset = scroll_offsets.entry(node.id).or_default();
        offset.x = offset.x.clamp(0.0, max_x);
        offset.y = offset.y.clamp(0.0, max_y);
        (offset.x, offset.y)
    } else {
        (0.0, 0.0)
    };

    node.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        x: offset_x,
        y: offset_y,
        max_x,
        max_y,
        content_width,
        content_height,
    });

    let own_bounds = (
        node.layout.x,
        node.layout.y,
        node.layout.x + node.layout.width.max(0.0),
        node.layout.y + node.layout.height.max(0.0),
    );
    // A promoted popover or window paints into a surface of its own.
    if node.is_promoted_popover()
        || node.is_promoted_window()
        || (node.is_popover() && !node.is_popover_open())
    {
        None
    } else if node_clips_children(node) {
        Some(own_bounds)
    } else {
        Some(union_bounds(Some(own_bounds), children_bounds.unwrap_or(own_bounds)))
    }
}

fn find_scrollable_at_affine(
    node: &WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
) -> Option<ScrollableHit> {
    if !node_admits(node, InteractionTarget::Scroll) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let inside = node_contains_with_transform(node, world, x, y);
    if !inside && node_clips_children(node) {
        return None;
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if let Some(found) = find_scrollable_at_affine(child, x, y, child_world, &child_clips) {
            return Some(found);
        }
    }
    if inside && node_is_scrollable(node) {
        let (max_x, max_y) = scroll_limits(node);
        return Some(ScrollableHit {
            node_id: node.id,
            max_x,
            max_y,
        });
    }
    None
}

fn find_scrollbar_at_affine(
    node: &WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
) -> Option<ScrollbarHit> {
    if !node_admits(node, InteractionTarget::Scroll) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let inside = node_contains_with_transform(node, world, x, y);
    if !inside && node_clips_children(node) {
        return None;
    }
    if inside && let Some(hit) = scrollbar_hit_for_node_with_transform(node, x, y, world, clips) {
        return Some(hit);
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    mesh_core_elements::children_in_paint_order(node)
        .rev()
        .find_map(|child| find_scrollbar_at_affine(child, x, y, child_world, &child_clips))
}

fn scrollbar_hit_for_node_with_transform(
    node: &WidgetNode,
    x: f32,
    y: f32,
    world: AffineTransform,
    clips: &AffineClipStack,
) -> Option<ScrollbarHit> {
    if node_has_layout_geometry(node) && !clips.intersects_rect(world, node_local_rect(node)) {
        return None;
    }

    let inverse = world.inverse()?;
    let (local_x, local_y) = inverse.transform_point(x, y);
    let scroll = node.resolved_scroll_metrics();
    let show_vertical = node.computed_style.overflow_y.always_shows_scrollbar()
        || (node
            .computed_style
            .overflow_y
            .shows_scrollbar_when_overflowing()
            && scroll.max_y > f32::EPSILON);
    let show_horizontal = node.computed_style.overflow_x.always_shows_scrollbar()
        || (node
            .computed_style
            .overflow_x
            .shows_scrollbar_when_overflowing()
            && scroll.max_x > f32::EPSILON);
    if !show_vertical && !show_horizontal {
        return None;
    }

    let width = node.layout.width.max(1.0);
    let height = node.layout.height.max(1.0);
    let thickness = node
        .computed_style
        .scrollbar_thickness()
        .unwrap_or(SCROLLBAR_THICKNESS * node.computed_style.ui_scale);
    let inset = SCROLLBAR_INSET * node.computed_style.ui_scale;
    let local_slop = SCROLLBAR_HIT_SLOP * node.computed_style.ui_scale;

    if show_vertical {
        let track_extent = (height
            - inset * 2.0
            - if show_horizontal {
                thickness + inset
            } else {
                0.0
            })
        .max(thickness);
        let track_start = inset;
        let track_cross = width - inset - thickness;
        if local_x >= track_cross - local_slop
            && local_x <= track_cross + thickness + local_slop
            && local_y >= track_start
            && local_y <= track_start + track_extent
        {
            let thumb_extent = scrollbar_thumb_extent(
                (height / scroll.content_height.max(height)) * track_extent,
                track_extent,
                node.computed_style.ui_scale,
            );
            let thumb_range = (track_extent - thumb_extent).max(0.0);
            let thumb_start = track_start
                + if scroll.max_y <= f32::EPSILON {
                    0.0
                } else {
                    (scroll.y / scroll.max_y) * thumb_range
                };
            return transformed_scrollbar_hit(
                node,
                x,
                y,
                world,
                ScrollbarAxis::Vertical,
                track_start,
                track_extent,
                thumb_start,
                thumb_extent,
                scroll.max_y,
                local_y >= thumb_start && local_y <= thumb_start + thumb_extent,
            );
        }
    }

    if show_horizontal {
        let track_extent = (width
            - inset * 2.0
            - if show_vertical {
                thickness + inset
            } else {
                0.0
            })
        .max(thickness);
        let track_start = inset;
        let track_cross = height - inset - thickness;
        if local_y >= track_cross - local_slop
            && local_y <= track_cross + thickness + local_slop
            && local_x >= track_start
            && local_x <= track_start + track_extent
        {
            let thumb_extent = scrollbar_thumb_extent(
                (width / scroll.content_width.max(width)) * track_extent,
                track_extent,
                node.computed_style.ui_scale,
            );
            let thumb_range = (track_extent - thumb_extent).max(0.0);
            let thumb_start = track_start
                + if scroll.max_x <= f32::EPSILON {
                    0.0
                } else {
                    (scroll.x / scroll.max_x) * thumb_range
                };
            return transformed_scrollbar_hit(
                node,
                x,
                y,
                world,
                ScrollbarAxis::Horizontal,
                track_start,
                track_extent,
                thumb_start,
                thumb_extent,
                scroll.max_x,
                local_x >= thumb_start && local_x <= thumb_start + thumb_extent,
            );
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn transformed_scrollbar_hit(
    node: &WidgetNode,
    x: f32,
    y: f32,
    world: AffineTransform,
    axis: ScrollbarAxis,
    local_track_start: f32,
    local_track_extent: f32,
    local_thumb_start: f32,
    local_thumb_extent: f32,
    max_scroll: f32,
    on_thumb: bool,
) -> Option<ScrollbarHit> {
    let (axis_origin, axis_vector) = match axis {
        ScrollbarAxis::Vertical => (
            world.transform_point(0.0, 0.0),
            world.transform_vector(0.0, 1.0),
        ),
        ScrollbarAxis::Horizontal => (
            world.transform_point(0.0, 0.0),
            world.transform_vector(1.0, 0.0),
        ),
    };
    let axis_scale = (axis_vector.0 * axis_vector.0 + axis_vector.1 * axis_vector.1).sqrt();
    if !axis_scale.is_finite() || axis_scale <= f32::EPSILON {
        return None;
    }
    let axis_direction = (axis_vector.0 / axis_scale, axis_vector.1 / axis_scale);
    let base_coordinate = axis_origin.0 * axis_direction.0 + axis_origin.1 * axis_direction.1;
    let pointer_coordinate = x * axis_direction.0 + y * axis_direction.1;
    Some(ScrollbarHit {
        node_id: node.id,
        axis,
        pointer_coordinate,
        axis_origin,
        axis_direction,
        track_start: base_coordinate + local_track_start * axis_scale,
        track_extent: local_track_extent * axis_scale,
        thumb_start: base_coordinate + local_thumb_start * axis_scale,
        thumb_extent: local_thumb_extent * axis_scale,
        max_scroll,
        on_thumb,
    })
}

#[cfg(test)]
mod scroll_into_view_tests {
    use super::*;
    use mesh_core_elements::WidgetNode;

    fn node(key: &str, tag: &str, x: f32, y: f32, w: f32, h: f32) -> WidgetNode {
        let mut n = WidgetNode::new(tag);
        n.set_mesh_key(key);
        n.layout.x = x;
        n.layout.y = y;
        n.layout.width = w;
        n.layout.height = h;
        n
    }

    fn scrollable(mut n: WidgetNode, max_x: f32, max_y: f32) -> WidgetNode {
        n.scroll_metrics.get_or_insert_default().max_x = max_x;
        n.scroll_metrics.get_or_insert_default().max_y = max_y;
        n
    }

    fn list_tree() -> WidgetNode {
        let item = node("root/0/0", "box", 0.0, 400.0, 100.0, 50.0);
        let mut viewport = scrollable(node("root/0", "column", 0.0, 0.0, 100.0, 200.0), 0.0, 400.0);
        viewport.children.push(item);
        let mut root = node("root", "box", 0.0, 0.0, 100.0, 200.0);
        root.children.push(viewport);
        root
    }

    #[test]
    fn scrolls_down_to_reveal_item_below_viewport() {
        let tree = list_tree();
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &HashMap::new());
        assert_eq!(updates.len(), 1);
        let (node_id, offset) = &updates[0];
        assert_eq!(*node_id, tree.children[0].id);
        assert!((offset.y - 250.0).abs() < 0.01, "got {}", offset.y);
        assert_eq!(offset.x, 0.0);
    }

    /// `scroll-margin` keeps clear space below the item; a drawn outline
    /// is kept in view even where no margin is set.
    #[test]
    fn reveal_keeps_scroll_margin_and_outline_in_view() {
        let mut tree = list_tree();
        tree.children[0].children[0].computed_style.scroll_margin.bottom = 12.0;
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &HashMap::new());
        assert!((updates[0].1.y - 262.0).abs() < 0.01, "got {}", updates[0].1.y);

        let mut tree = list_tree();
        let item = &mut tree.children[0].children[0];
        item.computed_style.outline.width = 2.0;
        item.computed_style.outline.offset = 2.0;
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &HashMap::new());
        assert!((updates[0].1.y - 254.0).abs() < 0.01, "got {}", updates[0].1.y);

        let mut current = HashMap::new();
        current.insert(tree.children[0].id, ScrollOffsetState { x: 0.0, y: 500.0 });
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &current);
        assert!((updates[0].1.y - 396.0).abs() < 0.01, "got {}", updates[0].1.y);
    }

    #[test]
    fn scrolls_up_to_reveal_item_above_current_offset() {
        let tree = list_tree();
        let mut current = HashMap::new();
        current.insert(tree.children[0].id, ScrollOffsetState { x: 0.0, y: 500.0 });
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &current);
        assert_eq!(updates.len(), 1);
        assert!(
            (updates[0].1.y - 400.0).abs() < 0.01,
            "got {}",
            updates[0].1.y
        );
    }

    #[test]
    fn no_change_when_already_visible() {
        let tree = list_tree();
        let mut current = HashMap::new();
        current.insert(tree.children[0].id, ScrollOffsetState { x: 0.0, y: 300.0 });
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &current);
        assert!(updates.is_empty());
    }

    #[test]
    fn clamps_to_scroll_max() {
        let tree = list_tree();
        let updates = scroll_into_view_offsets(&tree, "root/0/0", &HashMap::new());
        assert!(updates[0].1.y <= 400.0);
    }

    #[test]
    fn no_scrollable_ancestor_yields_no_updates() {
        let item = node("root/0", "box", 0.0, 0.0, 50.0, 50.0);
        let mut root = node("root", "box", 0.0, 0.0, 100.0, 100.0);
        root.children.push(item);
        let updates = scroll_into_view_offsets(&root, "root/0", &HashMap::new());
        assert!(updates.is_empty());
    }

    #[test]
    fn transformed_containers_scroll_by_local_distances() {
        use mesh_core_elements::style::Transform2D;

        let expected = scroll_into_view_offsets(&list_tree(), "root/0/0", &HashMap::new());
        for transform in [
            Transform2D {
                scale_x: 2.0,
                scale_y: 2.0,
                ..Transform2D::default()
            },
            Transform2D {
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: std::f32::consts::PI,
                ..Transform2D::default()
            },
            Transform2D {
                scale_x: 1.0,
                scale_y: 1.0,
                rotation: std::f32::consts::FRAC_PI_2,
                ..Transform2D::default()
            },
        ] {
            let mut tree = list_tree();
            tree.computed_style.transform = transform;
            let updates = scroll_into_view_offsets(&tree, "root/0/0", &HashMap::new());
            assert_eq!(updates.len(), 1, "{transform:?}");
            assert!(
                (updates[0].1.y - expected[0].1.y).abs() < 0.01
                    && updates[0].1.x.abs() < 0.01,
                "{transform:?}: {:?} vs {:?}",
                updates[0].1,
                expected[0].1
            );
        }
    }

    #[test]
    fn reveal_in_promoted_popover_only_scrolls_its_own_surface() {
        use mesh_core_elements::{Prop, style::Overflow};

        let mut popup = list_tree();
        let viewport = popup.children[0].id;
        popup
            .attributes
            .insert(Prop::DataMeshElement, "popover".into());
        popup.attributes.insert(Prop::Open, "true".into());
        let mut wrapper = node("wrapper", "box", 0.0, 0.0, 0.0, 0.0);
        wrapper.mark_promoted_popover();
        wrapper.attributes.insert(Prop::Hidden, "true".into());
        wrapper.children.push(popup);
        let mut owner = scrollable(node("owner", "column", 0.0, 0.0, 100.0, 50.0), 0.0, 400.0);
        owner.children.push(wrapper);
        let reveal =
            |tree: &WidgetNode| scroll_into_view_offsets(tree, "root/0/0", &HashMap::new());
        let check_reveal = |owner: &WidgetNode| {
            let updates = reveal(owner);
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].0, viewport);
            assert!((updates[0].1.y - 250.0).abs() < 0.01);
        };
        check_reveal(&owner);

        owner.layout.height = 0.0;
        owner.computed_style.overflow_y = Overflow::Hidden;
        check_reveal(&owner);
        for attr in [Prop::Hidden, Prop::Disabled, Prop::Inert] {
            owner.attributes.insert(attr, "true".into());
            assert!(reveal(&owner).is_empty(), "{attr:?}");
            owner.attributes.remove(attr);
        }
        owner.children[0].children[0]
            .attributes
            .insert(Prop::Open, "false".into());
        assert!(reveal(&owner).is_empty());
    }

    #[test]
    fn reveal_stays_blocked_inside_a_clipped_ordinary_owner() {
        let mut owner = list_tree();
        owner.layout.height = 0.0;
        owner.computed_style.overflow_y = mesh_core_elements::style::Overflow::Hidden;
        assert!(scroll_into_view_offsets(&owner, "root/0/0", &HashMap::new()).is_empty());
    }

    #[test]
    fn missing_key_yields_no_updates() {
        let tree = list_tree();
        let updates = scroll_into_view_offsets(&tree, "does/not/exist", &HashMap::new());
        assert!(updates.is_empty());
    }

    #[test]
    fn nested_containers_both_adjust() {
        let item = node("root/0/0/0", "box", 0.0, 380.0, 40.0, 20.0);
        let mut inner = scrollable(
            node("root/0/0", "column", 0.0, 300.0, 100.0, 100.0),
            0.0,
            200.0,
        );
        inner.children.push(item);
        let mut outer = scrollable(node("root/0", "column", 0.0, 0.0, 100.0, 200.0), 0.0, 400.0);
        outer.children.push(inner);
        let mut root = node("root", "box", 0.0, 0.0, 100.0, 200.0);
        root.children.push(outer);

        let outer_id = root.children[0].id;
        let inner_id = root.children[0].children[0].id;
        let updates = scroll_into_view_offsets(&root, "root/0/0/0", &HashMap::new());
        let by_id: HashMap<_, _> = updates.into_iter().collect();
        assert!(
            !by_id.contains_key(&inner_id),
            "inner should not move: {by_id:?}"
        );
        let outer = by_id.get(&outer_id).expect("outer should scroll");
        assert!((outer.y - 200.0).abs() < 0.01, "got {}", outer.y);
    }

    #[test]
    fn scrollable_hit_with_limits_matches_node_id_lookup() {
        let tree = list_tree();

        let legacy = find_scrollable_at(&tree, 10.0, 10.0);
        let fused = find_scrollable_at_with_limits(&tree, 10.0, 10.0).expect("scrollable hit");

        assert_eq!(legacy, Some(fused.node_id));
        assert_eq!(fused.node_id, tree.children[0].id);
        assert_eq!(fused.max_x, 0.0);
        assert_eq!(fused.max_y, 400.0);
    }

    #[test]
    fn a_promoted_popover_adds_nothing_to_the_scroll_extent() {
        let mut tree = list_tree();
        let annotate = |tree: &mut WidgetNode| {
            annotate_overflow_tree(tree, &mut HashMap::new());
            tree.children[0].scroll_metrics.expect("scroll metrics")
        };
        let expected = annotate(&mut tree);

        let mut panel = WidgetNode::new("box");
        panel.layout.y = 5000.0;
        panel.layout.width = 900.0;
        panel.layout.height = 600.0;
        let mut popover = WidgetNode::new("box");
        popover.layout.y = 5000.0;
        popover.mark_promoted_popover();
        popover.children.push(panel);
        tree.children[0].children.push(popover);

        assert_eq!(annotate(&mut tree), expected);
    }

    #[test]
    fn a_closed_inline_popover_contributes_no_scrollable_bounds() {
        let mut tree = list_tree();
        let annotate = |tree: &mut WidgetNode| {
            annotate_overflow_tree(tree, &mut HashMap::new());
            tree.children[0].scroll_metrics.unwrap()
        };
        let expected = annotate(&mut tree);
        for tag in ["popover", "box"] {
            let mut popup = WidgetNode::new(tag);
            if tag == "box" {
                popup.attributes.insert(mesh_core_elements::Prop::DataMeshElement, "popover".into());
            }
            popup.attributes.insert(mesh_core_elements::Prop::Open, "false".into());
            popup.layout.width = 1000.0;
            popup.layout.y = 5000.0;
            popup.layout.height = 1200.0;
            tree.children[0].children.push(popup);
            assert_eq!(annotate(&mut tree), expected);
        }
    }

    #[test]
    fn clipping_box_leaves_the_wheel_to_the_scrolling_ancestor() {
        use mesh_core_elements::style::Overflow;

        let mut tree = list_tree();
        tree.children[0].computed_style.overflow_y = Overflow::Hidden;
        let clipped_id = tree.children[0].id;
        let mut outer = node("outer", "box", 0.0, 0.0, 100.0, 100.0);
        outer.computed_style.overflow_y = Overflow::Auto;
        outer.children.push(tree);
        let outer_id = outer.id;
        let mut root = node("surface", "box", 0.0, 0.0, 100.0, 100.0);
        root.children.push(outer);
        let mut offsets = HashMap::new();
        annotate_overflow_tree(&mut root, &mut offsets);

        let clipped = &root.children[0].children[0].children[0];
        assert_eq!(clipped.id, clipped_id);
        assert_eq!(clipped.scroll_metrics.unwrap().max_y, 0.0);
        assert_eq!(find_scrollable_at(&root, 10.0, 10.0), Some(outer_id));
    }

    #[test]
    fn annotate_overflow_tree_preserves_node_scroll_offsets() {
        let mut tree = list_tree();
        tree.children[0].computed_style.overflow_y = mesh_core_elements::style::Overflow::Auto;
        let scroll_id = tree.children[0].id;
        let mut offsets = HashMap::from([(scroll_id, ScrollOffsetState { x: 0.0, y: 999.0 })]);

        annotate_overflow_tree(&mut tree, &mut offsets);

        let offset = offsets.get(&scroll_id).expect("existing offset node");
        assert_eq!(offset.x, 0.0);
        assert_eq!(offset.y, 250.0);
        let metrics = tree.children[0].scroll_metrics.expect("scroll metrics");
        assert_eq!(metrics.y, 250.0);
        assert_eq!(metrics.max_y, 250.0);
    }
}

#[cfg(test)]
mod scrollbar_tests {
    use super::*;
    use mesh_core_elements::{WidgetNode, WidgetScrollMetrics, node_transform, root_transform};

    fn node(key: &str, tag: &str, x: f32, y: f32, width: f32, height: f32) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.set_mesh_key(key);
        node.layout.x = x;
        node.layout.y = y;
        node.layout.width = width;
        node.layout.height = height;
        node
    }

    #[test]
    fn overlapping_scrollbars_hit_the_sibling_painted_on_top() {
        let mut root = node("root", "surface", 0.0, 0.0, 300.0, 200.0);
        let mut ids = Vec::new();
        for (key, z_index) in [("raised", 1), ("authored-last", 0)] {
            let mut scroll = node(key, "box", 40.0, 20.0, 100.0, 100.0);
            scroll.computed_style.z_index = z_index;
            scroll.computed_style.overflow_y = mesh_core_elements::style::Overflow::Auto;
            scroll.scroll_metrics = Some(WidgetScrollMetrics {
                max_y: 200.0,
                content_height: 300.0,
                ..Default::default()
            });
            ids.push(scroll.id);
            root.children.push(scroll);
        }

        let hit = find_scrollbar_at(&root, 132.0, 50.0).expect("vertical scrollbar hit");
        assert_eq!(hit.node_id, ids[0]);

        root.children[0].computed_style.z_index = 0;
        let hit = find_scrollbar_at(&root, 132.0, 50.0).expect("vertical scrollbar hit");
        assert_eq!(hit.node_id, ids[1]);
    }

    #[test]
    fn transformed_scrollbar_hit_uses_painted_axis_geometry() {
        let mut root = node("root", "surface", 0.0, 0.0, 300.0, 200.0);
        let mut scroll = node("scroll", "box", 40.0, 20.0, 100.0, 100.0);
        scroll.computed_style.overflow_y = mesh_core_elements::style::Overflow::Auto;
        scroll.scroll_metrics = Some(WidgetScrollMetrics {
            max_y: 200.0,
            content_height: 300.0,
            ..Default::default()
        });
        scroll.computed_style.transform.rotation = std::f32::consts::FRAC_PI_2;
        let world = node_transform(root_transform(0.0, 0.0), &scroll);
        let pointer = world.transform_point(92.0, 30.0);
        root.children.push(scroll);

        let hit = find_scrollbar_at(&root, pointer.0, pointer.1).expect("vertical scrollbar hit");
        assert_eq!(hit.axis, ScrollbarAxis::Vertical);
        assert!(hit.on_thumb);

        let (origin_x, origin_y) = world.transform_point(0.0, 0.0);
        let (vector_x, vector_y) = world.transform_vector(0.0, 1.0);
        let length = (vector_x * vector_x + vector_y * vector_y).sqrt();
        let direction = (vector_x / length, vector_y / length);
        let expected_pointer = pointer.0 * direction.0 + pointer.1 * direction.1;
        let expected_track_start =
            origin_x * direction.0 + origin_y * direction.1 + SCROLLBAR_INSET * length;
        assert!((hit.pointer_coordinate - expected_pointer).abs() < 0.001);
        assert!((hit.track_start - expected_track_start).abs() < 0.001);
        assert_eq!(hit.axis_direction, direction);
    }
}

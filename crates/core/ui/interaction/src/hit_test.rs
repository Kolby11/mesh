use super::*;
use mesh_core_elements::Prop;
use mesh_core_elements::style::{Cursor, PointerEvents, TooltipAnchor};
use mesh_core_elements::{HandlerTarget, NodeState};
use std::sync::Arc;
#[derive(Debug, Clone, PartialEq)]
pub struct PointerHit {
    pub path: Vec<String>,
    pub tooltip: Option<(String, String)>,
    pub bounds: ContentBounds,
}

#[derive(Debug, Clone, Copy)]
pub struct PointerPressNode<'a> {
    pub key: &'a str,
    pub node: &'a WidgetNode,
    pub bounds: ContentBounds,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PointerPressHit<'a> {
    pub target: Option<PointerPressNode<'a>>,
    pub focusable: Option<PointerPressNode<'a>>,
}

#[derive(Debug, Clone, Copy)]
pub struct PointerEventHandlerHit<'a> {
    pub key: &'a str,
    pub node: &'a WidgetNode,
    pub bounds: ContentBounds,
}

/// Deepest visible node under a point, including non-interactive and synthetic
/// ones so the debug element picker can inspect everything painted.
#[derive(Debug, Clone, Copy)]
pub struct InspectHit<'a> {
    pub node: &'a WidgetNode,
    pub bounds: ContentBounds,
}

/// Painted extents retained from the last display-list build. A hit test that
/// holds one skips a subtree when the point lies outside everything the
/// subtree paints, instead of visiting every descendant.
pub trait PaintedExtents {
    /// Surface-space bounds of everything `id`'s subtree painted, or `None`
    /// when the node was not painted or is unknown. For a node below a
    /// retained scroll owner, bounds are in the owner's unscrolled content
    /// space.
    fn subtree_bounds(&self, id: mesh_core_elements::NodeId) -> Option<ContentBounds>;

    /// Whether `id` replays its content at its scroll offset, which makes the
    /// bounds of everything below it content-space.
    fn is_retained_scroll_owner(&self, id: mesh_core_elements::NodeId) -> bool;
}

/// Slack for the display list's integer rounding of painted bounds.
const EXTENT_SLOP: f32 = 1.0;

#[derive(Clone, Copy)]
struct Prune<'a> {
    extents: &'a dyn PaintedExtents,
    /// Added to a surface point to put it in the space of the bounds below the
    /// current node: the summed scroll of retained owners above it.
    shift: (f32, f32),
}

impl<'a> Prune<'a> {
    fn new(extents: &'a dyn PaintedExtents) -> Self {
        Self {
            extents,
            shift: (0.0, 0.0),
        }
    }

    /// Pruning state for `node`'s children. A scrolling node that does not
    /// replay its content bakes the offset current at build time into the
    /// bounds below it, so a live offset can disagree with them and nothing
    /// beneath it is pruned.
    fn below(mut self, node: &WidgetNode) -> Option<Self> {
        let scroll = node.resolved_scroll_metrics();
        if self.extents.is_retained_scroll_owner(node.id) {
            self.shift.0 += scroll.x;
            self.shift.1 += scroll.y;
        } else if scroll.x != 0.0 || scroll.y != 0.0 || scroll.max_x > 0.0 || scroll.max_y > 0.0 {
            return None;
        }
        Some(self)
    }

    fn excludes(&self, child: &WidgetNode, x: f32, y: f32) -> bool {
        let Some((left, top, right, bottom)) = self.extents.subtree_bounds(child.id) else {
            return false;
        };
        let (x, y) = (x + self.shift.0, y + self.shift.1);
        x < left - EXTENT_SLOP
            || x >= right + EXTENT_SLOP
            || y < top - EXTENT_SLOP
            || y >= bottom + EXTENT_SLOP
    }
}

pub fn inspect_hit_test(node: &WidgetNode, x: f32, y: f32) -> Option<InspectHit<'_>> {
    inspect_hit_test_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
    )
}

#[derive(Debug, Clone, Copy)]
pub struct TooltipTarget<'a> {
    pub owner: &'a WidgetNode,
    pub text: &'a str,
    pub bounds: ContentBounds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TooltipRenderTarget {
    pub text: Arc<str>,
    pub bounds: Option<ContentBounds>,
    pub anchor: TooltipAnchor,
    pub offset: Option<(f32, f32)>,
}

#[derive(Clone, Debug)]
struct CachedTooltipTarget {
    generation: u64,
    hovered_key: String,
    target: TooltipRenderTarget,
}

#[derive(Clone, Debug, Default)]
pub struct TooltipTargetCache {
    cached: Option<CachedTooltipTarget>,
}

impl TooltipTargetCache {
    pub fn clear(&mut self) {
        self.cached = None;
    }

    pub fn resolve<'a>(
        &'a mut self,
        tree: &WidgetNode,
        hovered_key: &str,
        retained_generation: u64,
        fallback_bounds: Option<ContentBounds>,
    ) -> Option<&'a TooltipRenderTarget> {
        let is_current = self.cached.as_ref().is_some_and(|cached| {
            cached.generation == retained_generation && cached.hovered_key == hovered_key
        });
        if !is_current {
            let Some(tooltip) = find_tooltip_target_by_key(tree, hovered_key) else {
                self.cached = None;
                return None;
            };
            // Without a stable key, placement falls back to the pointer-hit
            // bounds and default style.
            let keyed_owner = tooltip.owner.mesh_key().map(|_| tooltip.owner);
            self.cached = Some(CachedTooltipTarget {
                generation: retained_generation,
                hovered_key: hovered_key.to_owned(),
                target: TooltipRenderTarget {
                    text: Arc::from(tooltip.text),
                    bounds: keyed_owner.map(|_| tooltip.bounds).or(fallback_bounds),
                    anchor: keyed_owner
                        .map(|node| node.computed_style.tooltip_anchor)
                        .unwrap_or_default(),
                    offset: keyed_owner.and_then(|node| node.computed_style.tooltip_offset),
                },
            });
        }
        self.cached.as_ref().map(|cached| &cached.target)
    }
}

impl TooltipTarget<'_> {
    fn into_owned(self) -> (String, String) {
        let owner = self
            .owner
            .mesh_key()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("anonymous-tooltip-owner:{:p}", self.owner));
        (owner, self.text.to_owned())
    }
}

/// Resolve all pointer-motion metadata in the same tree traversal.
/// The hover path for a pointer at `(x, y)`, given the fresh hit path and the
/// previous hover path.
///
/// A hovered node stays hovered while the point is inside its untransformed
/// layout box and the hit lands on one of its ancestors, so a `:hover`
/// transform that moves the node out from under a resting pointer (a lift or
/// a shrink) cannot un-hover it and start an endless hover/unhover loop.
/// Entering still uses the transformed box. Returns `None` when the hit path
/// stands as it is.
pub fn retain_hover_path(
    tree: &WidgetNode,
    previous: &[String],
    hit: &[String],
    x: f32,
    y: f32,
) -> Option<Vec<String>> {
    if hit.len() >= previous.len() || previous[..hit.len()] != *hit {
        return None;
    }
    let (mut node, mut parent_world) = if hit.is_empty() {
        (tree, root_transform(0.0, 0.0))
    } else {
        find_node_with_parent_transform(tree, &hit[hit.len() - 1], root_transform(0.0, 0.0))?
    };
    let mut kept = hit.len();
    for key in &previous[hit.len()..] {
        let search_from = child_world_transform(node_world_transform(parent_world, node), node);
        let Some((next, next_parent)) = node
            .children
            .iter()
            .find_map(|child| find_node_with_parent_transform(child, key, search_from))
        else {
            break;
        };
        let resting = next_parent.then(AffineTransform::translation(next.layout.x, next.layout.y));
        if !node_contains_with_transform(next, resting, x, y)
            && !node_contains_with_transform(next, node_world_transform(next_parent, next), x, y)
        {
            break;
        }
        kept += 1;
        node = next;
        parent_world = next_parent;
    }
    (kept > hit.len()).then(|| previous[..kept].to_vec())
}

/// The node keyed `key` in `node`'s subtree with its parent's world transform.
fn find_node_with_parent_transform<'a>(
    node: &'a WidgetNode,
    key: &str,
    parent_transform: AffineTransform,
) -> Option<(&'a WidgetNode, AffineTransform)> {
    if !node_admits(node, InteractionTarget::Pointer) {
        return None;
    }
    if node.mesh_key().is_some_and(|value| value == key) {
        return node_allows(node, InteractionTarget::Pointer).then_some((node, parent_transform));
    }
    let child_world = child_world_transform(node_world_transform(parent_transform, node), node);
    node.children
        .iter()
        .find_map(|child| find_node_with_parent_transform(child, key, child_world))
}

pub fn pointer_hit_test(node: &WidgetNode, x: f32, y: f32) -> Option<PointerHit> {
    pointer_hit_test_pruned(node, x, y, None)
}

/// [`pointer_hit_test`] skipping subtrees whose painted extent excludes the point.
pub fn pointer_hit_test_pruned(
    node: &WidgetNode,
    x: f32,
    y: f32,
    extents: Option<&dyn PaintedExtents>,
) -> Option<PointerHit> {
    let mut hit = pointer_hit_test_reversed_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        None,
        extents.map(Prune::new),
        true,
    )?;
    hit.path.reverse();
    Some(hit)
}

/// Press targeting in one traversal: the deepest pointer-focusable node, or
/// failing that the deepest ancestor with a click or pointerdown handler, plus its bounds.
pub fn pointer_press_hit(node: &WidgetNode, x: f32, y: f32) -> PointerPressHit<'_> {
    pointer_press_hit_pruned(node, x, y, None)
}

/// [`pointer_press_hit`] skipping subtrees whose painted extent excludes the point.
pub fn pointer_press_hit_pruned<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    extents: Option<&dyn PaintedExtents>,
) -> PointerPressHit<'a> {
    let mut hit = pointer_press_hit_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        extents.map(Prune::new),
        true,
    )
    .unwrap_or_default();
    hit.target = hit.focusable.or(hit.target);
    hit
}

/// Deepest node under the pointer owning a plain event handler, without the
/// path allocation and per-key tree walks a two-pass search would need.
pub fn pointer_event_handler_hit<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    event_name: &str,
) -> Option<PointerEventHandlerHit<'a>> {
    pointer_event_handler_hit_pruned(node, x, y, event_name, None)
}

/// [`pointer_event_handler_hit`] skipping subtrees whose painted extent
/// excludes the point.
pub fn pointer_event_handler_hit_pruned<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    event_name: &str,
    extents: Option<&dyn PaintedExtents>,
) -> Option<PointerEventHandlerHit<'a>> {
    pointer_event_handler_hit_affine(
        node,
        x,
        y,
        event_name,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        extents.map(Prune::new),
        true,
    )
}

pub fn find_node_by_key<'a>(node: &'a WidgetNode, key: &str) -> Option<&'a WidgetNode> {
    if node.mesh_key().is_some_and(|value| value == key) {
        return Some(node);
    }

    for child in &node.children {
        if let Some(found) = find_node_by_key(child, key) {
            return Some(found);
        }
    }

    None
}

pub fn source_element_tag(node: &WidgetNode) -> &str {
    node.attributes
        .get(Prop::DataMeshElement)
        .map(String::as_str)
        .unwrap_or(node.tag.as_str())
}

pub fn node_is_source(node: &WidgetNode, tags: &[&str]) -> bool {
    let source = source_element_tag(node);
    tags.iter().any(|tag| *tag == source)
}

/// Node references and bounds for a set of `_mesh_key`s in one traversal. Used
/// by hover-transition dispatch, where each key would otherwise re-walk.
pub fn find_nodes_by_keys<'a>(
    node: &'a WidgetNode,
    keys: &std::collections::HashSet<&str>,
) -> std::collections::HashMap<&'a str, (&'a WidgetNode, ContentBounds)> {
    let mut found = std::collections::HashMap::with_capacity(keys.len());
    collect_nodes_by_keys_affine(
        node,
        keys,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        &mut found,
    );
    found
}

/// [`find_nodes_by_keys`] for keys that lie on `paths`, the root-to-leaf keys
/// of hover paths. Each path is followed directly; keys it no longer leads to
/// (a node that moved since the path was recorded) are searched for.
pub fn find_nodes_on_paths<'a>(
    root: &'a WidgetNode,
    paths: &[&[String]],
    keys: &std::collections::HashSet<&str>,
) -> std::collections::HashMap<&'a str, (&'a WidgetNode, ContentBounds)> {
    let mut found = std::collections::HashMap::with_capacity(keys.len());
    for path in paths {
        collect_nodes_on_path_affine(
            root,
            path,
            keys,
            root_transform(0.0, 0.0),
            &AffineClipStack::default(),
            &mut found,
        );
    }
    if found.len() < keys.len() {
        let missing = keys
            .iter()
            .copied()
            .filter(|key| !found.contains_key(key))
            .collect();
        found.extend(find_nodes_by_keys(root, &missing));
    }
    found
}

/// Resolve pointer bounds along a retained child-index path. The target ID
/// is checked before returning; transforms, visibility and ancestor clips
/// follow the same rules as the key-based lookup. `visit` counts examined nodes.
pub fn find_node_bounds_by_path(
    root: &WidgetNode,
    path: &[usize],
    id: mesh_core_elements::NodeId,
    mut visit: impl FnMut(),
) -> Option<ContentBounds> {
    let mut node = root;
    let mut parent = root_transform(0.0, 0.0);
    let mut clips = AffineClipStack::default();
    for index in 0..=path.len() {
        visit();
        if !node_admits(node, InteractionTarget::Pointer) {
            return None;
        }
        let world = node_world_transform(parent, node);
        if index == path.len() {
            return (node.id == id && node_allows(node, InteractionTarget::Pointer))
                .then(|| clipped_node_bounds(node, world, &clips))
                .flatten();
        }
        parent = child_world_transform(world, node);
        clips = push_node_clip(&clips, node, world);
        node = node.children.get(path[index])?;
    }
    None
}

pub fn find_node_bounds_by_key(
    node: &WidgetNode,
    key: &str,
    offset_x: f32,
    offset_y: f32,
) -> Option<ContentBounds> {
    find_node_bounds_by_key_affine(
        node,
        key,
        root_transform(offset_x, offset_y),
        &AffineClipStack::default(),
    )
}

/// Allocation-free counterpart to [`find_nodes_by_keys`] for callers needing
/// exactly one node, such as slider drags.
pub fn find_node_with_bounds_by_key<'a>(
    node: &'a WidgetNode,
    key: &str,
) -> Option<(&'a WidgetNode, ContentBounds)> {
    find_node_with_bounds_by_key_affine(
        node,
        key,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
    )
    .map(|(node, bounds)| (node, bounds))
}

/// Resolve a keyboard target's bounds, including descendants of a promoted
/// popover. Those wrappers are hidden and collapsed in their source surface
/// because the child surface owns their pixels, but the retained descendants
/// remain the authoritative source for keyboard dispatch and event payloads.
/// The focused element keeps its keys when it is scrolled out of view.
pub fn find_focus_node_with_bounds_by_key<'a>(
    node: &'a WidgetNode,
    key: &str,
) -> Option<(&'a WidgetNode, ContentBounds)> {
    find_focus_node_with_bounds_by_key_affine(
        node,
        key,
        NodeEligibility::ROOT,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
    )
}

fn find_focus_node_with_bounds_by_key_affine<'a>(
    node: &'a WidgetNode,
    key: &str,
    parent: NodeEligibility,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
) -> Option<(&'a WidgetNode, ContentBounds)> {
    let policy = parent.target_child(node);
    if !policy.is_visible() || policy.is_disabled() || policy.is_inert() {
        return None;
    }
    let promoted = node.is_promoted_popover() || node.is_promoted_window();
    let boundary = promoted || (node.is_popover() && node.is_popover_open());
    let empty = boundary.then(AffineClipStack::default);
    let clips = empty.as_ref().unwrap_or(clips);
    let world = node_world_transform(parent_transform, node);
    if node.mesh_key().is_some_and(|value| value == key) {
        return policy.allows(InteractionTarget::Focus).then(|| {
            let bounds = clipped_node_bounds(node, world, clips)
                .unwrap_or_else(|| node_rect_with_transform(node, world));
            (node, bounds)
        });
    }
    let child_world = child_world_transform(world, node);
    // A promoted popup owns a separate surface. The source bar's clip and
    // collapsed wrapper must not hide keyboard targets on that surface.
    let child_clips = if promoted {
        clips.clone()
    } else {
        push_node_clip(clips, node, world)
    };
    node.children.iter().find_map(|child| {
        find_focus_node_with_bounds_by_key_affine(child, key, policy, child_world, &child_clips)
    })
}

/// Return the root-to-deepest key path under the cursor, regardless of type.
pub fn find_node_path_at(node: &WidgetNode, x: f32, y: f32) -> Option<Vec<String>> {
    let mut path = find_node_path_reversed_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        true,
    )?;
    path.reverse();
    Some(path)
}

/// The `cursor` in effect at a point: the one the pointer target declares, or
/// failing that its nearest ancestor's. `None` when nothing on that path
/// declares one, or the nearest declaration is `auto`, so the shell chooses.
pub fn pointer_cursor_at(node: &WidgetNode, x: f32, y: f32) -> Option<Cursor> {
    pointer_cursor_affine(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        true,
        None,
    )?
    .filter(|cursor| *cursor != Cursor::Auto)
}

/// The surface area that should take compositor pointer input, in surface
/// coordinates, when the component root declares `pointer-events: none`.
///
/// `tree` is the surface tree; a synthetic `surface` wrapper is skipped so the
/// first component root decides. Returns `None` when that root is itself a
/// pointer target, meaning the whole surface takes input. Otherwise returns the
/// bounding box of every visible node that receives pointer input, using final
/// layout and transforms; the box is empty (zero size) when no node does.
pub fn pointer_input_bounds(tree: &WidgetNode) -> Option<mesh_core_elements::LayoutRect> {
    let root = tree
        .tag
        .eq("surface")
        .then(|| tree.children.first())
        .flatten()
        .unwrap_or(tree);
    if receives_pointer(root, true) {
        return None;
    }
    let mut bounds: Option<ContentBounds> = None;
    collect_pointer_input_bounds(root, root_transform(0.0, 0.0), false, &mut bounds);
    let (min_x, min_y, max_x, max_y) = bounds.unwrap_or_default();
    Some(mesh_core_elements::LayoutRect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    })
}

fn collect_pointer_input_bounds(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    inherited_pointer: bool,
    bounds: &mut Option<ContentBounds>,
) {
    if !node_admits(node, InteractionTarget::Pointer) {
        return;
    }
    let world = node_world_transform(parent_transform, node);
    let pointer = receives_pointer(node, inherited_pointer);
    if pointer && node_allows(node, InteractionTarget::Pointer) {
        let rect = node_rect_with_transform(node, world);
        *bounds = Some(union_bounds(*bounds, rect));
        // A clipping target already covers every point its children can be hit at.
        if node_clips_children(node) {
            return;
        }
    }
    let child_world = child_world_transform(world, node);
    for child in &node.children {
        collect_pointer_input_bounds(child, child_world, pointer, bounds);
    }
}

/// Whether `node` can be a pointer target, given whether its parent could:
/// `pointer-events` is inherited, and `auto` re-enables a `none` subtree.
pub(crate) fn receives_pointer(node: &WidgetNode, inherited: bool) -> bool {
    match node.computed_style.pointer_events {
        Some(PointerEvents::Auto) => true,
        Some(PointerEvents::None) => false,
        None => inherited,
    }
}

fn pointer_cursor_affine(
    node: &WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    inherited_pointer: bool,
    inherited_cursor: Option<Cursor>,
) -> Option<Option<Cursor>> {
    if !node_admits(node, InteractionTarget::Pointer) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let contains = node_contains_with_transform(node, world, x, y);
    if !contains && node_clips_children(node) {
        return None;
    }
    let pointer = receives_pointer(node, inherited_pointer);
    let cursor = node.computed_style.cursor.or(inherited_cursor);
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if let Some(hit) =
            pointer_cursor_affine(child, x, y, child_world, &child_clips, pointer, cursor)
        {
            return Some(hit);
        }
    }
    (contains && pointer && node.mesh_key().is_some()).then_some(cursor)
}

/// Extract tooltip text from a node's attributes and accessibility metadata.
#[cfg(test)]
fn node_tooltip_text(node: &WidgetNode) -> Option<String> {
    node_tooltip_text_ref(node).map(str::to_owned)
}

fn node_tooltip_text_ref(node: &WidgetNode) -> Option<&str> {
    if node
        .attributes
        .get(Prop::DataTooltipDisabled)
        .is_some_and(|value| value == "true" || value == "1")
    {
        return None;
    }

    // `title`/`tooltip` are the dedicated, always-honored tooltip hints
    // (docs/spec/09-accessibility.md: "title ... tooltip + AT description") —
    // an author who wrote one meant it to show, regardless of what else the
    // node renders.
    for key in [Prop::Title, Prop::Tooltip] {
        if let Some(value) = non_empty_tooltip_text(node.attributes.get(key).map(String::as_str)) {
            return Some(value);
        }
    }

    // `aria-label`/`description`/`aria-description` and the computed
    // accessibility label are accessible-*name* sources, not tooltip hints —
    // spec: "aria-label ... AT name when visible text isn't it". A control
    // that already renders its own visible text (any node with children, or
    // a container's aggregated accessibility label) doesn't need a
    // redundant tooltip repeating what's already on screen; only surface
    // these for leaf nodes that render no visible text of their own, such
    // as icon-only controls. A container's name describes a region, not the
    // spot under the pointer, even while it happens to be empty.
    if !node.children.is_empty() || renders_own_text(node) || node.accessibility.role.is_container()
    {
        return None;
    }

    for key in [Prop::AriaLabel, Prop::Description, Prop::AriaDescription] {
        if let Some(value) = non_empty_tooltip_text(node.attributes.get(key).map(String::as_str)) {
            return Some(value);
        }
    }

    non_empty_tooltip_text(node.accessibility.label.as_deref())
        .or_else(|| non_empty_tooltip_text(node.accessibility.description.as_deref()))
}

fn non_empty_tooltip_text(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn renders_own_text(node: &WidgetNode) -> bool {
    node.tag == "text"
        && node
            .attributes
            .get(Prop::Content)
            .is_some_and(|content| !content.trim().is_empty())
}

/// Surface-space bounds of the innermost clipping ancestor, which tooltip
/// auto-placement treats as the box to stay inside — a clipping container is
/// the region the user perceives the element to live in. `None` when the key is
/// absent or nothing clips; the node is never its own container.
pub fn find_tooltip_container_bounds(node: &WidgetNode, key: &str) -> Option<ContentBounds> {
    find_container_bounds_affine(
        node,
        key,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        None,
    )
    .flatten()
}

/// Find tooltip text for a specific node key in the tree.
pub fn find_tooltip_text_by_key(node: &WidgetNode, key: &str) -> Option<String> {
    find_tooltip_target_by_key(node, key).map(|tooltip| tooltip.text.to_owned())
}

/// Find the tooltip owner key and text for a specific node key in the tree.
pub fn find_tooltip_by_key(node: &WidgetNode, key: &str) -> Option<(String, String)> {
    find_tooltip_target_by_key(node, key).map(TooltipTarget::into_owned)
}

/// Resolve inherited tooltip text, its owning node, and the owner's
/// surface-space bounds in one allocation-free traversal.
pub fn find_tooltip_target_by_key<'a>(
    node: &'a WidgetNode,
    key: &str,
) -> Option<TooltipTarget<'a>> {
    find_tooltip_target_by_key_affine(
        node,
        key,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        None,
    )
    .flatten()
}

pub fn is_input_key(tree: &WidgetNode, key: &str) -> bool {
    find_node_by_key(tree, key).is_some_and(|node| {
        node_can_receive_target(tree, node.id, InteractionTarget::Focus)
            && node.tag == "input"
            && node_is_source(
                node,
                &[
                    "input",
                    "textarea",
                    "search",
                    "password",
                    "number-input",
                    "stepper",
                    "text-input",
                    "password-input",
                    "search-input",
                    "email-input",
                    "url-input",
                ],
            )
    })
}

/// Whether the focused input may change its value: an input that is not
/// `readonly`. Caret movement and selection stay available on read-only
/// inputs; every keyboard, IME and delete-surrounding edit checks this.
pub fn is_editable_input_key(tree: &WidgetNode, key: &str) -> bool {
    is_input_key(tree, key)
        && find_node_by_key(tree, key).is_some_and(|node| {
            !node.state.contains(NodeState::READ_ONLY)
                && !mesh_core_elements::PseudoState::ReadOnly
                    .authored_value(&node.attributes)
                    .unwrap_or(false)
        })
}

pub fn is_slider_key(tree: &WidgetNode, key: &str) -> bool {
    find_node_by_key(tree, key).is_some_and(|node| {
        node.tag == "slider" && node_can_receive_target(tree, node.id, InteractionTarget::Focus)
    })
}

pub fn find_click_handler(tree: &WidgetNode, key: &str) -> Option<HandlerTarget> {
    find_event_handler(tree, key, "click")
}

pub fn find_event_handler(tree: &WidgetNode, key: &str, event_name: &str) -> Option<HandlerTarget> {
    let target = match event_name {
        "scroll" => InteractionTarget::Scroll,
        "click" => InteractionTarget::Pointer,
        _ => InteractionTarget::Focus,
    };
    find_node_by_key(tree, key)
        .filter(|node| node_can_receive_target(tree, node.id, target))
        .and_then(|node| node.event_handlers.get(event_name))
        .cloned()
}

pub fn namespace_event_handlers(node: &mut WidgetNode, instance_key: &str) {
    for handler in node.event_handlers.values_mut() {
        handler.namespace(instance_key);
    }
    for call in node.event_handler_calls.values_mut() {
        call.handler.namespace(instance_key);
    }

    for child in &mut node.children {
        namespace_event_handlers(child, instance_key);
    }
}

fn clipped_node_bounds(
    node: &WidgetNode,
    world: AffineTransform,
    clips: &AffineClipStack,
) -> Option<ContentBounds> {
    if node_has_layout_geometry(node) && world.inverse().is_none() {
        return None;
    }
    if node_has_layout_geometry(node) && !clips.intersects_rect(world, node_local_rect(node)) {
        return None;
    }
    let bounds = node_rect_with_transform(node, world);
    if clips.is_empty() {
        Some(bounds)
    } else {
        clips
            .bounds()
            .and_then(|clip| intersect_bounds(bounds, content_bounds_from_rect(clip)))
    }
}

fn content_bounds_from_rect(rect: mesh_core_elements::LayoutRect) -> ContentBounds {
    (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
}

fn inspect_hit_test_affine<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
) -> Option<InspectHit<'a>> {
    if !node_allows(node, InteractionTarget::Paint) || !clips.contains(x, y) {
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
        if let Some(hit) = inspect_hit_test_affine(child, x, y, child_world, &child_clips) {
            return Some(hit);
        }
    }
    inside.then(|| InspectHit {
        node,
        bounds: clipped_node_bounds(node, world, clips)
            .map(content_bounds)
            .unwrap_or_default(),
    })
}

fn content_bounds(bounds: ContentBounds) -> ContentBounds {
    bounds
}

#[allow(clippy::too_many_arguments)]
fn pointer_event_handler_hit_affine<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    event_name: &str,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    prune: Option<Prune<'_>>,
    inherited_pointer: bool,
) -> Option<PointerEventHandlerHit<'a>> {
    if !node_admits(node, InteractionTarget::Pointer) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let contains = node_contains_with_transform(node, world, x, y);
    if !contains && node_clips_children(node) {
        return None;
    }
    let pointer = receives_pointer(node, inherited_pointer);
    let inside = contains && pointer;
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    let prune = prune.and_then(|prune| prune.below(node));
    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if prune.is_some_and(|prune| prune.excludes(child, x, y)) {
            continue;
        }
        if let Some(hit) = pointer_event_handler_hit_affine(
            child,
            x,
            y,
            event_name,
            child_world,
            &child_clips,
            prune,
            pointer,
        ) {
            return Some(hit);
        }
    }
    if inside && node.event_handlers.contains_key(event_name) {
        return node
            .mesh_key()
            .zip(clipped_node_bounds(node, world, clips))
            .map(|(key, bounds)| PointerEventHandlerHit { key, node, bounds });
    }
    None
}

fn pointer_press_hit_affine<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    prune: Option<Prune<'_>>,
    inherited_pointer: bool,
) -> Option<PointerPressHit<'a>> {
    if !node_admits(node, InteractionTarget::Pointer) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let contains = node_contains_with_transform(node, world, x, y);
    if !contains && node_clips_children(node) {
        return None;
    }
    let pointer = receives_pointer(node, inherited_pointer);
    let inside = contains && pointer;
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    let mut hit = PointerPressHit::default();
    let prune = prune.and_then(|prune| prune.below(node));
    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if prune.is_some_and(|prune| prune.excludes(child, x, y)) {
            continue;
        }
        if let Some(child_hit) =
            pointer_press_hit_affine(child, x, y, child_world, &child_clips, prune, pointer)
        {
            hit = child_hit;
            break;
        }
    }
    if inside
        && let Some((key, bounds)) = node.mesh_key().zip(clipped_node_bounds(node, world, clips))
    {
        let node_hit = PointerPressNode { key, node, bounds };
        if hit.focusable.is_none() && crate::focus::node_is_pointer_focusable(node) {
            hit.focusable = Some(node_hit);
        }
        if hit.target.is_none()
            && (node.event_handlers.contains_key("click")
                || node.event_handlers.contains_key("pointerdown"))
        {
            hit.target = Some(node_hit);
        }
    }
    (hit.focusable.is_some() || hit.target.is_some()).then_some(hit)
}

#[allow(clippy::too_many_arguments)]
fn pointer_hit_test_reversed_affine<'a>(
    node: &'a WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    inherited_tooltip: Option<TooltipTarget<'a>>,
    prune: Option<Prune<'_>>,
    inherited_pointer: bool,
) -> Option<PointerHit> {
    if !node_admits(node, InteractionTarget::Pointer) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let contains = node_contains_with_transform(node, world, x, y);
    if !contains && node_clips_children(node) {
        return None;
    }
    let pointer = receives_pointer(node, inherited_pointer);
    let inside = contains && pointer;
    let owner_tooltip = node_allows(node, InteractionTarget::Tooltip)
        .then(|| node_tooltip_text_ref(node))
        .flatten()
        .and_then(|text| {
            clipped_node_bounds(node, world, clips).map(|bounds| TooltipTarget {
                owner: node,
                text,
                bounds,
            })
        });
    let tooltip = owner_tooltip.or(inherited_tooltip);
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    let prune = prune.and_then(|prune| prune.below(node));
    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if prune.is_some_and(|prune| prune.excludes(child, x, y)) {
            continue;
        }
        if let Some(mut hit) =
            pointer_hit_test_reversed_affine(
                child,
                x,
                y,
                child_world,
                &child_clips,
                tooltip,
                prune,
                pointer,
            )
        {
            if let Some(key) = node.mesh_key() {
                hit.path.push(key.to_owned());
            }
            return Some(hit);
        }
    }
    let key = node.mesh_key()?;
    inside.then(|| PointerHit {
        path: vec![key.to_owned()],
        tooltip: tooltip.map(TooltipTarget::into_owned),
        bounds: tooltip
            .map(|tooltip| tooltip.bounds)
            .or_else(|| clipped_node_bounds(node, world, clips))
            .unwrap_or_default(),
    })
}

/// Follow `path` from `node`, returning whether `node` leads to its first key.
/// A hover path lists every keyed node it passes, so a keyed node that is not
/// next on the path cannot be above the one that is.
fn collect_nodes_on_path_affine<'a>(
    node: &'a WidgetNode,
    path: &[String],
    keys: &std::collections::HashSet<&str>,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    found: &mut std::collections::HashMap<&'a str, (&'a WidgetNode, ContentBounds)>,
) -> bool {
    let Some(next) = path.first() else {
        return true;
    };
    let key = node.mesh_key();
    if key.is_some_and(|key| key != next) || !node_admits(node, InteractionTarget::Pointer) {
        return false;
    }
    let world = node_world_transform(parent_transform, node);
    if let Some(key) = key
        && keys.contains(key)
        && node_allows(node, InteractionTarget::Pointer)
        && let Some(bounds) = clipped_node_bounds(node, world, clips)
    {
        found.insert(key, (node, bounds));
    }
    let rest = if key.is_some() { &path[1..] } else { path };
    if rest.is_empty() {
        return true;
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    let continues = node
        .children
        .iter()
        .any(|child| collect_nodes_on_path_affine(child, rest, keys, child_world, &child_clips, found));
    key.is_some() || continues
}

fn collect_nodes_by_keys_affine<'a>(
    node: &'a WidgetNode,
    keys: &std::collections::HashSet<&str>,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    found: &mut std::collections::HashMap<&'a str, (&'a WidgetNode, ContentBounds)>,
) {
    if found.len() == keys.len() || !node_admits(node, InteractionTarget::Pointer) {
        return;
    }
    let world = node_world_transform(parent_transform, node);
    if let Some(key) = node.mesh_key()
        && keys.contains(key)
        && node_allows(node, InteractionTarget::Pointer)
        && let Some(bounds) = clipped_node_bounds(node, world, clips)
    {
        found.insert(key, (node, bounds));
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    for child in &node.children {
        collect_nodes_by_keys_affine(child, keys, child_world, &child_clips, found);
        if found.len() == keys.len() {
            break;
        }
    }
}

fn find_node_bounds_by_key_affine<'a>(
    node: &'a WidgetNode,
    key: &str,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
) -> Option<ContentBounds> {
    if !node_admits(node, InteractionTarget::Pointer) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    if node.mesh_key().is_some_and(|value| value == key) {
        return node_allows(node, InteractionTarget::Pointer)
            .then(|| clipped_node_bounds(node, world, clips))
            .flatten();
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    node.children
        .iter()
        .find_map(|child| find_node_bounds_by_key_affine(child, key, child_world, &child_clips))
}

fn find_node_with_bounds_by_key_affine<'a>(
    node: &'a WidgetNode,
    key: &str,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
) -> Option<(&'a WidgetNode, ContentBounds)> {
    if !node_admits(node, InteractionTarget::Pointer) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    if node.mesh_key().is_some_and(|value| value == key) {
        return node_allows(node, InteractionTarget::Pointer)
            .then(|| clipped_node_bounds(node, world, clips))
            .flatten()
            .map(|bounds| (node, bounds));
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    node.children.iter().find_map(|child| {
        find_node_with_bounds_by_key_affine(child, key, child_world, &child_clips)
    })
}

fn find_node_path_reversed_affine(
    node: &WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    inherited_pointer: bool,
) -> Option<Vec<String>> {
    if !node_admits(node, InteractionTarget::Pointer) || !clips.contains(x, y) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let contains = node_contains_with_transform(node, world, x, y);
    if !contains && node_clips_children(node) {
        return None;
    }
    let pointer = receives_pointer(node, inherited_pointer);
    let inside = contains && pointer;
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if let Some(mut path) =
            find_node_path_reversed_affine(child, x, y, child_world, &child_clips, pointer)
        {
            if let Some(key) = node.mesh_key() {
                path.push(key.to_owned());
            }
            return Some(path);
        }
    }
    inside
        .then(|| node.mesh_key().map(|key| vec![key.to_owned()]))
        .flatten()
}

fn find_container_bounds_affine(
    node: &WidgetNode,
    key: &str,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    nearest_clip: Option<ContentBounds>,
) -> Option<Option<ContentBounds>> {
    if !node_allows(node, InteractionTarget::Tooltip) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    if node.mesh_key().is_some_and(|value| value == key) {
        if node_has_layout_geometry(node)
            && (world.inverse().is_none() || !clips.intersects_rect(world, node_local_rect(node)))
        {
            return None;
        }
        return Some(nearest_clip);
    }
    let nearest_clip = if node_clips_children(node) {
        clipped_node_bounds(node, world, clips).or(nearest_clip)
    } else {
        nearest_clip
    };
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    node.children.iter().find_map(|child| {
        find_container_bounds_affine(child, key, child_world, &child_clips, nearest_clip)
    })
}

fn find_tooltip_target_by_key_affine<'a>(
    node: &'a WidgetNode,
    key: &str,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    inherited: Option<TooltipTarget<'a>>,
) -> Option<Option<TooltipTarget<'a>>> {
    if !node_allows(node, InteractionTarget::Tooltip) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    let owner_tooltip = node_tooltip_text_ref(node).and_then(|text| {
        clipped_node_bounds(node, world, clips).map(|bounds| TooltipTarget {
            owner: node,
            text,
            bounds,
        })
    });
    let inherited = owner_tooltip.or(inherited);
    if node.mesh_key().is_some_and(|value| value == key) {
        if node_has_layout_geometry(node)
            && (world.inverse().is_none() || !clips.intersects_rect(world, node_local_rect(node)))
        {
            return None;
        }
        return Some(inherited);
    }
    let child_world = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);
    node.children.iter().find_map(|child| {
        find_tooltip_target_by_key_affine(child, key, child_world, &child_clips, inherited)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_elements::{EventHandlerCall, LayoutRect, WidgetNode};

    #[test]
    fn a_zero_width_box_passes_input_to_children_it_does_not_clip() {
        let button = |key: &str| {
            let mut node = WidgetNode::new("button");
            node.set_mesh_key(key);
            node
        };
        let mut root = WidgetNode::new("box");
        root.layout.width = 100.0;
        root.layout.height = 40.0;
        let mut strip = button("strip");
        strip.layout.height = 40.0;
        let mut card = button("card");
        card.layout = LayoutRect {
            x: 10.0,
            y: 5.0,
            width: 30.0,
            height: 20.0,
        };
        strip.children.push(card);
        root.children.push(strip);

        let hit = |root: &WidgetNode| pointer_press_hit(root, 20.0, 10.0).target.map(|t| t.key.to_owned());
        assert_eq!(hit(&root).as_deref(), Some("card"));
        assert_eq!(crate::collect_focus_traversal(&root), ["card"]);
        assert!(find_node_bounds_by_key(&root, "strip", 0.0, 0.0).is_none());

        root.children[0].computed_style.overflow_x = mesh_core_elements::style::Overflow::Hidden;
        assert_eq!(hit(&root), None);
        assert!(crate::collect_focus_traversal(&root).is_empty());
    }

    #[test]
    fn a_shape_without_drawable_geometry_has_no_hit_area() {
        let shape_hit = |kind: &str, points: &str| {
            let mut root = WidgetNode::new("surface");
            root.set_mesh_key("root");
            root.layout = LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
            };
            let mut shape = WidgetNode::new("shape");
            shape.set_mesh_key("shape");
            shape.layout = root.layout;
            shape.attributes.insert(Prop::Type, kind.to_string());
            shape.attributes.insert(Prop::Points, points.to_string());
            root.children.push(shape);
            pointer_hit_test(&root, 50.0, 40.0)
                .map(|hit| hit.path)
                .unwrap_or_default()
        };

        assert_eq!(shape_hit("polygon", "0,0 100,0 50,100"), ["root", "shape"]);
        assert_eq!(shape_hit("polygon", "bad"), ["root"]);
        assert_eq!(shape_hit("blob", "0,0 100,0 50,100"), ["root"]);
    }

    #[test]
    fn svg_child_clip_excludes_pointer_targets_in_its_hole() {
        let size = LayoutRect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 };
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = size;
        let mut shape = WidgetNode::new("shape");
        shape.set_mesh_key("shape");
        shape.layout = size;
        shape.attributes.insert(Prop::Type, "path".into());
        shape.attributes.insert(Prop::ClipChildren, "true".into());
        shape.attributes.insert(Prop::FillRule, "evenodd".into());
        shape.attributes.insert(Prop::D, "M0 0 H100 V100 H0 Z M40 40 H60 V60 H40 Z".into());
        let mut button = WidgetNode::new("button");
        button.set_mesh_key("child");
        button.layout = size;
        shape.children.push(button);
        root.children.push(shape);
        let at = |x, y| pointer_hit_test(&root, x, y).unwrap().path;
        assert_eq!(at(20.0, 20.0), ["root", "shape", "child"]);
        assert_eq!(at(50.0, 50.0), ["root"]);
    }

    #[test]
    fn hover_survives_its_own_transform_but_not_another_hit() {
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 40.0,
        };
        for (index, key) in ["a", "b"].into_iter().enumerate() {
            let mut button = WidgetNode::new("button");
            button.set_mesh_key(key);
            button.layout = LayoutRect {
                x: index as f32 * 20.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            };
            root.children.push(button);
        }
        root.children[0].computed_style.transform.translate_y = -5.0;
        let previous = ["root".to_string(), "a".to_string()];
        let path_at = |x, y| {
            pointer_hit_test(&root, x, y)
                .map(|hit| hit.path)
                .unwrap_or_default()
        };

        let lifted_off = path_at(10.0, 28.0);
        assert_eq!(lifted_off, ["root"]);
        assert_eq!(
            retain_hover_path(&root, &previous, &lifted_off, 10.0, 28.0),
            Some(previous.to_vec())
        );
        let sibling = path_at(30.0, 20.0);
        assert_eq!(
            retain_hover_path(&root, &previous, &sibling, 30.0, 20.0),
            None
        );
        let outside = path_at(10.0, 35.0);
        assert_eq!(
            retain_hover_path(&root, &previous, &outside, 10.0, 35.0),
            None
        );
    }

    struct FakeExtents {
        bounds: std::collections::HashMap<mesh_core_elements::NodeId, ContentBounds>,
        retained: Vec<mesh_core_elements::NodeId>,
    }

    impl PaintedExtents for FakeExtents {
        fn subtree_bounds(&self, id: mesh_core_elements::NodeId) -> Option<ContentBounds> {
            self.bounds.get(&id).copied()
        }

        fn is_retained_scroll_owner(&self, id: mesh_core_elements::NodeId) -> bool {
            self.retained.contains(&id)
        }
    }

    fn exact_extents(tree: &WidgetNode, retained: &[usize]) -> FakeExtents {
        let mut extents = FakeExtents {
            bounds: Default::default(),
            retained: retained.iter().map(|&i| tree.children[i].id).collect(),
        };
        fn walk(node: &WidgetNode, out: &mut FakeExtents) -> ContentBounds {
            let mut bounds = (
                node.layout.x,
                node.layout.y,
                node.layout.x + node.layout.width,
                node.layout.y + node.layout.height,
            );
            for child in &node.children {
                bounds = union_bounds(Some(bounds), walk(child, out));
            }
            out.bounds.insert(node.id, bounds);
            bounds
        }
        walk(tree, &mut extents);
        extents
    }

    #[test]
    fn extents_skip_subtrees_and_agree_with_the_full_hit_test() {
        let tree = indexed_tree(40, 3);
        let extents = exact_extents(&tree, &[]);
        for y in (0..800).step_by(7) {
            for x in (0..60).step_by(5) {
                let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
                assert_eq!(
                    pointer_hit_test(&tree, x, y),
                    pointer_hit_test_pruned(&tree, x, y, Some(&extents)),
                );
            }
        }
        let mut shrunk = exact_extents(&tree, &[]);
        let row = &tree.children[3];
        shrunk.bounds.insert(row.id, (0.0, 0.0, 1.0, 1.0));
        assert_eq!(
            pointer_hit_test_pruned(&tree, 10.0, 70.0, Some(&shrunk)).map(|hit| hit.path),
            Some(vec!["root".to_string()]),
            "a subtree whose extent excludes the point is skipped"
        );
    }

    #[test]
    fn unknown_nodes_are_never_pruned() {
        let tree = indexed_tree(5, 2);
        let extents = FakeExtents {
            bounds: Default::default(),
            retained: Vec::new(),
        };
        assert_eq!(
            pointer_hit_test(&tree, 10.0, 50.0),
            pointer_hit_test_pruned(&tree, 10.0, 50.0, Some(&extents)),
        );
    }

    #[test]
    fn retained_scroll_owner_shifts_the_point_into_content_space() {
        let mut tree = indexed_tree(40, 1);
        tree.children.truncate(1);
        let mut scroller = WidgetNode::new("scroll");
        scroller.set_mesh_key("scroller");
        scroller.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 40.0,
        };
        scroller.computed_style.overflow_y = mesh_core_elements::style::Overflow::Scroll;
        for index in 0..20 {
            let mut row = WidgetNode::new("button");
            row.set_mesh_key(format!("r{index}"));
            row.layout = LayoutRect {
                x: 0.0,
                y: index as f32 * 20.0,
                width: 20.0,
                height: 20.0,
            };
            scroller.children.push(row);
        }
        scroller.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            y: 100.0,
            max_y: 360.0,
            content_height: 400.0,
            ..Default::default()
        });
        tree.children = vec![scroller].into();
        tree.layout.height = 40.0;
        tree.layout.width = 20.0;

        let mut extents = exact_extents(&tree, &[0]);
        extents
            .bounds
            .insert(tree.children[0].id, (0.0, 0.0, 20.0, 40.0));
        let full = pointer_hit_test(&tree, 10.0, 5.0).map(|hit| hit.path);
        assert_eq!(
            full,
            Some(vec![
                "root".to_string(),
                "scroller".to_string(),
                "r5".to_string()
            ])
        );
        assert_eq!(
            pointer_hit_test_pruned(&tree, 10.0, 5.0, Some(&extents)).map(|hit| hit.path),
            full,
            "content-space bounds are compared at the scrolled point"
        );

        extents.retained.clear();
        assert_eq!(
            pointer_hit_test_pruned(&tree, 10.0, 5.0, Some(&extents)).map(|hit| hit.path),
            full,
            "a scroller that does not replay its content disables pruning below it"
        );
    }

    fn indexed_tree(rows: usize, columns: usize) -> WidgetNode {
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: columns as f32 * 20.0,
            height: rows as f32 * 20.0,
        };
        for row_index in 0..rows {
            let mut row = WidgetNode::new("row");
            row.set_mesh_key(format!("row-{row_index}"));
            row.layout = LayoutRect {
                x: 0.0,
                y: row_index as f32 * 20.0,
                width: columns as f32 * 20.0,
                height: 20.0,
            };
            for column_index in 0..columns {
                let mut cell = WidgetNode::new("button");
                cell.set_mesh_key(format!("cell-{row_index}-{column_index}"));
                cell.layout = LayoutRect {
                    x: column_index as f32 * 20.0,
                    y: row_index as f32 * 20.0,
                    width: 20.0,
                    height: 20.0,
                };
                row.children.push(cell);
            }
            root.children.push(row);
        }
        root
    }

    fn representative_handler_tree(rows: usize, columns: usize) -> WidgetNode {
        let mut tree = indexed_tree(rows, columns);
        for row in &mut tree.children {
            for cell in &mut row.children {
                cell.event_handlers
                    .insert("click".into(), "handlePrimaryAction".into());
                cell.event_handlers
                    .insert("pointerenter".into(), "handlePointerEnter".into());
                cell.event_handlers.insert(
                    "focus".into(),
                    HandlerTarget::embedded("@mesh/shared", "alreadyNamespaced"),
                );
                cell.event_handler_calls.insert(
                    "change".into(),
                    EventHandlerCall {
                        handler: "handleValueChange".into(),
                        args: Vec::new(),
                    },
                );
            }
        }
        tree
    }

    #[test]
    fn namespace_event_handlers_assigns_typed_owners_once() {
        let instance_key = "@mesh/settings/local:appearance/import:ThemeControls";
        let mut tree = representative_handler_tree(3, 4);
        namespace_event_handlers(&mut tree, instance_key);
        namespace_event_handlers(&mut tree, "ignored-second-owner");

        let cell = &tree.children[0].children[0];
        assert_eq!(
            cell.event_handlers["click"].handler(),
            "handlePrimaryAction"
        );
        assert_eq!(
            cell.event_handlers["click"].instance_key(),
            Some(instance_key)
        );
        assert_eq!(
            cell.event_handlers["focus"].instance_key(),
            Some("@mesh/shared")
        );
        assert_eq!(
            cell.event_handler_calls["change"].handler.instance_key(),
            Some(instance_key)
        );
    }

    #[test]
    fn pointer_hit_test_matches_separate_tree_walks() {
        let mut root = indexed_tree(6, 8);
        root.children[2]
            .attributes
            .insert(Prop::Tooltip, "Third row".into());
        root.children[2].scroll_metrics.get_or_insert_default().x = 5.0;
        root.children[4].computed_style.transform.translate_x = 7.0;
        for y in (0..120).step_by(3) {
            for x in (0..160).step_by(3) {
                let fused = pointer_hit_test(&root, x as f32, y as f32);
                assert_eq!(
                    fused.as_ref().map(|hit| hit.path.clone()),
                    find_node_path_at(&root, x as f32, y as f32),
                    "mismatch at ({x}, {y})"
                );
            }
        }
        let hit = pointer_hit_test(&root, 48.0, 50.0).unwrap();
        assert_eq!(
            hit.bounds,
            find_node_bounds_by_key(&root, "row-2", 0.0, 0.0).unwrap()
        );
        assert_eq!(
            hit.tooltip,
            find_tooltip_by_key(&root, hit.path.last().unwrap())
        );
    }

    #[test]
    fn pointer_press_hit_matches_focusable_target_and_bounds() {
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 80.0,
        };
        let mut button = WidgetNode::new("button");
        button.set_mesh_key("button");
        button.layout = LayoutRect {
            x: 24.0,
            y: 20.0,
            width: 40.0,
            height: 20.0,
        };
        root.children.push(button);

        let hit = pointer_press_hit(&root, 48.0, 30.0);

        let target = hit.target.expect("focusable cell target");
        let focusable = hit.focusable.expect("focusable cell");
        assert_eq!(target.key, "button");
        assert_eq!(focusable.key, "button");
        assert_eq!(
            Some(target.key.to_owned()),
            crate::focus::find_focusable_at(&root, 48.0, 30.0)
        );
        assert_eq!(
            target.bounds,
            find_node_bounds_by_key(&root, "button", 0.0, 0.0).unwrap()
        );
    }

    #[test]
    fn pointer_hits_the_sibling_painted_on_top_by_z_index() {
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 80.0,
        };
        for (key, z_index) in [("raised", 1), ("authored-last", 0)] {
            let mut button = WidgetNode::new("button");
            button.set_mesh_key(key);
            button.computed_style.z_index = z_index;
            button.layout = LayoutRect {
                x: 10.0,
                y: 10.0,
                width: 60.0,
                height: 30.0,
            };
            root.children.push(button);
        }

        let hit = pointer_press_hit(&root, 30.0, 20.0);

        assert_eq!(hit.target.expect("button hit").key, "raised");
        assert_eq!(
            crate::focus::find_focusable_at(&root, 30.0, 20.0).as_deref(),
            Some("raised")
        );
    }

    #[test]
    fn pointer_input_bounds_cover_the_targets_of_a_pointer_transparent_root() {
        fn node(tag: &str, rect: (f32, f32, f32, f32)) -> WidgetNode {
            let mut node = WidgetNode::new(tag);
            node.layout = LayoutRect {
                x: rect.0,
                y: rect.1,
                width: rect.2,
                height: rect.3,
            };
            node
        }
        let mut wrapper = node("surface", (0.0, 0.0, 1920.0, 600.0));
        let mut root = node("column", (0.0, 0.0, 1920.0, 600.0));
        assert_eq!(
            {
                wrapper.children = vec![root.clone()].into();
                pointer_input_bounds(&wrapper)
            },
            None,
            "a root that takes pointer input keeps the whole surface"
        );

        root.computed_style.pointer_events = Some(PointerEvents::None);
        let mut island = node("box", (660.0, 6.0, 600.0, 48.0));
        island.computed_style.pointer_events = Some(PointerEvents::Auto);
        island.children.push(node("button", (700.0, 10.0, 40.0, 40.0)));
        let mut hidden = node("box", (0.0, 400.0, 1920.0, 200.0));
        hidden.computed_style.pointer_events = Some(PointerEvents::Auto);
        hidden.computed_style.display = mesh_core_elements::style::Display::None;
        let mut edge = node("box", (860.0, 0.0, 200.0, 3.0));
        edge.computed_style.pointer_events = Some(PointerEvents::Auto);
        root.children = vec![island, hidden, node("box", (0.0, 0.0, 1920.0, 600.0)), edge].into();
        wrapper.children = vec![root.clone()].into();
        assert_eq!(
            pointer_input_bounds(&wrapper),
            Some(LayoutRect {
                x: 660.0,
                y: 0.0,
                width: 600.0,
                height: 54.0,
            })
        );

        root.children.clear();
        wrapper.children = vec![root].into();
        let empty = pointer_input_bounds(&wrapper).expect("a transparent root restricts input");
        assert_eq!((empty.width, empty.height), (0.0, 0.0));
    }

    #[test]
    fn pointer_events_none_passes_input_through_and_auto_reenables_descendants() {
        fn node(tag: &str, key: &str, x: f32, width: f32) -> WidgetNode {
            let mut node = WidgetNode::new(tag);
            node.set_mesh_key(key);
            node.layout = LayoutRect {
                x,
                y: 0.0,
                width,
                height: 40.0,
            };
            node
        }
        let mut root = node("surface", "root", 0.0, 120.0);
        let mut target = node("button", "covered", 0.0, 120.0);
        target
            .event_handlers
            .insert("click".into(), HandlerTarget::from("onCovered"));
        let mut overlay = node("box", "overlay", 0.0, 120.0);
        overlay.computed_style.pointer_events = Some(PointerEvents::None);
        overlay.computed_style.cursor = Some(Cursor::Move);
        overlay.children.push(node("box", "overlay-child", 0.0, 50.0));
        let mut grip = node("button", "grip", 60.0, 20.0);
        grip.computed_style.pointer_events = Some(PointerEvents::Auto);
        grip.computed_style.cursor = Some(Cursor::NwseResize);
        grip.event_handlers
            .insert("click".into(), HandlerTarget::from("onGrip"));
        overlay.children.push(grip);
        root.children.push(target);
        root.children.push(overlay);

        for x in [10.0, 100.0] {
            assert_eq!(pointer_press_hit(&root, x, 20.0).target.unwrap().key, "covered");
            assert_eq!(
                pointer_hit_test(&root, x, 20.0).unwrap().path,
                ["root", "covered"]
            );
            assert_eq!(
                find_node_path_at(&root, x, 20.0).unwrap(),
                ["root", "covered"]
            );
            assert_eq!(
                pointer_event_handler_hit(&root, x, 20.0, "click").unwrap().key,
                "covered"
            );
            assert_eq!(
                crate::focus::find_focusable_at(&root, x, 20.0).as_deref(),
                Some("covered")
            );
            assert_eq!(pointer_cursor_at(&root, x, 20.0), None);
        }
        assert_eq!(pointer_press_hit(&root, 70.0, 20.0).target.unwrap().key, "grip");
        assert_eq!(
            pointer_hit_test(&root, 70.0, 20.0).unwrap().path,
            ["root", "overlay", "grip"]
        );
        assert_eq!(pointer_cursor_at(&root, 70.0, 20.0), Some(Cursor::NwseResize));

        root.children[1].children[1].computed_style.cursor = None;
        assert_eq!(pointer_cursor_at(&root, 70.0, 20.0), Some(Cursor::Move));
        root.children[1].computed_style.cursor = Some(Cursor::Auto);
        assert_eq!(pointer_cursor_at(&root, 70.0, 20.0), None);
    }

    #[test]
    fn pointer_press_hit_uses_clickable_ancestor_when_no_focusable_node_matches() {
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 40.0,
        };
        let mut clickable = WidgetNode::new("box");
        clickable.set_mesh_key("clickable");
        clickable
            .event_handlers
            .insert("click".into(), "onClick".into());
        clickable.layout = LayoutRect {
            x: 10.0,
            y: 5.0,
            width: 60.0,
            height: 25.0,
        };
        let mut label = WidgetNode::new("label");
        label.set_mesh_key("label");
        label.layout = LayoutRect {
            x: 12.0,
            y: 7.0,
            width: 20.0,
            height: 10.0,
        };
        clickable.children.push(label);
        root.children.push(clickable);

        let hit = pointer_press_hit(&root, 15.0, 10.0);

        assert!(hit.focusable.is_none());
        let target = hit.target.expect("clickable ancestor target");
        assert_eq!(target.key, "clickable");
        assert_eq!(
            target.bounds,
            find_node_bounds_by_key(&root, "clickable", 0.0, 0.0).unwrap()
        );
        root.children[0].event_handlers.remove("click");
        root.children[0]
            .event_handlers
            .insert("pointerdown".into(), "startDrag".into());
        let hit = pointer_press_hit(&root, 15.0, 10.0);
        assert!(hit.focusable.is_none());
        assert_eq!(hit.target.unwrap().key, "clickable");
    }

    #[test]
    fn pointer_event_handler_hit_matches_nearest_handler_ancestor() {
        let mut root = WidgetNode::new("surface");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 80.0,
        };
        let mut scroll_owner = WidgetNode::new("box");
        scroll_owner.set_mesh_key("scroll-owner");
        scroll_owner
            .event_handlers
            .insert("scroll".into(), "onScroll".into());
        scroll_owner.layout = LayoutRect {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 40.0,
        };
        let mut label = WidgetNode::new("label");
        label.set_mesh_key("label");
        label.layout = LayoutRect {
            x: 20.0,
            y: 20.0,
            width: 20.0,
            height: 10.0,
        };
        scroll_owner.children.push(label);
        root.children.push(scroll_owner);

        let hit = pointer_event_handler_hit(&root, 24.0, 24.0, "scroll").expect("scroll hit");
        let old = find_node_path_at(&root, 24.0, 24.0)
            .and_then(|path| {
                path.into_iter()
                    .rev()
                    .find(|key| find_event_handler(&root, key, "scroll").is_some())
            })
            .expect("old scroll target");

        assert_eq!(hit.key, old);
        assert_eq!(hit.node.tag, "box");
        assert_eq!(
            hit.bounds,
            find_node_bounds_by_key(&root, "scroll-owner", 0.0, 0.0).unwrap()
        );
    }

    #[test]
    fn keyboard_targets_resolve_when_clipped_out_of_view() {
        use mesh_core_elements::style::Overflow;

        let mut bar = indexed_tree(2, 1);
        bar.children[0].children.clear();
        bar.layout.height = 10.0;
        bar.computed_style.overflow_y = Overflow::Hidden;
        assert!(find_node_with_bounds_by_key(&bar, "cell-1-0").is_none());
        let popup = &mut bar.children[1];
        popup.mark_promoted_popover();
        popup.layout.height = 0.0;
        popup.computed_style.overflow_y = Overflow::Hidden;
        assert!(find_focus_node_with_bounds_by_key(&bar, "cell-1-0").is_some());
        assert!(find_node_with_bounds_by_key(&bar, "cell-1-0").is_none());

        let mut list = indexed_tree(2, 1);
        list.layout.height = 10.0;
        list.computed_style.overflow_y = Overflow::Hidden;
        bar.children[1].children.clear();
        bar.children[1].children.push(list);
        assert!(find_focus_node_with_bounds_by_key(&bar, "cell-0-0").is_some());
        assert!(find_focus_node_with_bounds_by_key(&bar, "cell-1-0").is_some());
    }

    #[test]
    fn tooltip_container_bounds_finds_innermost_clipping_ancestor() {
        use mesh_core_elements::style::Overflow;

        let mut root = indexed_tree(6, 8);
        assert_eq!(find_tooltip_container_bounds(&root, "cell-2-3"), None);
        assert_eq!(find_tooltip_container_bounds(&root, "missing"), None);

        root.computed_style.overflow_y = Overflow::Hidden;
        assert_eq!(
            find_tooltip_container_bounds(&root, "cell-2-3"),
            Some((0.0, 0.0, 160.0, 120.0))
        );

        root.children[2].computed_style.overflow_y = Overflow::Scroll;
        assert_eq!(
            find_tooltip_container_bounds(&root, "cell-2-3"),
            Some(find_node_bounds_by_key(&root, "row-2", 0.0, 0.0).unwrap())
        );

        assert_eq!(
            find_tooltip_container_bounds(&root, "row-2"),
            Some((0.0, 0.0, 160.0, 120.0))
        );
    }

    #[test]
    fn tooltip_target_lookup_matches_separate_owner_and_bounds_walks() {
        let mut root = indexed_tree(6, 8);
        root.children[4]
            .attributes
            .insert(Prop::Tooltip, "Inherited row tooltip".into());
        root.children[4].computed_style.transform.translate_x = 7.0;
        root.children[4].scroll_metrics.get_or_insert_default().x = 3.0;

        let (owner_key, text) = find_tooltip_by_key(&root, "cell-4-3").unwrap();
        let expected_owner = find_node_by_key(&root, &owner_key).unwrap();
        let expected_bounds = find_node_bounds_by_key(&root, &owner_key, 0.0, 0.0).unwrap();

        let target = find_tooltip_target_by_key(&root, "cell-4-3").unwrap();
        assert!(std::ptr::eq(target.owner, expected_owner));
        assert_eq!(target.text, text);
        assert_eq!(target.bounds, expected_bounds);
        assert!(find_tooltip_target_by_key(&root, "missing").is_none());
    }

    #[test]
    fn tooltip_target_cache_reuses_generation_and_refreshes_on_change() {
        let mut root = indexed_tree(4, 4);
        root.children[2]
            .attributes
            .insert(Prop::Tooltip, "Initial tooltip".into());
        let mut cache = TooltipTargetCache::default();

        let initial = cache.resolve(&root, "cell-2-3", 7, None).unwrap().clone();
        assert_eq!(initial.text.as_ref(), "Initial tooltip");
        let initial_text = Arc::clone(&initial.text);

        root.children[2]
            .attributes
            .insert(Prop::Tooltip, "Updated tooltip".into());
        assert_eq!(
            cache.resolve(&root, "cell-2-3", 7, None).unwrap(),
            &initial,
            "the same retained generation must reuse the cached snapshot"
        );
        assert!(Arc::ptr_eq(
            &cache.resolve(&root, "cell-2-3", 7, None).unwrap().text,
            &initial_text
        ));
        let refreshed = cache.resolve(&root, "cell-2-3", 8, None).unwrap();
        assert_eq!(refreshed.text.as_ref(), "Updated tooltip");
        assert!(
            !Arc::ptr_eq(&refreshed.text, &initial_text),
            "a new retained generation must refresh tree-derived fields"
        );

        cache.clear();
        assert_eq!(
            cache
                .resolve(&root, "cell-2-3", 8, None)
                .unwrap()
                .text
                .as_ref(),
            "Updated tooltip"
        );
        assert!(cache.resolve(&root, "missing", 8, None).is_none());
    }

    #[test]
    fn tooltip_target_cache_preserves_anonymous_owner_fallback() {
        let fallback = Some((5.0, 6.0, 15.0, 16.0));
        let mut root = WidgetNode::new("box");
        root.attributes.insert(Prop::Tooltip, "Anonymous".into());
        let mut child = WidgetNode::new("text");
        child.set_mesh_key("child");
        root.children.push(child);

        let mut cache = TooltipTargetCache::default();
        let target = cache.resolve(&root, "child", 1, fallback).unwrap();
        assert_eq!(target.bounds, fallback);
        assert_eq!(target.anchor, TooltipAnchor::Auto);
        assert_eq!(target.offset, None);
    }

    #[test]
    fn find_nodes_by_keys_matches_separate_lookups() {
        let root = indexed_tree(6, 8);
        let keys: std::collections::HashSet<&str> =
            ["row-2", "cell-4-3", "missing-key"].into_iter().collect();

        let found = find_nodes_by_keys(&root, &keys);

        assert_eq!(found.len(), 2, "the missing key must not appear");
        let (row_node, row_bounds) = found.get("row-2").expect("row-2 found");
        assert_eq!(row_node.mesh_key().unwrap(), "row-2");
        assert_eq!(
            row_bounds,
            &find_node_bounds_by_key(&root, "row-2", 0.0, 0.0).unwrap()
        );

        let (cell_node, cell_bounds) = found.get("cell-4-3").expect("cell-4-3 found");
        assert_eq!(cell_node.mesh_key().unwrap(), "cell-4-3");
        assert_eq!(
            cell_bounds,
            &find_node_bounds_by_key(&root, "cell-4-3", 0.0, 0.0).unwrap()
        );
    }

    #[test]
    fn find_nodes_on_paths_matches_the_full_search_and_finds_moved_nodes() {
        fn sorted<'a>(
            found: std::collections::HashMap<&'a str, (&'a WidgetNode, ContentBounds)>,
        ) -> Vec<(String, mesh_core_elements::NodeId, ContentBounds)> {
            let mut found: Vec<_> = found
                .into_iter()
                .map(|(key, (node, bounds))| (key.to_owned(), node.id, bounds))
                .collect();
            found.sort_by(|left, right| left.0.cmp(&right.0));
            found
        }
        let mut root = indexed_tree(6, 4);
        let mut paths = Vec::new();
        for index in 0..24 {
            let (x, y) = ((index % 4) as f32 * 20.0 + 5.0, (index / 4) as f32 * 20.0 + 5.0);
            paths.push(pointer_hit_test(&root, x, y).unwrap().path);
        }
        assert!(paths.iter().any(|path| path.len() > 2));
        let compare = |root: &WidgetNode| {
            for left in &paths {
                for right in &paths {
                    let keys = left.iter().chain(right).map(String::as_str).collect();
                    assert_eq!(
                        sorted(find_nodes_on_paths(root, &[left, right], &keys)),
                        sorted(find_nodes_by_keys(root, &keys)),
                    );
                }
            }
        };
        compare(&root);

        let wrapped = std::mem::take(&mut root.children);
        let mut wrapper = WidgetNode::new("box");
        wrapper.set_mesh_key("wrapper");
        wrapper.layout = root.layout;
        wrapper.children = wrapped;
        root.children = vec![wrapper].into();
        compare(&root);
    }

    #[test]
    fn find_nodes_by_keys_respects_transform_offsets() {
        let mut root = indexed_tree(3, 3);
        root.children[1].computed_style.transform.translate_x = 7.0;
        let keys: std::collections::HashSet<&str> = ["cell-1-1"].into_iter().collect();

        let found = find_nodes_by_keys(&root, &keys);

        let (_, bounds) = found.get("cell-1-1").expect("cell-1-1 found");
        assert_eq!(
            bounds,
            &find_node_bounds_by_key(&root, "cell-1-1", 0.0, 0.0).unwrap()
        );
    }

    #[test]
    fn transformed_pointer_bounds_match_the_shared_paint_geometry() {
        let mut root = WidgetNode::new("surface");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
        };
        let mut button = WidgetNode::new("button");
        button.set_mesh_key("button");
        button.layout = LayoutRect {
            x: 50.0,
            y: 20.0,
            width: 20.0,
            height: 20.0,
        };
        button.computed_style.transform.scale_x = 2.0;
        button.computed_style.transform.scale_y = 1.5;
        root.children.push(button);

        let bounds = find_node_bounds_by_key(&root, "button", 0.0, 0.0).expect("button bounds");
        assert_eq!(bounds, (40.0, 15.0, 80.0, 45.0));
        let hit = pointer_press_hit(&root, 75.0, 30.0);
        assert_eq!(hit.target.map(|target| target.key), Some("button"));
        assert_eq!(hit.target.map(|target| target.bounds), Some(bounds));
        assert_eq!(
            find_focusable_at(&root, 75.0, 30.0).as_deref(),
            Some("button")
        );
    }

    #[test]
    fn collapsed_transforms_are_not_targetable_or_focusable() {
        let mut root = WidgetNode::new("surface");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 80.0,
        };
        let mut button = WidgetNode::new("button");
        button.set_mesh_key("collapsed");
        button.layout = LayoutRect {
            x: 20.0,
            y: 20.0,
            width: 30.0,
            height: 20.0,
        };
        button.computed_style.transform.scale_x = 0.0;
        root.children.push(button);

        assert_eq!(find_node_bounds_by_key(&root, "collapsed", 0.0, 0.0), None);
        assert_eq!(find_focusable_at(&root, 25.0, 25.0), None);
        assert!(
            !collect_focus_traversal(&root)
                .iter()
                .any(|key| key == "collapsed")
        );
    }

    #[test]
    fn nested_rotation_uses_one_transform_for_hit_focus_and_clip_geometry() {
        let mut root = WidgetNode::new("surface");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 200.0,
        };
        let mut parent = WidgetNode::new("box");
        parent.layout = LayoutRect {
            x: 50.0,
            y: 50.0,
            width: 100.0,
            height: 100.0,
        };
        parent.computed_style.transform.rotation = std::f32::consts::FRAC_PI_2;
        parent.computed_style.overflow_x = mesh_core_elements::style::Overflow::Hidden;
        parent.computed_style.overflow_y = mesh_core_elements::style::Overflow::Hidden;

        let mut child = WidgetNode::new("button");
        child.set_mesh_key("child");
        child.layout = LayoutRect {
            x: 80.0,
            y: 80.0,
            width: 20.0,
            height: 20.0,
        };
        let parent_world = node_world_transform(root_transform(0.0, 0.0), &parent);
        let child_parent = child_world_transform(parent_world, &parent);
        let child_world = node_world_transform(child_parent, &child);
        let point = child_world.transform_point(10.0, 10.0);
        parent.children.push(child);
        root.children.push(parent);

        let hit = pointer_press_hit(&root, point.0, point.1);
        assert_eq!(hit.target.map(|target| target.key), Some("child"));
        assert_eq!(
            find_focusable_at(&root, point.0, point.1).as_deref(),
            Some("child")
        );
        assert_eq!(
            find_node_path_at(&root, point.0, point.1),
            Some(vec!["child".into()])
        );
    }

    #[test]
    fn disabled_and_inert_targets_are_filtered_across_interaction_queries() {
        let mut root = WidgetNode::new("surface");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
        };

        let mut disabled = WidgetNode::new("button");
        disabled.set_mesh_key("disabled");
        disabled
            .attributes
            .insert(Prop::AriaDisabled, "true".into());
        disabled.attributes.insert(Prop::Tooltip, "Disabled".into());
        disabled
            .event_handlers
            .insert("click".into(), "activate".into());
        disabled.layout = LayoutRect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 30.0,
        };
        root.children.push(disabled);

        let mut inert = WidgetNode::new("box");
        inert.set_mesh_key("inert");
        inert.attributes.insert(Prop::Inert, "true".into());
        inert.layout = LayoutRect {
            x: 100.0,
            y: 10.0,
            width: 80.0,
            height: 60.0,
        };
        inert.computed_style.overflow_y = mesh_core_elements::style::Overflow::Scroll;
        inert.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            max_y: 20.0,
            content_height: 80.0,
            ..Default::default()
        });
        let mut descendant = WidgetNode::new("button");
        descendant.set_mesh_key("inert-descendant");
        descendant
            .event_handlers
            .insert("click".into(), "activate".into());
        descendant.layout = LayoutRect {
            x: 5.0,
            y: 5.0,
            width: 30.0,
            height: 20.0,
        };
        inert.children.push(descendant);
        root.children.push(inert);

        assert!(pointer_press_hit(&root, 20.0, 20.0).target.is_none());
        assert!(pointer_event_handler_hit(&root, 20.0, 20.0, "click").is_none());
        assert_eq!(find_event_handler(&root, "disabled", "click"), None);
        assert_eq!(find_event_handler(&root, "inert-descendant", "click"), None);
        assert_eq!(find_focusable_at(&root, 20.0, 20.0), None);
        assert!(
            !collect_focus_traversal(&root)
                .iter()
                .any(|key| key == "disabled" || key == "inert-descendant")
        );
        assert_eq!(find_tooltip_text_by_key(&root, "disabled"), None);
        assert_eq!(find_node_bounds_by_key(&root, "disabled", 0.0, 0.0), None);
        assert_eq!(find_scrollable_at(&root, 110.0, 20.0), None);
        assert!(pointer_press_hit(&root, 110.0, 20.0).target.is_none());
    }

    #[test]
    fn phase87_tooltip_attribute_participates_in_inherited_tooltip_lookup() {
        let mut owner = WidgetNode::new("box");
        owner.set_mesh_key("owner");
        owner
            .attributes
            .insert(Prop::Tooltip, "Open details".into());

        let mut child = WidgetNode::new("icon");
        child.set_mesh_key("child");
        owner.children.push(child);

        assert_eq!(
            find_tooltip_text_by_key(&owner, "child").as_deref(),
            Some("Open details")
        );
        assert_eq!(
            find_tooltip_by_key(&owner, "child"),
            Some(("owner".into(), "Open details".into()))
        );
    }

    #[test]
    fn tooltip_disabled_attribute_suppresses_title_and_accessible_label() {
        let mut node = WidgetNode::new("button");
        node.set_mesh_key("button");
        node.attributes.insert(Prop::Title, "Open".into());
        node.attributes.insert(Prop::AriaLabel, "Open".into());
        node.attributes
            .insert(Prop::DataTooltipDisabled, "true".into());

        assert_eq!(node_tooltip_text(&node), None);
        assert_eq!(find_tooltip_text_by_key(&node, "button"), None);
    }

    #[test]
    fn aria_label_on_a_button_with_visible_text_children_is_not_a_redundant_tooltip() {
        // e.g. clock-button.mesh: <button aria-label="{clock_aria_label}">
        // wrapping <text>{clock_time}</text><text>{clock_date}</text> — the
        // button already shows its own text on screen, so aria-label (the
        // AT-only accessible name, per docs/spec/09-accessibility.md) must
        // not also surface as a hover tooltip repeating it.
        let mut button = WidgetNode::new("button");
        button.set_mesh_key("clock-button");
        button
            .attributes
            .insert(Prop::AriaLabel, "10:32 AM, Monday August 24".into());

        let time_text = WidgetNode::new("text");
        button.children.push(time_text);

        assert_eq!(node_tooltip_text(&button), None);
    }

    #[test]
    fn title_attribute_still_wins_even_with_visible_text_children() {
        let mut button = WidgetNode::new("button");
        button.set_mesh_key("button");
        button
            .attributes
            .insert(Prop::Title, "Open audio controls".into());

        let label_text = WidgetNode::new("text");
        button.children.push(label_text);

        assert_eq!(
            node_tooltip_text(&button).as_deref(),
            Some("Open audio controls")
        );
    }

    #[test]
    fn container_without_own_tooltip_does_not_fall_back_to_aggregated_children_label() {
        let mut container = WidgetNode::new("row");
        container.set_mesh_key("container");
        // Simulates the ARIA-style accessible name a wrapper gets once its
        // accessibility snapshot concatenates every descendant's visible
        // text — meaningful for assistive tech, not for a hover tooltip.
        container.accessibility.label = Some("Clock Settings Volume".into());

        let child = WidgetNode::new("button");
        container.children.push(child);

        assert_eq!(node_tooltip_text(&container), None);
    }

    #[test]
    fn an_empty_container_shows_no_tooltip_for_its_accessible_name() {
        let mut container = WidgetNode::new("row");
        container.set_mesh_key("windows");
        container
            .attributes
            .insert(Prop::AriaLabel, "Open windows".into());
        assert_eq!(node_tooltip_text(&container), None);

        container.attributes.insert(Prop::Title, "Windows".into());
        assert_eq!(node_tooltip_text(&container).as_deref(), Some("Windows"));
    }

    #[test]
    fn a_text_leaf_does_not_shadow_its_control_tooltip_with_its_own_content() {
        let mut label = WidgetNode::new("text");
        label.set_mesh_key("label");
        label.attributes.insert(Prop::Content, "Wi-Fi".into());
        label.accessibility.label = Some("Wi-Fi".into());
        label.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 80.0,
            height: 20.0,
        };
        assert_eq!(node_tooltip_text(&label), None);

        let mut button = WidgetNode::new("button");
        button.set_mesh_key("wifi");
        button
            .attributes
            .insert(Prop::Title, "Open the Wi-Fi page".into());
        button.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 56.0,
        };
        button.children.push(label);

        let hit = pointer_hit_test(&button, 20.0, 10.0).expect("pointer over the label");
        assert_eq!(
            hit.tooltip,
            Some(("wifi".to_string(), "Open the Wi-Fi page".to_string())),
            "hovering a line of the item must keep the item's own tooltip"
        );
    }

    #[test]
    fn leaf_node_still_falls_back_to_accessible_label_for_tooltip() {
        let mut leaf = WidgetNode::new("button");
        leaf.set_mesh_key("leaf");
        leaf.accessibility.role = mesh_core_elements::AccessibilityRole::Button;
        leaf.accessibility.label = Some("Mute".into());

        assert_eq!(node_tooltip_text(&leaf).as_deref(), Some("Mute"));
    }

    #[test]
    fn hidden_portal_placeholder_does_not_block_previous_sibling_hit_target() {
        let mut root = WidgetNode::new("stack");
        root.set_mesh_key("root");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 80.0,
        };

        let mut button = WidgetNode::new("button");
        button.set_mesh_key("button");
        button
            .event_handlers
            .insert("click".into(), "onClick".into());
        button.layout = LayoutRect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 40.0,
        };

        let mut placeholder = WidgetNode::new("box");
        placeholder.set_mesh_key("portal");
        placeholder.attributes.insert(Prop::Hidden, "true".into());
        placeholder.layout = LayoutRect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 40.0,
        };

        root.children.push(button);
        root.children.push(placeholder);

        assert_eq!(
            find_node_path_at(&root, 30.0, 30.0),
            Some(vec!["root".into(), "button".into()])
        );
    }

    #[test]
    fn inspector_hit_finds_deepest_non_interactive_node_and_its_bounds() {
        let mut root = WidgetNode::new("column");
        root.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
        };
        let mut card = WidgetNode::new("box");
        card.layout = LayoutRect {
            x: 20.0,
            y: 10.0,
            width: 80.0,
            height: 40.0,
        };
        let mut label = WidgetNode::new("text");
        label.layout = LayoutRect {
            x: 30.0,
            y: 18.0,
            width: 50.0,
            height: 16.0,
        };
        card.children.push(label);
        root.children.push(card);

        let hit = inspect_hit_test(&root, 40.0, 24.0).expect("text should be inspectable");
        assert_eq!(hit.node.tag, "text");
        assert_eq!(hit.bounds, (30.0, 18.0, 80.0, 34.0));
    }
}

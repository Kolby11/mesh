use mesh_core_elements::{
    AffineClipStack, AffineTransform, InteractionTarget, NodeEligibility, WidgetNode,
    child_transform, node_clip, node_eligibility, node_layout_bounds, node_transform,
    root_transform,
};

mod accessibility_audit;
mod arrow;
mod behavior;
mod focus;
mod frame;
mod hit_test;
mod scope;
mod scroll;
mod transaction;

pub use accessibility_audit::{
    AccessibilityFinding, AccessibilitySeverity, audit_accessibility, contrast_ratio,
    focus_is_visible,
};
pub use arrow::{ArrowDirection, arrow_focus_target, scroll_containers_around};
pub use behavior::{
    ControlAction, ControlState, ELEMENT_BEHAVIOR_TABLE, ElementBehaviorAction, ElementBehaviorEntry,
    ElementBehaviorState, ElementKeyBehavior, InputEdit, InputState, KeyInput, KeyPhase, MenuAction,
    MenuState, RovingStep, SliderState, apply_text_insert, caret_stops,
    dispatch_element_key, element_behavior, handle_input_key, handle_slider_key,
    handle_slider_key_with_bindings, key_matches_any_binding, key_matches_binding,
};

pub use scope::{
    active_modal_scope, initial_focus_target, menu_for_key, menu_items, menu_label, nested_menu,
    open_focus_scopes, parent_menu_trigger, scope_contains, scope_focus_traversal,
};

pub use focus::{
    collect_focus_traversal, collect_focus_traversal_from, find_focusable_at, next_focus_target,
    tab_group_items,
};
pub use frame::{
    InteractionFrame, InteractionFrameError, InteractionFramePhase, InteractionPhaseStamp,
    InteractionStateSnapshot,
};
pub use hit_test::find_click_handler;
pub use hit_test::{
    InspectHit, PaintedExtents, PointerEventHandlerHit, PointerHit, PointerPressHit,
    PointerPressNode, TooltipRenderTarget, TooltipTarget, TooltipTargetCache, find_event_handler,
    find_focus_node_with_bounds_by_key, find_node_bounds_by_key, find_node_bounds_by_path,
    find_node_by_key, find_node_path_at, find_node_with_bounds_by_key, find_nodes_by_keys, find_nodes_on_paths,
    find_tooltip_by_key, find_tooltip_container_bounds, find_tooltip_target_by_key,
    find_tooltip_text_by_key, inspect_hit_test, is_editable_input_key, is_input_key, is_slider_key,
    namespace_event_handlers, node_is_source, pointer_event_handler_hit,
    pointer_event_handler_hit_pruned, pointer_hit_test, pointer_hit_test_pruned,
    pointer_cursor_at, pointer_input_bounds, pointer_press_hit, pointer_press_hit_pruned, retain_hover_path,
    source_element_tag,
};
pub use mesh_core_elements::node_can_receive_target;
pub(crate) use mesh_core_elements::node_clips_children;
pub use scroll::{
    RetainedOverflow, ScrollableHit, ScrollbarAxis, ScrollbarHit, annotate_overflow_node,
    annotate_overflow_tree, find_scrollable_at, find_scrollable_at_with_limits, find_scrollbar_at,
    measure_content_size, scroll_into_view_offsets, scroll_limits,
};
pub use transaction::{
    FocusDecision, GestureKind, InteractionDecision, InteractionDelta, InteractionDirty,
    InteractionDirtyFlags, InteractionInvalidation, InteractionState, InteractionTransaction,
    OwnershipDecision, PointerCaptureDecision, PressOrigin, ScrollOwner,
};

pub type ContentBounds = (f32, f32, f32, f32);

pub(crate) fn node_local_rect(node: &WidgetNode) -> mesh_core_elements::LayoutRect {
    mesh_core_elements::LayoutRect {
        x: 0.0,
        y: 0.0,
        width: node.layout.width.max(0.0),
        height: node.layout.height.max(0.0),
    }
}

pub(crate) fn node_has_layout_geometry(node: &WidgetNode) -> bool {
    node.layout.width.is_finite()
        && node.layout.height.is_finite()
        && node.layout.width > 0.0
        && node.layout.height > 0.0
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollOffsetState {
    pub x: f32,
    pub y: f32,
}

pub(crate) fn union_bounds(existing: Option<ContentBounds>, next: ContentBounds) -> ContentBounds {
    match existing {
        Some((min_x, min_y, max_x, max_y)) => (
            min_x.min(next.0),
            min_y.min(next.1),
            max_x.max(next.2),
            max_y.max(next.3),
        ),
        None => next,
    }
}

pub(crate) fn intersect_bounds(a: ContentBounds, b: ContentBounds) -> Option<ContentBounds> {
    let left = a.0.max(b.0);
    let top = a.1.max(b.1);
    let right = a.2.min(b.2);
    let bottom = a.3.min(b.3);
    if right <= left || bottom <= top {
        None
    } else {
        Some((left, top, right, bottom))
    }
}

pub(crate) fn node_rect_with_transform(
    node: &WidgetNode,
    transform: AffineTransform,
) -> ContentBounds {
    let rect = node_layout_bounds(node, transform);
    (
        rect.x,
        rect.y,
        rect.x + rect.width.max(0.0),
        rect.y + rect.height.max(0.0),
    )
}

pub(crate) fn node_contains_with_transform(
    node: &WidgetNode,
    transform: AffineTransform,
    x: f32,
    y: f32,
) -> bool {
    let Some(inverse) = transform.inverse() else {
        return false;
    };
    let (local_x, local_y) = inverse.transform_point(x, y);
    if !(local_x >= 0.0
        && local_x < node.layout.width
        && local_y >= 0.0
        && local_y < node.layout.height)
    {
        return false;
    }
    match mesh_core_elements::ShapeGeometry::from_node(node) {
        Some(shape) => shape.contains(local_x, local_y),
        // A shape paints only its geometry, so one with none has no hit area.
        None => node.tag != "shape",
    }
}

pub(crate) fn node_world_transform(parent: AffineTransform, node: &WidgetNode) -> AffineTransform {
    node_transform(parent, node)
}

pub(crate) fn child_world_transform(
    node_world: AffineTransform,
    node: &WidgetNode,
) -> AffineTransform {
    let scroll = node.resolved_scroll_metrics();
    child_transform(node_world, node, scroll.x, scroll.y)
}

pub(crate) fn push_node_clip(
    clips: &AffineClipStack,
    node: &WidgetNode,
    node_world: AffineTransform,
) -> AffineClipStack {
    if node_clips_children(node) {
        clips.push(node_clip(node, node_world))
    } else {
        clips.clone()
    }
}

pub(crate) fn node_allows(node: &WidgetNode, target: InteractionTarget) -> bool {
    node_eligibility(node).allows(target)
}

/// Whether a search for `target` goes on into `node`.
pub(crate) fn node_admits(node: &WidgetNode, target: InteractionTarget) -> bool {
    node_eligibility(node).admits(target)
}

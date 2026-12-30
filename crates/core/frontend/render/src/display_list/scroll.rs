use crate::shape_geometry::is_translation;
use mesh_core_elements::style::{BlendMode, Position};
use mesh_core_elements::{AffineTransform, WidgetNode};

/// Content-space retention currently admits translation-only subtrees without
/// fixed descendants or backdrop readback dependencies. Nested scrollers
/// retain their existing geometry inside the outer content coordinate space.
/// Everything else keeps the established cumulative-affine rebuild path.
pub(super) fn can_retain_scroll_content(node: &WidgetNode, world: AffineTransform) -> bool {
    may_retain_scroll_content(node, world) && plain_content(node)
}

/// The part of [`can_retain_scroll_content`] that `node` alone decides.
pub(super) fn may_retain_scroll_content(node: &WidgetNode, world: AffineTransform) -> bool {
    let scroll = node.resolved_scroll_metrics();
    (scroll.max_x > f32::EPSILON || scroll.max_y > f32::EPSILON)
        && (node.computed_style.overflow_x.clips_contents()
            || node.computed_style.overflow_y.clips_contents())
        && is_translation(world)
}

pub(super) fn plain_content(node: &WidgetNode) -> bool {
    super::build::node_is_explicitly_hidden(node)
        || (is_plain(node) && node.children.iter().all(plain_content))
}

/// The part of [`plain_content`] that `node` alone decides, when it is visible.
pub(super) fn is_plain(node: &WidgetNode) -> bool {
    let style = &node.computed_style;
    node.open_motion().is_none()
        && style.position != Position::Fixed
        && style.transform.is_translation_only()
        && style.mix_blend_mode == BlendMode::Normal
        && style.filter.blur_radius == 0.0
        && !mesh_core_elements::ShapeGeometry::clips_children(node)
        && !node
            .attributes
            .get(mesh_core_elements::Prop::Material)
            .is_some_and(|source| !source.trim().is_empty())
        && !node.attributes.contains_key(mesh_core_elements::Prop::RenderSource)
        && style.backdrop_filter.blur_radius == 0.0
        && !style.backdrop_filter.has_refraction()
        && style.backdrop_filter.grain == 0.0
}

// A signed logical clip used only while retaining content. The viewport is
// applied at replay, so it must not prune commands during construction.
pub(super) const CONTENT_CLIP: super::DisplayListClip = super::DisplayListClip {
    x: -536_870_912,
    y: -536_870_912,
    width: 1_073_741_824,
    height: 1_073_741_824,
};

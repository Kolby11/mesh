use super::sequence::PaintSequence;
use mesh_core_elements::style::{BackgroundPaint, Corners};
use mesh_core_elements::{
    AffineClip, AffineTransform, LayoutRect, WidgetNode, node_clips_children, paint_child_transform, paint_node_layout_bounds,
    paint_node_transform, root_transform,
};

use super::build::*;
use super::paint_node::intersect_display_clip;
use super::signature::*;
use super::types::*;
use crate::shape_geometry::{clipped_outline_bands, is_translation, normalize_corners};
use crate::{DeviceRect, FractionalScale, RenderObjectDirtySummary};

/// A compositor blurs a region fully or not at all, so an element's glass
/// comes and goes halfway through its fade.
const MIN_BLURRED_OPACITY: f32 = 0.5;

/// Compositor blur regions read off the widget tree, not `paint_commands`: a
/// scoped update rebuilds only the dirty subtree, so deriving from commands
/// intermittently yields an empty set, which `org_kde_kwin_blur` reads as "blur
/// the whole surface". `offset_x`/`offset_y` must be the paint origin the
/// display list was built with, or the rects miss the painted content.
/// `refraction_source` matches the display list's: a refracting element that
/// samples the source paints its own backdrop and exports no region.
pub fn backdrop_blur_regions_from_tree(
    root: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    surface: DamageRect,
    refraction_source: bool,
) -> Vec<DamageRect> {
    let mut regions = Vec::new();
    let viewport = surface_clip(surface);
    collect_backdrop_blur_regions_with_transform(
        root,
        root_transform(offset_x, offset_y),
        viewport,
        viewport,
        refraction_source,
        &[],
        false,
        1.0,
        &mut regions,
    );
    regions
}

fn collect_backdrop_blur_regions_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    clip: DisplayListClip,
    viewport: DisplayListClip,
    refraction_source: bool,
    ancestors: &[AffineClip],
    masked: bool,
    group_opacity: f32,
    regions: &mut Vec<DamageRect>,
) {
    let opacity = group_opacity * node.computed_style.opacity;
    if node_is_explicitly_hidden(node) || opacity < MIN_BLURRED_OPACITY {
        return;
    }
    let world_transform = paint_node_transform(parent_transform, node);
    let layout = paint_node_layout_bounds(node, world_transform);

    let backdrop = node.computed_style.backdrop_filter;
    if !masked
        && backdrop.blur_radius > 0.0
        && !(backdrop.has_refraction() && refraction_source)
        && node.paint_layout().width > 0.0
        && node.paint_layout().height > 0.0
        && clip.width > 0
        && clip.height > 0
    {
        for rect in clipped_outline_bands(
            &mesh_core_elements::paint_node_clip(node, world_transform),
            ancestors,
            DeviceRect::new(clip.x, clip.y, clip.width, clip.height),
        ) {
            if !regions.contains(&rect) {
                regions.push(rect);
            }
        }
    }

    let clips_contents = node_clips_children(node);
    let child_clip = if clips_contents {
        intersect_display_clip(clip, layout_to_display_clip(layout))
    } else {
        clip
    };
    let scroll = node.resolved_scroll_metrics();
    let child_transform = paint_child_transform(world_transform, node, scroll.x, scroll.y);
    let masks_children = masked || mesh_core_elements::ShapeGeometry::clips_children(node);
    let mut extended;
    let ancestors = if !masks_children
        && !node.children.is_empty()
        && clips_contents
        && (node.computed_style.border_radius != Corners::zero()
            || !is_translation(world_transform))
    {
        extended = ancestors.to_vec();
        extended.push(mesh_core_elements::paint_node_clip(node, world_transform));
        extended.as_slice()
    } else {
        ancestors
    };
    for child in &node.children {
        let (transform, (clip, ancestors, masked)) = child_paint_space(
            child,
            child_transform,
            (child_clip, ancestors, masks_children),
            (viewport, &[][..], false),
        );
        collect_backdrop_blur_regions_with_transform(
            child,
            transform,
            clip,
            viewport,
            refraction_source,
            ancestors,
            masked,
            opacity,
            regions,
        );
    }
}

/// Regions for nodes with an active `backdrop-filter`. Disjoint nodes stay
/// separate so the compositor is not asked to blur transparent gaps between
/// popup items. Negative origins clamp to 0 with the clipped leading edge
/// subtracted, so partially off-screen nodes do not snap to the corner.
pub fn backdrop_blur_regions(commands: &[DisplayPaintCommand]) -> Vec<DamageRect> {
    let samples_source: Vec<_> = commands
        .iter()
        .filter(|cmd| cmd.kind == DisplayPaintCommandKind::ApplyBackdropRefraction)
        .map(|cmd| cmd.node.id)
        .collect();
    let mut regions = Vec::new();
    for cmd in commands {
        if cmd.node.style.backdrop_filter.blur_radius <= 0.0
            || samples_source.contains(&cmd.node.id)
            || cmd.node.ancestor_clips.iter().any(|clip| clip.mask.is_some())
        {
            continue;
        }
        for rect in rounded_blur_regions(cmd) {
            if !regions.contains(&rect) {
                regions.push(rect);
            }
        }
    }
    regions
}

/// Approximate a rounded painted shape with `wl_region` rectangles, so a fully
/// rounded 36×36 node masks as a circle. Rectangular nodes stay one rect.
pub(super) fn rounded_blur_regions(command: &DisplayPaintCommand) -> Vec<DamageRect> {
    let clip = command.clip;
    let node = &command.node;
    clipped_outline_bands(
        &AffineClip {
            transform: node.transform,
            rect: node.local_layout,
            radii: node.style.border_radius,
            shapes: node.style.corner_shape,
            mask: None,
        },
        &node.ancestor_clips,
        DeviceRect::new(clip.x, clip.y, clip.width, clip.height),
    )
}

pub(super) fn intersect_damage_rect(left: DamageRect, right: DamageRect) -> Option<DamageRect> {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let right_edge = left
        .x
        .saturating_add(left.width)
        .min(right.x.saturating_add(right.width));
    let bottom_edge = left
        .y
        .saturating_add(left.height)
        .min(right.y.saturating_add(right.height));
    if right_edge <= x || bottom_edge <= y {
        return None;
    }
    Some(DamageRect {
        x,
        y,
        width: right_edge - x,
        height: bottom_edge - y,
    })
}

/// The pane inflated by the combined displacement and blur-kernel reach,
/// projected into its backdrop root.
pub(super) fn backdrop_read_region(
    node: &DisplayPaintNode,
    surface: DamageRect,
) -> Option<DamageRect> {
    let filter = node.style.backdrop_filter;
    let reach = filter.blur_radius * 3.0 + filter.refraction_reach();
    if reach <= 0.0 {
        return None;
    }
    let pad = reach.ceil().min(i32::MAX as f32);
    let local = node.local_layout;
    let layout = node.transform.transform_rect(LayoutRect {
        x: local.x - pad,
        y: local.y - pad,
        width: local.width + 2.0 * pad,
        height: local.height + 2.0 * pad,
    });
    let rect = FractionalScale::identity()
        .device_layout_rect(layout)
        .to_nonnegative_damage_rect()?;
    clip_rect(rect, surface)
}

/// Whether replaying this command writes pixels. Conservative: over-reporting
/// only costs an identity blur pass.
pub(super) fn display_command_paints_pixels(command: &DisplayPaintCommand) -> bool {
    if matches!(
        command.kind,
        DisplayPaintCommandKind::ApplyBackdropFilterInSurface
            | DisplayPaintCommandKind::ApplyBackdropRefraction
            | DisplayPaintCommandKind::ApplyBackdropRim
    ) {
        return true;
    }
    if !command.kind.draws_content() {
        return false;
    }
    if command.kind == DisplayPaintCommandKind::Scrollbars {
        return true;
    }
    let style = &command.node.style;
    node_paints_own_pixels(command)
        || style.backdrop_filter.blur_radius > 0.0
        || style.backdrop_filter.has_refraction()
}

fn node_paints_own_pixels(command: &DisplayPaintCommand) -> bool {
    let style = &command.node.style;
    !matches!(command.node.content, DisplayPaintContent::None)
        || style.background_color.a > 0
        || !matches!(style.background_paint, BackgroundPaint::None)
        || style.border_color.paints(&style.border_width)
        || !style.box_shadow.is_none()
        || style
            .additional_box_shadows
            .iter()
            .any(|shadow| !shadow.is_none())
        || !style.outline.is_none()
}

/// The smallest rect, in the surface's logical pixels, holding everything the
/// surface's `backdrop-filter` panes read: each pane inflated by its blur and
/// refraction reach, clipped to `surface`. `None` when no pane reads the
/// backdrop. Ancestor clips are ignored, so the extent may only overestimate.
pub fn backdrop_read_extent(
    commands: &[DisplayPaintCommand],
    surface: DamageRect,
) -> Option<DamageRect> {
    let mut extent: Option<DamageRect> = None;
    for command in commands {
        let filter = command.node.style.backdrop_filter;
        if filter.blur_radius <= 0.0 && !filter.has_refraction() {
            continue;
        }
        let pad = (filter.blur_radius.max(0.0) * 3.0 + filter.refraction_reach())
            .ceil()
            .min(i32::MAX as f32);
        let local = command.node.local_layout;
        let layout = command.node.transform.transform_rect(LayoutRect {
            x: local.x - pad,
            y: local.y - pad,
            width: local.width + 2.0 * pad,
            height: local.height + 2.0 * pad,
        });
        let Some(rect) = FractionalScale::identity()
            .device_layout_rect(layout)
            .to_nonnegative_damage_rect()
            .and_then(|rect| clip_rect(rect, surface))
        else {
            continue;
        };
        extent = Some(extent.map_or(rect, |extent| {
            let x = extent.x.min(rect.x);
            let y = extent.y.min(rect.y);
            DamageRect {
                x,
                y,
                width: (extent.x.saturating_add(extent.width))
                    .max(rect.x.saturating_add(rect.width))
                    - x,
                height: (extent.y.saturating_add(extent.height))
                    .max(rect.y.saturating_add(rect.height))
                    - y,
            }
        }));
    }
    extent
}

/// Whether these commands show the unmodified backdrop source across `rect`,
/// in the surface's logical pixels: an opaque, unclipped `refract(0px 0px)`
/// pane covers it and no later command paints there. Glass on a higher layer
/// may then sample the same source for that area (spec 04 §11).
pub fn backdrop_source_covers(commands: &[DisplayPaintCommand], rect: LayoutRect) -> bool {
    let within = |outer: LayoutRect| {
        outer.x <= rect.x
            && outer.y <= rect.y
            && outer.x + outer.width >= rect.x + rect.width
            && outer.y + outer.height >= rect.y + rect.height
    };
    let clip_rect = |clip: DisplayListClip| LayoutRect {
        x: clip.x as f32,
        y: clip.y as f32,
        width: clip.width as f32,
        height: clip.height as f32,
    };
    let mut layers = 0usize;
    let mut source = None;
    for command in commands {
        match command.kind {
            DisplayPaintCommandKind::PushCompositingLayer
            | DisplayPaintCommandKind::PushFilterLayer => layers += 1,
            DisplayPaintCommandKind::PopCompositingLayer
            | DisplayPaintCommandKind::PopFilterLayer => layers = layers.saturating_sub(1),
            _ => {}
        }
        let node = &command.node;
        let clip = clip_rect(command.clip);
        if source.is_none() {
            let filter = node.style.backdrop_filter;
            if command.kind == DisplayPaintCommandKind::ApplyBackdropRefraction
                && layers == 0
                && filter.blur_radius <= 0.0
                && filter.refract_edge <= 0.0
                && filter.grain <= 0.0
                && node.ancestor_clips.is_empty()
                && within(node.layout)
                && within(clip)
            {
                source = Some(node.id);
            }
            continue;
        }
        let paints = if source == Some(node.id) && command.kind == DisplayPaintCommandKind::Node {
            node_paints_own_pixels(command)
        } else {
            display_command_paints_pixels(command)
        };
        let apart = clip.x >= rect.x + rect.width
            || clip.y >= rect.y + rect.height
            || clip.x + clip.width <= rect.x
            || clip.y + clip.height <= rect.y;
        if paints && !apart {
            return false;
        }
    }
    source.is_some()
}

fn refraction_corner_regions(
    command: &DisplayPaintCommand,
    surface: DamageRect,
) -> smallvec::SmallVec<[RefractionCorner; 4]> {
    let layout = command.node.layout;
    let radii = normalize_corners(
        layout.width,
        layout.height,
        command.node.style.border_radius,
    );
    let clip = crate::DeviceRect::new(
        command.clip.x,
        command.clip.y,
        command.clip.width,
        command.clip.height,
    )
    .to_nonnegative_damage_rect()
    .and_then(|clip| intersect_damage_rect(clip, surface));
    let lens = FractionalScale::identity()
        .device_layout_rect(layout)
        .to_nonnegative_damage_rect()
        .and_then(|bounds| intersect_damage_rect(bounds, clip?));
    if command.node.requires_affine_paint() {
        // A transformed straight edge or ancestor arc can cross any part of
        // the lens bounds. Reproduce its antialias coverage under one clip.
        return lens
            .into_iter()
            .map(|lens| RefractionCorner { corner: lens, lens })
            .collect();
    }
    [
        (radii.top_left, false, false),
        (radii.top_right, true, false),
        (radii.bottom_left, false, true),
        (radii.bottom_right, true, true),
    ]
    .into_iter()
    .filter_map(move |(radius, right, bottom)| {
        if radius <= 0.0 {
            return None;
        }
        // Device rounding can put arc coverage just past its logical tangent.
        let extent = radius.ceil() + 2.0;
        let width = extent.min(layout.width);
        let height = extent.min(layout.height);
        let corner = LayoutRect {
            x: layout.x + if right { layout.width - width } else { 0.0 },
            y: layout.y + if bottom { layout.height - height } else { 0.0 },
            width,
            height,
        };
        let rect = FractionalScale::identity()
            .device_layout_rect(corner)
            .to_nonnegative_damage_rect()?;
        Some(RefractionCorner {
            corner: intersect_damage_rect(rect, clip?)?,
            lens: lens?,
        })
    })
    .collect()
}

/// In-surface blur inputs and rounded wallpaper lens corners whose coverage
/// depends on the replay clip.
pub(super) fn compute_backdrop_regions(
    commands: &PaintSequence<DisplayPaintCommand>,
    surface: DamageRect,
) -> (Vec<BackdropRegion>, Vec<RefractionCorner>) {
    let mut regions = Vec::new();
    let mut corners = Vec::new();
    let mut roots = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        match command.kind {
            DisplayPaintCommandKind::PushCompositingLayer
            | DisplayPaintCommandKind::PushFilterLayer => {
                let clip = command.clip;
                let bounds = crate::DeviceRect::new(clip.x, clip.y, clip.width, clip.height)
                    .to_nonnegative_damage_rect()
                    .and_then(|rect| intersect_damage_rect(rect, surface))
                    .unwrap_or_default();
                roots.push((command.node.id, index + 1, bounds));
            }
            DisplayPaintCommandKind::PopCompositingLayer
            | DisplayPaintCommandKind::PopFilterLayer => {
                roots.pop();
            }
            _ => {}
        }
        if command.kind == DisplayPaintCommandKind::ApplyBackdropRefraction {
            corners.extend(refraction_corner_regions(command, surface));
            continue;
        }
        if !command.kind.is_backdrop_filter() {
            continue;
        }
        let (start, root) = roots
            .iter()
            .rev()
            .find(|(owner, _, _)| {
                command.node.group_backdrop.is_none() || *owner != command.node.id
            })
            .map_or((0, surface), |&(_, start, bounds)| (start, bounds));
        let Some(region) = backdrop_read_region(&command.node, root) else {
            continue;
        };
        // Beyond an isolated root the native filter can sample transparent pixels.
        let interior = region.x > root.x
            && region.y > root.y
            && region.right() < root.right()
            && region.bottom() < root.bottom();
        let has_varying_input = commands
            .iter_from(start)
            .take(index - start)
            .any(|earlier| {
                use DisplayPaintCommandKind::*;
                match earlier.kind {
                    PushFilterLayer | PushCompositingLayer | PushScrollContent => {
                        if earlier.node.id == command.node.id
                            && command.node.group_backdrop.is_some()
                        {
                            return false;
                        }
                        let clip = earlier.clip;
                        DeviceRect::new(clip.x, clip.y, clip.width, clip.height)
                            .to_nonnegative_damage_rect()
                            .is_some_and(|bounds| bounds.intersects(region))
                    }
                    _ => {
                        display_command_paints_pixels(earlier)
                            && command_bounds(earlier).intersects(region)
                            && !(interior
                                && super::scroll_shift::uniform_paint_covers_region(
                                    earlier, region,
                                ))
                    }
                }
            });
        // A blur or lens leaves a uniform input as it is; a tone does not.
        if has_varying_input || command.node.style.backdrop_filter.declared_tone().is_some() {
            regions.push(BackdropRegion {
                node_id: command.node.id,
                region,
            });
        }
    }
    (regions, corners)
}

/// Half-open command range per layer. Ranges nest but never interleave, since
/// they come from a tree walk.
pub(super) fn collect_layer_scopes(
    commands: &PaintSequence<DisplayPaintCommand>,
) -> Vec<(usize, usize)> {
    let mut scopes = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        match command.kind {
            DisplayPaintCommandKind::PushCompositingLayer
            | DisplayPaintCommandKind::PushScrollContent
            | DisplayPaintCommandKind::PushFilterLayer => open.push(index),
            DisplayPaintCommandKind::PopCompositingLayer
            | DisplayPaintCommandKind::PopScrollContent
            | DisplayPaintCommandKind::PopFilterLayer => {
                if let Some(start) = open.pop() {
                    scopes.push((start, index.saturating_add(1)));
                }
            }
            _ => {}
        }
    }
    scopes.sort_unstable();
    scopes
}

/// Taken from each push command's clip, already inflated by the kernel reach.
pub(super) fn filter_layer_regions(
    commands: &PaintSequence<DisplayPaintCommand>,
    scopes: &[(usize, usize)],
    surface: DamageRect,
) -> Vec<DamageRect> {
    scopes
        .iter()
        .filter_map(|&(start, _)| {
            let push = commands.get(start)?;
            if push.kind != DisplayPaintCommandKind::PushFilterLayer {
                return None;
            }
            clip_rect(
                DamageRect {
                    x: push.clip.x.max(0) as u32,
                    y: push.clip.y.max(0) as u32,
                    width: push.clip.width.max(0) as u32,
                    height: push.clip.height.max(0) as u32,
                },
                surface,
            )
        })
        .collect()
}

pub(super) fn command_has_effect_overflow(command: &DisplayPaintCommand) -> bool {
    command.kind == DisplayPaintCommandKind::Node
        && visual_clip_for(&command.node) != node_clip_for(&command.node)
}

#[cfg(test)]
pub(super) fn count_effect_overflow_commands(commands: &PaintSequence<DisplayPaintCommand>) -> u64 {
    commands
        .iter()
        .filter(|command| command_has_effect_overflow(command))
        .count() as u64
}

pub(super) fn changed_layout_count(dirty_summary: RenderObjectDirtySummary) -> u64 {
    [
        dirty_summary.inserted,
        dirty_summary.removed,
        dirty_summary.reordered,
        dirty_summary.transform,
        dirty_summary.clip,
        dirty_summary.geometry,
        dirty_summary.scroll,
    ]
    .into_iter()
    .map(|count| count as u64)
    .sum()
}

pub(super) fn dirty_summary_preserves_blur_metadata(dirty: RenderObjectDirtySummary) -> bool {
    dirty.inserted == 0
        && dirty.removed == 0
        && dirty.reordered == 0
        && dirty.transform == 0
        && dirty.clip == 0
        && dirty.opacity == 0
        && dirty.geometry == 0
        && dirty.scroll == 0
        && dirty.material == 0
        && dirty.primitive == 0
}

/// Text, semantic, clip and geometry changes keep command topology; the
/// command patch checks each node's own eligibility.
pub(super) fn dirty_summary_allows_command_patch(dirty: RenderObjectDirtySummary) -> bool {
    dirty.inserted == 0
        && dirty.removed == 0
        && dirty.reordered == 0
        && dirty.transform == 0
        && dirty.opacity == 0
        && dirty.material == 0
        && dirty.primitive == 0
}

/// Transforms changed, and nothing else that moves, adds or regroups entries.
pub(super) fn dirty_summary_moves_subtrees_only(dirty: RenderObjectDirtySummary) -> bool {
    dirty.transform > 0
        && dirty.inserted == 0
        && dirty.removed == 0
        && dirty.reordered == 0
        && dirty.clip == 0
        && dirty.opacity == 0
        && dirty.geometry == 0
        && dirty.scroll == 0
}

pub(super) fn changed_paint_count(dirty_summary: RenderObjectDirtySummary) -> u64 {
    [
        dirty_summary.opacity,
        dirty_summary.material,
        dirty_summary.primitive,
        dirty_summary.text,
    ]
    .into_iter()
    .map(|count| count as u64)
    .sum()
}

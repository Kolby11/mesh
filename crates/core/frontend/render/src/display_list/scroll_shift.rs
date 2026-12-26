//! In-place scroll of a retained scope's composed viewport pixels.
//!
//! When nothing beneath a viewport varies across it (only full-cover solid
//! fills), the composed pixels inside the viewport are the content's pixels
//! over a constant colour, and an integral device-pixel scroll moves them
//! exactly. Only the exposed strips and the parts anchored to the viewport
//! (owner border and corner bands, scrollbars, overlays painted above the
//! scope) need replay. Anything else keeps the ordinary viewport repaint.
//!
//! The owner may composite as its own group (opacity or an alpha mask, spec
//! 04 §12.4). Where its mask is fully opaque the composed pixels are again
//! the content's, so they move exactly; the mask's partial bands stay with
//! the viewport and are replayed like the other anchored parts, together
//! with the rows their old pixels moved into.

use smallvec::SmallVec;

use crate::{DeviceRect, FractionalScale};
use mesh_core_elements::style::{BackgroundPaint, CornerShapes, Corners, GradientGeometry};
use mesh_core_elements::{LayoutRect, NodeId};

use super::build::command_bounds;
use super::sequence::PaintSequence;
use super::signature::clip_rect;
use super::types::*;

/// A scroll scope whose composed viewport pixels can move in place.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollShift {
    pub owner: NodeId,
    /// The viewport in logical surface coordinates.
    pub viewport: DamageRect,
    /// New minus previous scroll offset, in logical pixels. Content moves by
    /// the negated amount.
    pub scroll_delta: (f32, f32),
    /// Logical rects inside the viewport that stay put while content moves
    /// and must be replayed after the shift, in addition to exposed strips.
    pub anchored: SmallVec<[DamageRect; 8]>,
    rims: Vec<ScrollRim>,
    /// Logical surface rows (`[start, end)`) holding rounded-corner arcs of
    /// content at the new offset. Rounded fills and borders paint the same
    /// under any clip, but Skia's anti-aliasing of rounded gradients, images,
    /// clips and transformed shapes depends on whether the clip cuts the arc,
    /// so a replayed band should not end inside one: its pixels would then
    /// differ from the moved ones.
    pub arc_rows: Vec<(f32, f32)>,
    /// Logical surface columns holding rounded-corner arcs; see `arc_rows`.
    pub arc_columns: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, PartialEq)]
struct ScrollRim {
    layout: LayoutRect,
    radii: Corners,
    shapes: CornerShapes,
    edge: f32,
    visible: DamageRect,
}

impl ScrollShift {
    /// Append the fixed paint and the destinations that received copies of it.
    pub fn append_anchor_damage(&self, scale: f32, paint: &mut Vec<DamageRect>) {
        let start = paint.len();
        paint.extend_from_slice(&self.anchored);
        for rim in &self.rims {
            rim.append_bands(scale, paint);
        }
        let count = paint.len();
        for index in start..count {
            let anchor = paint[index];
            let moved = FractionalScale::identity().device_layout_rect(LayoutRect {
                x: anchor.x as f32 - self.scroll_delta.0,
                y: anchor.y as f32 - self.scroll_delta.1,
                width: anchor.width as f32,
                height: anchor.height as f32,
            });
            if let Some(copy) = moved
                .to_nonnegative_damage_rect()
                .and_then(|r| clip_rect(r, self.viewport))
                && !(anchor.x <= copy.x
                    && anchor.y <= copy.y
                    && anchor.right() >= copy.right()
                    && anchor.bottom() >= copy.bottom())
            {
                paint.push(copy);
            }
        }
    }
}

impl ScrollRim {
    fn append_bands(&self, scale: f32, paint: &mut Vec<DamageRect>) {
        let device = FractionalScale::new(scale).device_layout_rect(self.layout);
        let rim = crate::surface::backdrop::rim_width_for_edge(self.edge * scale);
        let radius = max_radius(self.radii) * scale;
        let inset = if self.shapes.scoops(self.radii) {
            radius + rim
        } else {
            radius.max(rim)
        };
        let band = (inset.ceil() as i32).saturating_add(2);
        let w = band.min(device.width);
        let h = band.min(device.height);
        let inverse = FractionalScale::new(1.0 / scale);
        for strip in [
            DeviceRect {
                height: h,
                ..device
            },
            DeviceRect {
                y: device.bottom().saturating_sub(h),
                height: h,
                ..device
            },
            DeviceRect { width: w, ..device },
            DeviceRect {
                x: device.right().saturating_sub(w),
                width: w,
                ..device
            },
        ] {
            let logical = inverse.device_layout_rect(LayoutRect {
                x: strip.x as f32,
                y: strip.y as f32,
                width: strip.width as f32,
                height: strip.height as f32,
            });
            paint.extend(
                logical
                    .to_nonnegative_damage_rect()
                    .and_then(|r| clip_rect(r, self.visible)),
            );
        }
    }
}

pub(super) fn plan_scroll_shift(
    commands: &PaintSequence<DisplayPaintCommand>,
    backdrop_regions: &[BackdropRegion],
    owner: NodeId,
    viewport: DamageRect,
    scroll_delta: (f32, f32),
) -> Option<ScrollShift> {
    if viewport.width == 0 || viewport.height == 0 {
        return None;
    }
    // A vertical move leaves everything that is constant down a column in
    // place (side borders, side edges), and a horizontal move everything
    // constant along a row, so only bands across the direction of motion
    // and corners need replay.
    let axes = MotionAxes {
        x: scroll_delta.0 != 0.0,
        y: scroll_delta.1 != 0.0,
    };
    let mut layer_depth = 0u32;
    let mut push_index = None;
    let mut owner_group = false;
    let mut rims = Vec::new();
    let mut anchored = SmallVec::<[DamageRect; 8]>::new();
    for (index, command) in commands.iter().enumerate() {
        match command.kind {
            DisplayPaintCommandKind::PushScrollContent if command.node.id == owner => {
                if layer_depth != 0 {
                    return None;
                }
                push_index = Some(index);
                break;
            }
            DisplayPaintCommandKind::PushCompositingLayer
                if command.node.id == owner && layer_depth == 0 && !owner_group =>
            {
                anchored.extend(owner_group_varying_bands(
                    &command.node,
                    viewport,
                    scroll_delta,
                    axes,
                )?);
                owner_group = true;
                continue;
            }
            DisplayPaintCommandKind::PushCompositingLayer
            | DisplayPaintCommandKind::PushFilterLayer => layer_depth += 1,
            DisplayPaintCommandKind::PopCompositingLayer
            | DisplayPaintCommandKind::PopFilterLayer => {
                layer_depth = layer_depth.saturating_sub(1)
            }
            _ => {}
        }
        // A compositor backdrop with no in-surface content beneath it leaves
        // the buffer untouched; the compositor blurs behind the surface.
        let paints_nothing = command.kind == DisplayPaintCommandKind::ApplyBackdropFilterCompositor
            && !backdrop_regions
                .iter()
                .any(|region| region.node_id == command.node.id);
        if !paints_nothing && command_bounds(command).intersects(viewport) {
            if command.kind == DisplayPaintCommandKind::ApplyBackdropRim {
                if command.node.style.backdrop_filter.grain > 0.0 {
                    return None;
                }
                if command.node.requires_affine_paint() {
                    return None;
                }
                let node = &command.node;
                rims.push(ScrollRim {
                    layout: node.layout,
                    radii: crate::shape_geometry::normalize_corners(
                        node.layout.width,
                        node.layout.height,
                        node.style.border_radius,
                    ),
                    shapes: node.style.corner_shape,
                    edge: node.style.backdrop_filter.refract_edge,
                    visible: clip_rect(command_bounds(command), viewport)?,
                });
            } else {
                anchored.extend(beneath_varying_parts(command, Some(owner), viewport, axes)?);
            }
        }
    }
    let push_index = push_index?;

    let mut depth = 0u32;
    let mut pop_index = None;
    for (index, command) in commands.iter().enumerate().skip(push_index) {
        match command.kind {
            DisplayPaintCommandKind::PushScrollContent => depth += 1,
            DisplayPaintCommandKind::PopScrollContent => {
                depth -= 1;
                if depth == 0 {
                    pop_index = Some(index);
                    break;
                }
            }
            // Isolated source-over groups move with their contents. Filters and
            // backdrops can sample at the viewport edge and need ordinary replay.
            DisplayPaintCommandKind::Node
            | DisplayPaintCommandKind::Scrollbars
            | DisplayPaintCommandKind::PushCompositingLayer
            | DisplayPaintCommandKind::PopCompositingLayer => {}
            _ => return None,
        }
    }
    let pop_index = pop_index?;
    let (scroll_x, scroll_y) = commands
        .iter()
        .nth(push_index)
        .map(|push| (push.node.scrollbars.scroll_x, push.node.scrollbars.scroll_y))
        .unwrap_or_default();
    let mut arc_rows = Vec::new();
    let mut arc_columns = Vec::new();
    for command in commands.iter().take(pop_index).skip(push_index + 1) {
        let style = &command.node.style;
        let paints_edge = style.background_color.a > 0
            || !matches!(style.background_paint, BackgroundPaint::None)
            || style.border_color.paints(&style.border_width);
        if command.kind != DisplayPaintCommandKind::Node || !paints_edge {
            continue;
        }
        let layout = command.node.layout;
        let corners = crate::shape_geometry::normalize_corners(
            layout.width,
            layout.height,
            style.border_radius,
        );
        let (x, y) = (layout.x - scroll_x, layout.y - scroll_y);
        let top = corners.top_left.max(corners.top_right);
        let bottom = corners.bottom_left.max(corners.bottom_right);
        let left = corners.top_left.max(corners.bottom_left);
        let right = corners.top_right.max(corners.bottom_right);
        let visible_rows = |a: f32, b: f32| b > viewport.y as f32 && a < viewport.bottom() as f32;
        let visible_columns = |a: f32, b: f32| b > viewport.x as f32 && a < viewport.right() as f32;
        if top > 0.0 && visible_rows(y, y + top) {
            arc_rows.push((y, y + top));
        }
        if bottom > 0.0 && visible_rows(y + layout.height - bottom, y + layout.height) {
            arc_rows.push((y + layout.height - bottom, y + layout.height));
        }
        if left > 0.0 && visible_columns(x, x + left) {
            arc_columns.push((x, x + left));
        }
        if right > 0.0 && visible_columns(x + layout.width - right, x + layout.width) {
            arc_columns.push((x + layout.width - right, x + layout.width));
        }
    }

    anchored.extend(owner_edge_bands(
        commands, push_index, owner, viewport, axes,
    ));
    for command in commands.iter().skip(pop_index + 1) {
        if owner_group
            && command.kind == DisplayPaintCommandKind::PopCompositingLayer
            && command.node.id == owner
        {
            owner_group = false;
            continue;
        }
        let bounds = command_bounds(command);
        if !bounds.intersects(viewport) {
            continue;
        }
        // A backdrop above the scope samples the moving content beyond its
        // own bounds; that case keeps the full repaint.
        if matches!(
            command.kind,
            DisplayPaintCommandKind::ApplyBackdropFilterCompositor
                | DisplayPaintCommandKind::ApplyBackdropFilterInSurface
                | DisplayPaintCommandKind::ApplyBackdropRefraction
        ) {
            return None;
        }
        if command.kind == DisplayPaintCommandKind::Scrollbars {
            anchored.extend(scrollbar_tracks(command, bounds, viewport)?);
        } else {
            anchored.extend(clip_rect(bounds, viewport));
        }
    }
    Some(ScrollShift {
        owner,
        viewport,
        scroll_delta,
        anchored,
        rims,
        arc_rows,
        arc_columns,
    })
}

/// The viewport bands where the owner's own compositing group does not pass
/// the content through unchanged, so moved pixels would carry the wrong mask:
/// the partial edges of its `scroll-fade` (as long at each edge as before or
/// after the scroll) and of an axis-aligned `mask-image` whose opaque part is
/// one span. Only bands across a moving axis are needed; a mask constant along
/// the motion moves with nothing. `None` when the group cannot shift at all.
fn owner_group_varying_bands(
    node: &DisplayPaintNode,
    viewport: DamageRect,
    scroll_delta: (f32, f32),
    axes: MotionAxes,
) -> Option<SmallVec<[DamageRect; 4]>> {
    if node.style.mix_blend_mode != mesh_core_elements::style::BlendMode::Normal
        || node.group_backdrop.is_some()
        || node.requires_affine_paint()
    {
        return None;
    }
    let mut bands = SmallVec::new();
    if !node.has_mask() {
        return Some(bands);
    }
    let layout = node.layout;
    let left = layout.x.floor().max(0.0);
    let top = layout.y.floor().max(0.0);
    let right = (layout.x + layout.width).ceil().max(0.0);
    let bottom = (layout.y + layout.height).ceil().max(0.0);
    // One pixel past each band covers device rounding and the gradient's
    // anti-aliased end.
    let mut push = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (x0, y0) = ((x0.floor() - 1.0).max(left), (y0.floor() - 1.0).max(top));
        let (x1, y1) = ((x1.ceil() + 1.0).min(right), (y1.ceil() + 1.0).min(bottom));
        if x1 > x0 && y1 > y0 {
            bands.extend(clip_rect(
                DamageRect {
                    x: x0 as u32,
                    y: y0 as u32,
                    width: (x1 - x0) as u32,
                    height: (y1 - y0) as u32,
                },
                viewport,
            ));
        }
    };
    let (x, y) = (layout.x, layout.y);
    let (end_x, end_y) = (layout.x + layout.width, layout.y + layout.height);
    let fade = node.style.scroll_fade;
    if fade > 0.0 {
        let scroll = node.scrollbars;
        // The fade at an edge grows with the distance scrolled past it; the
        // band covers its extent at both offsets.
        let edge = |now: f32, delta: f32, max: f32| {
            let before = now - delta;
            (
                fade.min(now.max(before).max(0.0)),
                fade.min((max - now).max(max - before).max(0.0)),
            )
        };
        if axes.y {
            let (start, end) = edge(scroll.scroll_y, scroll_delta.1, scroll.max_y);
            if start > 0.0 {
                push(x, y, end_x, y + start);
            }
            if end > 0.0 {
                push(x, end_y - end, end_x, end_y);
            }
        }
        if axes.x {
            let (start, end) = edge(scroll.scroll_x, scroll_delta.0, scroll.max_x);
            if start > 0.0 {
                push(x, y, x + start, end_y);
            }
            if end > 0.0 {
                push(end_x - end, y, end_x, end_y);
            }
        }
    }
    if let Some(image) = &node.style.mask_image {
        let GradientGeometry::Linear { angle_degrees } = image.geometry else {
            return None;
        };
        let angle = angle_degrees.rem_euclid(360.0);
        let vertical = angle == 0.0 || angle == 180.0;
        if !vertical && angle != 90.0 && angle != 270.0 {
            return None;
        }
        let length = if vertical {
            layout.height
        } else {
            layout.width
        };
        let (start, end) = opaque_span(&image.resolved_stops(length))?;
        let (start, end) = (start * length, end * length);
        // Distances along the gradient line from its start edge.
        let bands_along = [(f32::NEG_INFINITY, start), (end, f32::INFINITY)];
        for (from, to) in bands_along {
            let (from, to) = (from.max(0.0), to.min(length));
            if to <= from {
                continue;
            }
            if vertical && axes.y {
                if angle == 180.0 {
                    push(x, y + from, end_x, y + to);
                } else {
                    push(x, end_y - to, end_x, end_y - from);
                }
            } else if !vertical && axes.x {
                if angle == 90.0 {
                    push(x + from, y, x + to, end_y);
                } else {
                    push(end_x - to, y, end_x - from, end_y);
                }
            }
        }
    }
    Some(bands)
}

/// The span of a mask gradient line, as fractions, where its alpha is exactly
/// one; `None` unless the opaque stops are contiguous, so everything outside
/// the span lies in one band at each end of the line.
fn opaque_span(stops: &[(f32, f32)]) -> Option<(f32, f32)> {
    let first = stops.iter().position(|(alpha, _)| *alpha >= 1.0)?;
    let last = stops.iter().rposition(|(alpha, _)| *alpha >= 1.0)?;
    if stops[first..=last].iter().any(|(alpha, _)| *alpha < 1.0) {
        return None;
    }
    let start = if first == 0 {
        f32::NEG_INFINITY
    } else {
        stops[first].1
    };
    let end = if last + 1 == stops.len() {
        f32::INFINITY
    } else {
        stops[last].1
    };
    Some((start, end))
}

fn has_uniform_background(paint: &BackgroundPaint) -> bool {
    match paint {
        BackgroundPaint::None => true,
        BackgroundPaint::LinearGradient(gradient) => gradient.from == gradient.to,
        BackgroundPaint::MultiStopLinearGradient(stops) => {
            stops.first().is_none_or(|first| stops.iter().all(|stop| stop == first))
        }
        BackgroundPaint::Gradient(gradient) => gradient.stops.first().is_none_or(|first| {
            gradient.stops.iter().all(|stop| stop.color == first.color)
        }),
        BackgroundPaint::Image(_) => false,
    }
}

pub(super) fn uniform_paint_covers_region(
    command: &DisplayPaintCommand,
    region: DamageRect,
) -> bool {
    matches!(command.node.style.background_paint, BackgroundPaint::None)
        && beneath_varying_parts(command, None, region, MotionAxes { x: true, y: true })
            .is_some_and(|parts| parts.is_empty())
}

/// The viewport parts where `command`, painted before the scope, does not
/// contribute one colour: its border bands and rounded corners. `None` when
/// it varies anywhere else (partial cover, gradients, images, shadows,
/// transforms, content). The owner's own border and corners are covered by
/// [`owner_edge_bands`].
fn beneath_varying_parts(
    command: &DisplayPaintCommand,
    owner: Option<NodeId>,
    viewport: DamageRect,
    axes: MotionAxes,
) -> Option<SmallVec<[DamageRect; 8]>> {
    if command.kind != DisplayPaintCommandKind::Node
        || command.node.requires_affine_paint()
        || command.node.in_scroll_content
        || !matches!(command.node.content, DisplayPaintContent::None)
        || !clip_contains(command.clip, viewport)
    {
        return None;
    }
    let style = &command.node.style;
    let layout = command.node.layout;
    if !style.additional_box_shadows.is_empty()
        || !style.outline.is_none()
        || !has_uniform_background(&style.background_paint)
        || (style.background_paint != BackgroundPaint::None
            && style.background_size != Default::default())
        || layout.x > viewport.x as f32
        || layout.y > viewport.y as f32
        || layout.x + layout.width < viewport.right() as f32
        || layout.y + layout.height < viewport.bottom() as f32
    {
        return None;
    }
    let mut parts = SmallVec::new();
    if Some(command.node.id) == owner {
        return (style.box_shadow.is_none() || !style.box_shadow.inset).then_some(parts);
    }
    if !style.box_shadow.is_none() {
        return None;
    }
    let left = layout.x.floor().max(0.0) as u32;
    let top = layout.y.floor().max(0.0) as u32;
    let right = (layout.x + layout.width).ceil().max(0.0) as u32;
    let bottom = (layout.y + layout.height).ceil().max(0.0) as u32;
    let band = |side: f32| (side.max(0.0).ceil() as u32).saturating_add(1);
    let border = style.border_width;
    if style.border_color.paints(&border) {
        let width = right.saturating_sub(left);
        let height = bottom.saturating_sub(top);
        let mut push_band = |x: u32, y: u32, width: u32, height: u32| {
            parts.extend(clip_rect(
                DamageRect {
                    x,
                    y,
                    width,
                    height,
                },
                viewport,
            ));
        };
        if axes.y && border.top > 0.0 {
            push_band(left, top, width, band(border.top));
        }
        if axes.y && border.bottom > 0.0 {
            let depth = band(border.bottom);
            push_band(left, bottom.saturating_sub(depth), width, depth);
        }
        if axes.x && border.left > 0.0 {
            push_band(left, top, band(border.left), height);
        }
        if axes.x && border.right > 0.0 {
            let depth = band(border.right);
            push_band(right.saturating_sub(depth), top, depth, height);
        }
    }
    let radius = max_radius(style.border_radius);
    if radius > 0.0 {
        let size = band(radius);
        for (x, y) in [
            (left, top),
            (right.saturating_sub(size), top),
            (left, bottom.saturating_sub(size)),
            (right.saturating_sub(size), bottom.saturating_sub(size)),
        ] {
            parts.extend(clip_rect(
                DamageRect {
                    x,
                    y,
                    width: size,
                    height: size,
                },
                viewport,
            ));
        }
    }
    Some(parts)
}

/// Bands along each viewport edge as deep as the owner's border or corner
/// radius on that side, plus one pixel for edge anti-aliasing.
fn owner_edge_bands(
    commands: &PaintSequence<DisplayPaintCommand>,
    push_index: usize,
    owner: NodeId,
    viewport: DamageRect,
    axes: MotionAxes,
) -> SmallVec<[DamageRect; 8]> {
    let (border, radius) = commands
        .iter()
        .take(push_index)
        .filter(|command| command.node.id == owner)
        .last()
        .map(|command| {
            let border = command.node.style.border_width;
            (
                [border.top, border.right, border.bottom, border.left],
                max_radius(command.node.style.border_radius),
            )
        })
        .unwrap_or_default();
    let depth = |side: f32| (side.max(radius).max(0.0).ceil() as u32).saturating_add(1);
    let (top, right, bottom, left) = (
        depth(border[0]).min(viewport.height),
        depth(border[1]).min(viewport.width),
        depth(border[2]).min(viewport.height),
        depth(border[3]).min(viewport.width),
    );
    // Rounded corners lie inside the bands across the motion: each band is
    // at least as deep as the largest radius.
    let mut bands = SmallVec::new();
    if axes.y {
        bands.push(DamageRect {
            height: top,
            ..viewport
        });
        bands.push(DamageRect {
            y: viewport.bottom() - bottom,
            height: bottom,
            ..viewport
        });
    }
    if axes.x {
        bands.push(DamageRect {
            width: left,
            ..viewport
        });
        bands.push(DamageRect {
            x: viewport.right() - right,
            width: right,
            ..viewport
        });
    }
    bands
}

#[derive(Debug, Clone, Copy)]
struct MotionAxes {
    x: bool,
    y: bool,
}

/// Logical depth of the strip holding a scrollbar along its owner's edge:
/// the painter's inset plus the (themed) bar thickness, with a pixel either
/// side for device rounding. The floor covers the painter's minimum device
/// sizes at scales down to 0.5.
fn scrollbar_strip(node: &DisplayPaintNode) -> u32 {
    (crate::surface::scrollbar_edge_extent(node).ceil().max(0.0) as u32 + 2).max(12)
}

/// The edge strips a scroll owner's scrollbars paint into, instead of the
/// owner's whole box. The painter places the bars inside the border box, so
/// the strips are measured from it, not from the command's visual bounds,
/// which a shadow, outline or filter extends past the box. `None` when the
/// bars do not paint axis-aligned in the box.
fn scrollbar_tracks(
    command: &DisplayPaintCommand,
    bounds: DamageRect,
    viewport: DamageRect,
) -> Option<SmallVec<[DamageRect; 2]>> {
    let node = &command.node;
    if node.requires_affine_paint() {
        return None;
    }
    let vertical = node.style.overflow_y.always_shows_scrollbar()
        || (node.style.overflow_y.shows_scrollbar_when_overflowing()
            && node.scrollbars.max_y > f32::EPSILON);
    let horizontal = node.style.overflow_x.always_shows_scrollbar()
        || (node.style.overflow_x.shows_scrollbar_when_overflowing()
            && node.scrollbars.max_x > f32::EPSILON);
    let layout = node.layout;
    let left = layout.x.floor().max(0.0) as u32;
    let top = layout.y.floor().max(0.0) as u32;
    let right = (layout.x + layout.width).ceil().max(0.0) as u32;
    let bottom = (layout.y + layout.height).ceil().max(0.0) as u32;
    let strip = scrollbar_strip(node);
    let mut tracks = SmallVec::new();
    let mut push = |x0: u32, y0: u32, x1: u32, y1: u32| {
        if x1 > x0 && y1 > y0 {
            let rect = DamageRect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            };
            tracks.extend(clip_rect(rect, bounds).and_then(|rect| clip_rect(rect, viewport)));
        }
    };
    if vertical {
        push(right.saturating_sub(strip).max(left), top, right, bottom);
    }
    if horizontal {
        push(left, bottom.saturating_sub(strip).max(top), right, bottom);
    }
    Some(tracks)
}

fn max_radius(corners: mesh_core_elements::style::Corners) -> f32 {
    corners
        .top_left
        .max(corners.top_right)
        .max(corners.bottom_right)
        .max(corners.bottom_left)
}

fn clip_contains(clip: DisplayListClip, rect: DamageRect) -> bool {
    clip.x as i64 <= rect.x as i64
        && clip.y as i64 <= rect.y as i64
        && clip.x as i64 + clip.width as i64 >= rect.right() as i64
        && clip.y as i64 + clip.height as i64 >= rect.bottom() as i64
}

use crate::{DamageRect, DeviceRect, FractionalScale};
use mesh_core_elements::{
    AffineClip, AffineTransform,
    style::{CornerShape, CornerShapes, Corners},
};
use skia_safe::{Matrix, Path, PathBuilder, Point, Rect};

pub(crate) fn normalize_corners(width: f32, height: f32, corners: Corners) -> Corners {
    let mut corners = Corners {
        top_left: corners.top_left.max(0.0),
        top_right: corners.top_right.max(0.0),
        bottom_right: corners.bottom_right.max(0.0),
        bottom_left: corners.bottom_left.max(0.0),
    };
    let scale = [
        width / (corners.top_left + corners.top_right).max(1.0),
        width / (corners.bottom_left + corners.bottom_right).max(1.0),
        height / (corners.top_left + corners.bottom_left).max(1.0),
        height / (corners.top_right + corners.bottom_right).max(1.0),
    ]
    .into_iter()
    .fold(1.0, f32::min)
    .min(1.0);
    corners.top_left *= scale;
    corners.top_right *= scale;
    corners.bottom_right *= scale;
    corners.bottom_left *= scale;
    corners
}

/// Map local device pixels into surface device pixels at the same output scale.
pub(crate) fn device_transform(transform: AffineTransform, scale: f32) -> AffineTransform {
    AffineTransform {
        tx: transform.tx * scale,
        ty: transform.ty * scale,
        ..transform
    }
}

pub(crate) fn skia_matrix(transform: AffineTransform, scale: f32) -> Matrix {
    let transform = AffineTransform::scale(scale, scale).then(transform);
    Matrix::new_all(
        transform.m11,
        transform.m21,
        transform.tx,
        transform.m12,
        transform.m22,
        transform.ty,
        0.0,
        0.0,
        1.0,
    )
}

/// The outline of `rect` with normalized `radii`, each corner curving outward
/// (`round`) or inward (`scoop`). A scoop's quarter arc is centred on the
/// corner point; a round one on the point `radius` inside it.
pub(crate) fn scooped_path(rect: Rect, radii: Corners, shapes: CornerShapes) -> Path {
    let (l, t, r, b) = (rect.left, rect.top, rect.right, rect.bottom);
    let mut builder = PathBuilder::new();
    builder.move_to((l + radii.top_left, t));
    let corners = [
        (
            (r, t),
            radii.top_right,
            shapes.top_right,
            (-1.0, 0.0),
            (0.0, 1.0),
        ),
        (
            (r, b),
            radii.bottom_right,
            shapes.bottom_right,
            (0.0, -1.0),
            (-1.0, 0.0),
        ),
        (
            (l, b),
            radii.bottom_left,
            shapes.bottom_left,
            (1.0, 0.0),
            (0.0, -1.0),
        ),
        (
            (l, t),
            radii.top_left,
            shapes.top_left,
            (0.0, 1.0),
            (1.0, 0.0),
        ),
    ];
    for ((cx, cy), radius, shape, into, out) in corners {
        let start = Point::new(cx + into.0 * radius, cy + into.1 * radius);
        builder.line_to(start);
        if radius > 0.0 {
            let end = Point::new(cx + out.0 * radius, cy + out.1 * radius);
            let control = match shape {
                CornerShape::Round => Point::new(cx, cy),
                CornerShape::Scoop => Point::new(start.x + end.x - cx, start.y + end.y - cy),
            };
            builder.conic_to(control, end, std::f32::consts::FRAC_1_SQRT_2);
        }
    }
    builder.close();
    builder.detach()
}

pub(crate) fn is_translation(transform: AffineTransform) -> bool {
    transform.m11 == 1.0 && transform.m22 == 1.0 && transform.m12 == 0.0 && transform.m21 == 0.0
}

pub(crate) fn clipped_outline_bands(
    outline: &AffineClip,
    ancestors: &[AffineClip],
    clip: DeviceRect,
) -> Vec<DamageRect> {
    let mut shaped_clips = ancestors
        .iter()
        .filter(|ancestor| ancestor.radii != Corners::zero() || !is_translation(ancestor.transform))
        .peekable();
    if is_translation(outline.transform) && shaped_clips.peek().is_none() {
        return rounded_region_bands(
            FractionalScale::identity().device_layout_rect(outline.bounds()),
            outline.radii,
            outline.shapes,
            clip,
        );
    }
    let Some(visible) = clip.to_nonnegative_damage_rect() else {
        return Vec::new();
    };
    let viewport = skia_safe::IRect::from_xywh(
        visible.x as i32,
        visible.y as i32,
        visible.width as i32,
        visible.height as i32,
    );
    let mut region = skia_safe::Region::from_rect(viewport);
    for shape in std::iter::once(outline).chain(shaped_clips) {
        let mut intersection = skia_safe::Region::new();
        if is_translation(shape.transform) {
            let rects: Vec<_> = rounded_region_bands(
                FractionalScale::identity().device_layout_rect(shape.bounds()),
                shape.radii,
                shape.shapes,
                DeviceRect::new(
                    region.bounds().left,
                    region.bounds().top,
                    region.bounds().width(),
                    region.bounds().height(),
                ),
            )
            .into_iter()
            .map(|r| {
                skia_safe::IRect::from_xywh(r.x as i32, r.y as i32, r.width as i32, r.height as i32)
            })
            .collect();
            intersection.set_rects(&rects);
            intersection.op_region(&region, skia_safe::region::RegionOp::Intersect);
        } else {
            let r = shape.rect;
            let path = scooped_path(
                skia_safe::Rect::from_xywh(r.x, r.y, r.width, r.height),
                normalize_corners(r.width, r.height, shape.radii),
                shape.shapes,
            )
            .with_transform(&skia_matrix(shape.transform, 1.0));
            intersection.set_path(&path, &region);
        }
        region = intersection;
        if region.is_empty() {
            break;
        }
    }
    skia_safe::region::Iterator::new(&region)
        .map(|r| DamageRect {
            x: r.left as u32,
            y: r.top as u32,
            width: r.width() as u32,
            height: r.height() as u32,
        })
        .collect()
}

/// Decompose a rounded rectangle into `clip`-bounded horizontal bands.
pub(crate) fn rounded_region_bands(
    bounds: DeviceRect,
    corners: Corners,
    shapes: CornerShapes,
    clip: DeviceRect,
) -> Vec<DamageRect> {
    let Some(visible) = bounds
        .intersect(clip)
        .and_then(DeviceRect::to_nonnegative_damage_rect)
    else {
        return Vec::new();
    };
    let corners = normalize_corners(bounds.width as f32, bounds.height as f32, corners);
    if corners == Corners::zero() {
        return vec![visible];
    }

    let flat_start = corners.top_left.max(corners.top_right).ceil() as i32;
    let flat_end = bounds.height - corners.bottom_left.max(corners.bottom_right).ceil() as i32;
    let mut bands: Vec<DamageRect> = Vec::new();
    let mut row = visible.y as i32 - bounds.y;
    let end = row + visible.height as i32;
    while row < end {
        let start = row;
        let height = if row >= flat_start && row < flat_end {
            flat_end.min(end) - row
        } else {
            1
        };
        row += height;
        let center_y = start as f32 + 0.5;
        let top_distance = center_y;
        let bottom_distance = bounds.height as f32 - center_y;
        let left_radius = if top_distance < corners.top_left {
            corner_inset(corners.top_left, shapes.top_left, top_distance)
        } else if bottom_distance < corners.bottom_left {
            corner_inset(corners.bottom_left, shapes.bottom_left, bottom_distance)
        } else {
            0.0
        };
        let right_radius = if top_distance < corners.top_right {
            corner_inset(corners.top_right, shapes.top_right, top_distance)
        } else if bottom_distance < corners.bottom_right {
            corner_inset(corners.bottom_right, shapes.bottom_right, bottom_distance)
        } else {
            0.0
        };
        let left = bounds
            .x
            .saturating_add(left_radius.ceil() as i32)
            .max(visible.x as i32);
        let right = bounds
            .right()
            .saturating_sub(right_radius.ceil() as i32)
            .min((visible.x + visible.width) as i32);
        if left >= right {
            continue;
        }
        let row_rect = DamageRect {
            x: left as u32,
            y: (bounds.y + start) as u32,
            width: (right - left) as u32,
            height: height as u32,
        };
        if let Some(previous) = bands.last_mut()
            && previous.x == row_rect.x
            && previous.width == row_rect.width
            && previous.y + previous.height == row_rect.y
        {
            previous.height += row_rect.height;
        } else {
            bands.push(row_rect);
        }
    }
    bands
}

fn corner_inset(radius: f32, shape: CornerShape, distance: f32) -> f32 {
    let radius = radius.max(0.0);
    if radius <= 0.0 || distance >= radius {
        return 0.0;
    }
    match shape {
        CornerShape::Round => {
            let offset = radius - distance;
            radius - (radius * radius - offset * offset).max(0.0).sqrt()
        }
        // The scoop's arc is centred on the corner point itself.
        CornerShape::Scoop => (radius * radius - distance * distance).max(0.0).sqrt(),
    }
}

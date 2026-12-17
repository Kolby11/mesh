use super::*;
use mesh_core_elements::lru::ByteLruCache;
use skia_safe::canvas::lattice::{Lattice, RectType};
use std::cell::RefCell;

const MAX_BYTES: usize = 2 << 20;
const MAX_TILE_SIDE: i32 = 144;
type MaskKey = ([u32; 4], u32, [u32; 2], i32, i32);
thread_local! {
    static MASKS: RefCell<ByteLruCache<MaskKey, Option<skia_safe::Image>>> =
        RefCell::new(ByteLruCache::new(64, MAX_BYTES));
}

pub(super) fn draw(canvas: &Canvas, rect: Rect, radii: Corners, rim: f32, light: RimLight) -> bool {
    let matrix = canvas.local_to_device_as_3x3();
    if !matrix.is_translate()
        || [
            matrix.translate_x(),
            matrix.translate_y(),
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
        ]
        .iter()
        .any(|v| v.fract() != 0.0)
        || canvas.peek_pixels().is_none()
    {
        return false;
    }
    let radii = fitted_glass_radii(rect, radii);
    let interiors = band_interior(rect, radii, rim);
    if let Some(clip) = canvas.local_clip_bounds()
        && interiors.iter().any(|interior| interior.contains(clip))
    {
        return true;
    }
    let corners = [
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ];
    let border = corners.into_iter().fold(rim, f32::max).ceil() + 3.0;
    // One texel suffices between the fixed corners: the straight edge has
    // the same signed distance and normal everywhere along its length.
    let span = 2.0 * border + 1.0;
    let width = rect.width().min(span) as i32;
    let height = rect.height().min(span) as i32;
    if width > MAX_TILE_SIDE || height > MAX_TILE_SIDE {
        return false;
    }
    let key = (
        corners.map(f32::to_bits),
        rim.to_bits(),
        [light.curve.to_bits(), light.reflection.to_bits()],
        width,
        height,
    );
    let Some(mask) = MASKS.with(|masks| {
        let mut masks = masks.borrow_mut();
        match masks.get(&key) {
            Some(Some(mask)) => return Some(mask.clone()),
            Some(None) => {}
            None => {
                // A continuously changing radius paints directly without
                // allocating a new tile on every animation frame.
                masks.insert(key, None, 0);
                return None;
            }
        }
        // Preserve the shader's coverage until it blends with the actual
        // destination. An 8-bit mask rounds translucent edges twice.
        let info = ImageInfo::new(
            (width + 2, height + 2),
            ColorType::RGBAF32,
            AlphaType::Premul,
            None,
        );
        let mut tile = surfaces::raster(&info, None, None)?;
        let bounds = Rect::from_xywh(1.0, 1.0, width as f32, height as f32);
        let canvas = tile.canvas();
        canvas.draw_paint(&rim_paint(canvas, bounds, radii, rim, 0.0, light)?);
        let mask = tile.image_snapshot();
        masks.insert(key, Some(mask.clone()), info.compute_min_byte_size());
        Some(mask)
    }) else {
        return false;
    };
    let cuts = |extent| [extent / 2 + 1, extent / 2 + 2];
    let mut types = [RectType::Default; 9];
    if width as f32 == span && height as f32 == span {
        types[4] = RectType::Transparent;
    }
    let lattice = Lattice {
        x_divs: &cuts(width),
        y_divs: &cuts(height),
        rect_types: Some(&types),
        colors: Some(&[skia_safe::Color::TRANSPARENT; 9]),
        bounds: None,
    };

    let saved = canvas.save();
    for interior in interiors {
        if !interior.is_empty() {
            canvas.clip_rect(interior, ClipOp::Difference, false);
        }
    }
    if (width as f32) < span && (height as f32) < span {
        // The tile is the whole pane. A lattice would still draw its lit
        // centre texel as a stretch cell, which rounds differently.
        canvas.draw_image(&mask, (rect.left - 1.0, rect.top - 1.0), None);
    } else {
        canvas.draw_image_lattice(
            &mask,
            &lattice,
            rect.with_outset((1.0, 1.0)),
            FilterMode::Nearest,
            None,
        );
    }
    canvas.restore_to_count(saved);
    true
}

/// Drop rasters nothing else draws, and the first-sight markers. Returns
/// the bytes released.
pub(super) fn release_unreferenced() -> usize {
    MASKS.with(|cache| {
        cache.borrow_mut().retain(|_, image| {
            image
                .as_ref()
                .is_some_and(|image| !crate::surface::icon::image_is_unique(image))
        })
    })
}

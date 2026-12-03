use super::*;

pub(crate) use crate::DeviceRect as ClipRect;

pub(super) fn intersect_clip(a: ClipRect, b: ClipRect) -> ClipRect {
    a.intersection_bounds(b)
}

pub(super) fn clip_to_tuple(clip: ClipRect) -> (u32, u32, u32, u32) {
    let rect = clip.to_nonnegative_damage_rect().unwrap_or_default();
    (rect.x, rect.y, rect.width, rect.height)
}

pub(super) fn dim_color(color: Color, factor: f32) -> Color {
    Color {
        r: ((color.r as f32) * factor).round().clamp(0.0, 255.0) as u8,
        g: ((color.g as f32) * factor).round().clamp(0.0, 255.0) as u8,
        b: ((color.b as f32) * factor).round().clamp(0.0, 255.0) as u8,
        a: color.a,
    }
}

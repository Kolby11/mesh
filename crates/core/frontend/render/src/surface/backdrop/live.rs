use super::*;
use mesh_core_elements::lru::LruCache;
use skia_safe::{Blender, ColorChannel, ImageFilter};
use std::cell::RefCell;

const DISPLACEMENT: &str = r#"
uniform float depth;
uniform float edge;
uniform float curve;
half4 main(float2 p) {
    float2 offset = glass_ray(glass_geometry(p, true), depth, edge, curve).xy;
    // The native displacement filter unpremultiplies this map. 127/254
    // represents zero offset exactly when the map is stored in RGBA8.
    const half alpha = 254.0 / 255.0;
    return half4((0.5 + 0.5 * offset / (1.2 * depth)) * alpha, 0.0, alpha);
}
"#;

fn channel_blender(body: &str) -> Option<Blender> {
    RuntimeEffect::make_for_blender(body, None)
        .ok()?
        .make_blender(Data::new_empty(), None)
}

thread_local! {
    static FIELDS: RefCell<LruCache<[u32; 11], ImageFilter>> = RefCell::new(LruCache::new(32));
    static MAP: Option<RuntimeEffect> = geometry_effect("", DISPLACEMENT, false);
    static CORNER_MAP: Option<RuntimeEffect> = geometry_effect("", DISPLACEMENT, true);
    static RED: Option<Blender> = channel_blender("half4 main(half4 s, half4 d) { return half4(min(s.r,d.a),d.gba); }");
    static BLUE: Option<Blender> = channel_blender("half4 main(half4 s, half4 d) { return half4(d.rg,min(s.b,d.a),d.a); }");
}

fn geometry_uniforms(rect: Rect, radii: Corners, filter: VisualFilter) -> [f32; 11] {
    [
        rect.left,
        rect.top,
        rect.width(),
        rect.height(),
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
        filter.refract_depth,
        filter.refract_edge,
        filter.refract_curve,
    ]
}

pub(in crate::surface) fn live_lens_filter(
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    input: Option<ImageFilter>,
) -> Option<ImageFilter> {
    // Skia's displacement filter represents its signed scale as a half float.
    let max_scale = 2.0 * filter.refraction_reach();
    if !max_scale.is_finite() || max_scale > 65_504.0 {
        return None;
    }
    let radii = fitted_glass_radii(rect, radii);
    let uniforms = geometry_uniforms(rect, radii, filter);
    let key = uniforms.map(f32::to_bits);
    let map = FIELDS.with(|fields| {
        let mut fields = fields.borrow_mut();
        if let Some(map) = fields.get(&key) {
            return Some(map.clone());
        }
        let effect = if per_corner_geometry(rect, radii) {
            &CORNER_MAP
        } else {
            &MAP
        };
        let shader = effect.with(|effect| {
            effect.as_ref()?.make_shader(
                Data::new_copy(uniforms.map(f32::to_ne_bytes).as_flattened()),
                &[],
                None,
            )
        })?;
        let map = image_filters::shader(shader, None)?;
        fields.insert(key, map.clone());
        Some(map)
    })?;
    let sample = |scale| {
        image_filters::displacement_map(
            (ColorChannel::R, ColorChannel::G),
            scale,
            map.clone(),
            input.clone(),
            None,
        )
    };
    let scale = 2.4 * filter.refract_depth;
    let center = sample(scale)?;
    if filter.dispersion <= 0.0 {
        return Some(center);
    }
    let spread = 0.03 * filter.dispersion;
    let red = sample(scale * (1.0 + spread))?;
    let blue = sample(scale * (1.0 - spread))?;
    let rg = image_filters::blend(RED.with(Clone::clone)?, center, red, None)?;
    image_filters::blend(BLUE.with(Clone::clone)?, rg, blue, None)
}

const RASTER_LENS: &str = r#"
uniform float depth;
uniform float edge;
uniform float curve;
uniform float spread;
uniform shader backdrop;
half4 main(float2 p) {
    float2 off = glass_ray(glass_geometry(p, true), depth, edge, curve).xy;
    float2 d = (floor(127.5 + off * (127.0 / (1.2 * depth))) - 127.0) * (1.2 * depth / 127.0);
    half4 color = backdrop.eval(p + d);
    if (spread > 0) {
        color.r = min(color.a, backdrop.eval(p + d * (1.0 + spread)).r);
        color.b = min(color.a, backdrop.eval(p + d * (1.0 - spread)).b);
    }
    return color;
}
"#;

thread_local! {
    static DIRECT: Option<RuntimeEffect> = geometry_effect("", RASTER_LENS, false);
    static CORNER_DIRECT: Option<RuntimeEffect> = geometry_effect("", RASTER_LENS, true);
}

pub(in crate::surface) struct RasterLens {
    source: Shader,
    lens: Shader,
    interior: Option<Rect>,
}

impl RasterLens {
    pub(in crate::surface) fn draw(self, canvas: &Canvas, paint: &mut Paint) {
        let saved = canvas.save();
        if let Some(interior) = self.interior {
            let inside = canvas.save();
            canvas.clip_rect(interior, ClipOp::Intersect, false);
            paint.set_shader(self.source);
            canvas.draw_paint(paint);
            canvas.restore_to_count(inside);
            canvas.clip_rect(interior, ClipOp::Difference, false);
        }
        paint.set_shader(self.lens);
        canvas.draw_paint(paint);
        canvas.restore_to_count(saved);
    }
}

pub(in crate::surface) fn raster_lens(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    graph: &ImageFilter,
    blur: Option<&ImageFilter>,
) -> Option<RasterLens> {
    use skia_safe::{IRect, image_filter::MapDirection};
    if !canvas.local_to_device_as_3x3().is_identity() {
        return None;
    }
    let top = canvas.access_top_layer_pixels()?.pixels.as_ptr();
    let pixels = canvas.peek_pixels()?;
    if top != pixels.bytes()?.as_ptr() {
        return None;
    }
    let surface = IRect::from_size(canvas.base_layer_size());
    let read = graph.filter_bounds(
        rect.round(),
        &Matrix::new_identity(),
        MapDirection::Reverse,
        Some(&surface),
    );
    let read = IRect::intersect(&read, &surface)?;
    if i64::from(read.width()) * i64::from(read.height()) > 2 * 1024 * 1024 {
        return None;
    }
    let subset = pixels.extract_subset(read)?;
    let mut snapshot = surfaces::raster(&subset.info(), None, None)?;
    snapshot.write_pixels_from_pixmap(&subset, (0, 0));
    let mut source = snapshot.image_snapshot();
    if let Some(blur) = blur {
        let mut dest = surfaces::raster(&subset.info(), None, None)?;
        let mut paint = Paint::default();
        paint.set_image_filter(blur.clone());
        paint.set_blend_mode(skia_safe::BlendMode::Src);
        dest.canvas().draw_image(&source, (0, 0), Some(&paint));
        source = dest.image_snapshot();
    }
    let backdrop = source.to_shader(
        (TileMode::Clamp, TileMode::Clamp),
        FilterMode::Nearest,
        &Matrix::translate((read.left as f32, read.top as f32)),
    )?;
    let radii = fitted_glass_radii(rect, radii);
    let mut uniforms = [0.0; 12];
    uniforms[..11].copy_from_slice(&geometry_uniforms(rect, radii, filter));
    uniforms[11] = 0.03 * filter.dispersion;
    let effect = if per_corner_geometry(rect, radii) {
        &CORNER_DIRECT
    } else {
        &DIRECT
    };
    let lens = effect.with(|effect| {
        effect.as_ref()?.make_shader(
            Data::new_copy(uniforms.map(f32::to_ne_bytes).as_flattened()),
            &[ChildPtr::Shader(backdrop.clone())],
            None,
        )
    })?;
    Some(RasterLens {
        source: backdrop,
        lens,
        interior: flat_lens_interior(canvas, rect, radii, filter),
    })
}

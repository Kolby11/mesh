//! Glass optics for surface-local content and configured wallpaper.
//!
//! Background surfaces can project the wallpaper in output coordinates. Other
//! surfaces sample only their own previously painted content. The compositor
//! owns effects on the desktop beneath them (spec 04 §11).

mod live;
mod rim_cache;
pub(super) use live::{RasterLens, live_lens_filter, raster_lens};

use mesh_core_elements::VisualFilter;
use mesh_core_elements::style::Corners;
use mesh_core_resources::ResourceFingerprint;
use skia_safe::{
    AlphaType, Canvas, ClipOp, ColorType, Contains, Data, FilterMode, ISize, ImageInfo, Matrix,
    MipmapMode, Paint, RRect, Rect, RuntimeEffect, SamplingOptions, Shader, TileMode, image_filters,
    images, runtime_effect::ChildPtr, surfaces,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// Where the surface being painted sits on its output, in logical pixels.
/// The shell sets it before each surface paints; refraction samples the
/// backdrop at `origin + local position`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BackdropFrame {
    pub origin: (f32, f32),
    pub output: (f32, f32),
    /// The caller explicitly permits sampling the configured image. The shell
    /// enables this only for background-layer wallpaper surfaces; desktop
    /// widgets use compositor blur because a foreign wallpaper may lie beneath.
    pub source_beneath: bool,
}

/// Cover-fit, pre-blurred copies are bounded by bytes rather than count: a
/// glass theme uses around ten blur radii, and evicting one re-blurs the whole
/// output on the paint path. A 2880x1800 unblurred copy is about 20 MiB;
/// blurred copies are downsampled and much smaller.
const PREPARED_CACHE_BYTES: usize = 96 << 20;

/// Largest downsampling of a blurred copy. A Gaussian of sigma `s` leaves
/// nothing above roughly `1 / s` cycles per pixel, so a copy downsampled by
/// `f <= s / 2` and bilinearly upsampled is visually identical to the
/// full-resolution blur while costing `f * f` times fewer pixels.
const MAX_PREPARED_DOWNSAMPLE: i32 = 8;

fn prepared_downsample(blur: f32) -> i32 {
    let sigma = blur.max(0.0) / 2.0;
    let mut factor = 1;
    while factor < MAX_PREPARED_DOWNSAMPLE && (factor * 2) as f32 <= sigma / 2.0 {
        factor *= 2;
    }
    factor
}

fn prepared_extent(extent: i32, factor: i32) -> i32 {
    extent / factor + i32::from(extent % factor > 0)
}

struct BackdropSource {
    path: PathBuf,
    fingerprint: Option<ResourceFingerprint>,
    image: skia_safe::Image,
    prepared: Mutex<Vec<(PreparedKey, skia_safe::Image)>>,
    samples_as_premul: OnceLock<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreparedKey {
    width: i32,
    height: i32,
    blur_tenths: u32,
}

static SOURCE: LazyLock<Mutex<Option<Arc<BackdropSource>>>> = LazyLock::new(|| Mutex::new(None));

/// Load or clear the wallpaper used by refraction. Reapplying an unchanged
/// file reuses its prepared images. A failed load preserves the current source.
pub fn set_backdrop_image(path: Option<&Path>) -> Result<(), String> {
    // Writers serialize settings changes while painters keep using the last
    // committed image during decode and mipmap construction.
    static UPDATES: Mutex<()> = Mutex::new(());
    let _update = UPDATES
        .lock()
        .map_err(|_| "backdrop update lock poisoned")?;
    let current = || SOURCE.lock().map_err(|_| "backdrop source lock poisoned");
    let Some(path) = path else {
        let old = current()?.take();
        drop(old);
        return Ok(());
    };
    let file = std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let fingerprint = file
        .metadata()
        .ok()
        .and_then(|meta| ResourceFingerprint::from_metadata(&meta));
    if fingerprint.is_some()
        && current()?
            .as_ref()
            .is_some_and(|source| source.path == path && source.fingerprint == fingerprint)
    {
        return Ok(());
    }
    let image = decode(path, file)?;
    let image = image.with_default_mipmaps().unwrap_or(image);
    let next = Arc::new(BackdropSource {
        path: path.to_path_buf(),
        fingerprint,
        image,
        prepared: Mutex::new(Vec::new()),
        samples_as_premul: OnceLock::new(),
    });
    let old = current()?.replace(next);
    drop(old);
    Ok(())
}

pub fn has_backdrop_image() -> bool {
    SOURCE
        .lock()
        .map(|source| source.is_some())
        .unwrap_or(false)
}

fn decode(path: &Path, file: std::fs::File) -> Result<skia_safe::Image, String> {
    let decoded = image::ImageFormat::from_path(path)
        .and_then(|format| image::load(std::io::BufReader::new(file), format))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let alpha = if decoded.color().has_alpha() {
        AlphaType::Unpremul
    } else {
        AlphaType::Opaque
    };
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    let info = ImageInfo::new(
        (width as i32, height as i32),
        ColorType::RGBA8888,
        alpha,
        None,
    );
    let row_bytes = width as usize * 4;
    images::raster_from_data(&info, Data::new_copy(rgba.as_raw()), row_bytes)
        .ok_or_else(|| format!("{}: could not upload decoded image", path.display()))
}

impl BackdropSource {
    fn cover_fit(&self, width: i32, height: i32) -> Rect {
        let (iw, ih) = (self.image.width() as f32, self.image.height() as f32);
        let scale = (width as f32 / iw).max(height as f32 / ih);
        let (dw, dh) = (iw * scale, ih * scale);
        Rect::from_xywh(
            (width as f32 - dw) / 2.0,
            (height as f32 - dh) / 2.0,
            dw,
            dh,
        )
    }

    fn draw_plain(
        &self,
        canvas: &Canvas,
        rect: Rect,
        output: (i32, i32),
        origin: (f32, f32),
    ) -> bool {
        // The 20% per-axis allowance bounds mipmapped pixels below the
        // combined pixel count of the prepared raster and its upload.
        if i64::from(self.image.width()) * 5 > i64::from(output.0) * 6
            || i64::from(self.image.height()) * 5 > i64::from(output.1) * 6
            || origin.0.fract() != 0.0
            || origin.1.fract() != 0.0
            || !Rect::from_xywh(-origin.0, -origin.1, output.0 as f32, output.1 as f32)
                .contains(rect)
        {
            return false;
        }
        let transform = canvas.local_to_device_as_3x3();
        if !transform.is_translate()
            || transform.translate_x().fract() != 0.0
            || transform.translate_y().fract() != 0.0
        {
            return false;
        }
        let dst = self
            .cover_fit(output.0, output.1)
            .with_offset((-origin.0, -origin.1));
        crate::prepared_scene::retain_image(&self.image);
        let saved = canvas.save();
        canvas.clip_rect(rect, None, false);
        canvas.draw_image_rect_with_sampling_options(
            &self.image,
            None,
            dst,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &Paint::default(),
        );
        canvas.restore_to_count(saved);
        true
    }

    /// The source cover-fit to a `width` x `height` device output and blurred
    /// by `blur` device pixels, built once per key. A blurred copy may be
    /// smaller than the output; callers scale it up to `width` x `height`.
    fn prepared(&self, width: i32, height: i32, blur: f32) -> Option<skia_safe::Image> {
        self.prepared_with_budget(width, height, blur, PREPARED_CACHE_BYTES)
    }

    fn prepared_with_budget(
        &self,
        width: i32,
        height: i32,
        blur: f32,
        budget: usize,
    ) -> Option<skia_safe::Image> {
        let key = PreparedKey {
            width,
            height,
            blur_tenths: (blur.max(0.0) * 10.0).round() as u32,
        };
        // A straight-alpha image must be premultiplied before a fractional
        // lens sample interpolates its neighbours, unless all pixels are opaque.
        if key.blur_tenths == 0
            && self.image.dimensions() == ISize::new(width, height)
            && *self.samples_as_premul.get_or_init(|| {
                self.image.alpha_type() != AlphaType::Unpremul
                    || self
                        .image
                        .peek_pixels()
                        .is_some_and(|pixels| pixels.compute_is_opaque())
            })
        {
            return Some(self.image.clone());
        }
        let mut cache = self.prepared.lock().ok()?;
        if let Some(index) = cache.iter().position(|(cached, _)| *cached == key) {
            let entry = cache.remove(index);
            let image = entry.1.clone();
            cache.push(entry);
            return Some(image);
        }
        let blur = key.blur_tenths as f32 / 10.0;
        let factor = prepared_downsample(blur);
        let (copy_w, copy_h) = (
            prepared_extent(width, factor),
            prepared_extent(height, factor),
        );
        let mut surface = surfaces::raster_n32_premul(ISize::new(copy_w, copy_h))?;
        let canvas = surface.canvas();
        // Cover-fit in output coordinates, then map by the exact copy/output
        // ratio that `draw_refraction` inverts; rounding the copy size up must
        // not shift the image.
        canvas.scale((copy_w as f32 / width as f32, copy_h as f32 / height as f32));
        let dst = self.cover_fit(width, height);
        let mut paint = Paint::default();
        if blur > 0.0 {
            // Image-filter sigma is local; the canvas scale maps it into the copy.
            let sigma = blur / 2.0;
            paint.set_image_filter(image_filters::blur(
                (sigma, sigma),
                TileMode::Clamp,
                None,
                None,
            ));
        }
        canvas.draw_image_rect_with_sampling_options(
            &self.image,
            None,
            dst,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &paint,
        );
        let image = surface.image_snapshot();
        let bytes = |image: &skia_safe::Image| image.width() as usize * image.height() as usize * 4;
        let image_bytes = bytes(&image);
        if image_bytes > budget {
            return Some(image);
        }
        let mut total =
            cache.iter().map(|(_, cached)| bytes(cached)).sum::<usize>() + image_bytes;
        while total > budget && !cache.is_empty() {
            total -= bytes(&cache.remove(0).1);
        }
        cache.push((key, image.clone()));
        Some(image)
    }
}

fn glass_effect(body: &str, per_corner: bool) -> Option<RuntimeEffect> {
    geometry_effect(include_str!("backdrop/grain.sksl"), body, per_corner)
}

fn geometry_effect(prelude: &str, body: &str, per_corner: bool) -> Option<RuntimeEffect> {
    let geometry = if per_corner {
        include_str!("backdrop/corners.sksl")
    } else {
        "float3 glass_geometry(float2 p, bool normal) { return rounded_geometry(p, normal, radii); }\n"
    };
    let source = [
        prelude,
        include_str!("backdrop/bezel.sksl"),
        include_str!("backdrop/optics.sksl"),
        geometry,
        body,
    ]
    .concat();
    RuntimeEffect::make_for_shader(&source, None)
        .map_err(|error| tracing::error!("glass geometry shader failed to compile: {error}"))
        .ok()
}

const FLAT_GRAIN_SKSL: &str = concat!(
    include_str!("backdrop/grain.sksl"),
    r#"
uniform shader backdrop;
uniform float grain;
half4 main(float2 p) {
    return apply_grain(p, backdrop.eval(p), grain);
}
"#
);

thread_local! {
    // `RuntimeEffect` is not `Send`; painting happens on the renderer thread,
    // which compiles the shader once on first use.
    static EFFECT: Option<RuntimeEffect> = glass_effect(include_str!("backdrop/lens.sksl"), false);
    static CORNER_EFFECT: Option<RuntimeEffect> = glass_effect(include_str!("backdrop/lens.sksl"), true);
    static FLAT_GRAIN_EFFECT: Option<RuntimeEffect> = RuntimeEffect::make_for_shader(FLAT_GRAIN_SKSL, None)
        .map_err(|error| tracing::error!("glass grain shader failed to compile: {error}"))
        .ok();
    static RIM_EFFECT: Option<RuntimeEffect> = glass_effect(include_str!("backdrop/rim.sksl"), false);
    static CORNER_RIM_EFFECT: Option<RuntimeEffect> = glass_effect(include_str!("backdrop/rim.sksl"), true);
}

/// Paint the refracted backdrop into the device-space rounded rect. `rect`,
/// `radii` and `filter` are device-scaled; `frame` is device-scaled too.
/// Returns false when there is no source to sample.
pub(crate) fn draw_refraction(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    frame: BackdropFrame,
    local_to_surface: mesh_core_elements::AffineTransform,
) -> bool {
    let Some(source) = SOURCE.lock().ok().and_then(|source| source.clone()) else {
        return false;
    };
    let (output_w, output_h) = (frame.output.0.round() as i32, frame.output.1.round() as i32);
    if output_w <= 0 || output_h <= 0 || rect.is_empty() {
        return false;
    }
    if filter.blur_radius <= 0.0
        && is_unrefracted(filter)
        && radii == Corners::zero()
        && local_to_surface == mesh_core_elements::AffineTransform::IDENTITY
        && source.draw_plain(canvas, rect, (output_w, output_h), frame.origin)
    {
        return true;
    }
    let Some(prepared) = source.prepared(output_w, output_h, filter.blur_radius) else {
        return false;
    };
    crate::prepared_scene::retain_image(&prepared);
    // Prepared-image coordinates -> output coordinates -> surface-local device
    // coordinates; a downsampled copy scales back up to the output.
    let mut local = Matrix::translate((-frame.origin.0, -frame.origin.1));
    local.pre_scale(
        (
            output_w as f32 / prepared.width() as f32,
            output_h as f32 / prepared.height() as f32,
        ),
        None,
    );
    if local_to_surface != mesh_core_elements::AffineTransform::IDENTITY {
        let Some(surface_to_local) = local_to_surface.inverse() else {
            return false;
        };
        local = Matrix::concat(
            &crate::shape_geometry::skia_matrix(surface_to_local, 1.0),
            &local,
        );
    }
    let Some(backdrop) = prepared.to_shader(
        (TileMode::Clamp, TileMode::Clamp),
        SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
        &local,
    ) else {
        return false;
    };
    draw_backdrop(canvas, rect, radii, filter, backdrop)
}

/// Paint the rim highlight and procedural grain over what is already beneath.
/// `rect`, `radii` and `filter` are device-scaled. Returns false when both
/// effects are disabled.
pub(crate) fn draw_rim(canvas: &Canvas, rect: Rect, radii: Corners, filter: VisualFilter) -> bool {
    let rim = rim_width_for_edge(filter.refract_edge);
    if (rim <= 0.0 && filter.grain <= 0.0) || rect.is_empty() {
        return false;
    }
    if filter.grain <= 0.0 && !has_scoop(radii) && rim_cache::draw(canvas, rect, radii, rim) {
        return true;
    }
    draw_uncached_rim(canvas, rect, radii, rim, filter.grain)
}

fn draw_uncached_rim(canvas: &Canvas, rect: Rect, radii: Corners, rim: f32, grain: f32) -> bool {
    let interiors = band_interior(rect, radii, rim);
    let clip = canvas.local_clip_bounds();
    if grain <= 0.0 && clip.is_some_and(|clip| interiors.iter().any(|r| r.contains(clip))) {
        return true;
    }
    let grain_interior = (grain > 0.0)
        .then(|| {
            let matrix = canvas.local_to_device_as_3x3();
            if !matrix.is_translate()
                || matrix.translate_x().fract() != 0.0
                || matrix.translate_y().fract() != 0.0
            {
                return None;
            }
            let interior = larger_interior(interiors)?;
            let mut paint = Paint::default();
            paint.set_shader(grain_pattern(canvas, grain));
            paint.set_alpha_f(grain);
            Some((interior, paint))
        })
        .flatten();
    if let Some((interior, paint)) = &grain_interior
        && clip.is_some_and(|clip| interior.contains(clip))
    {
        canvas.draw_paint(paint);
        return true;
    }
    let Some(paint) = rim_paint(canvas, rect, radii, rim, grain) else {
        return false;
    };
    let save_count = canvas.save();
    if let Some((interior, grain_paint)) = grain_interior {
        let saved = canvas.save();
        canvas.clip_rect(interior, ClipOp::Intersect, false);
        canvas.draw_paint(&grain_paint);
        canvas.restore_to_count(saved);
        canvas.clip_rect(interior, ClipOp::Difference, false);
    } else if grain <= 0.0 {
        for interior in interiors {
            if !interior.is_empty() {
                canvas.clip_rect(interior, ClipOp::Difference, false);
            }
        }
    }
    canvas.draw_rect(rect.with_outset((1.0, 1.0)), &paint);
    canvas.restore_to_count(save_count);
    true
}

fn rim_paint(canvas: &Canvas, rect: Rect, radii: Corners, rim: f32, grain: f32) -> Option<Paint> {
    let radii = fitted_glass_radii(rect, radii);
    let uniforms: [f32; 10] = [
        rect.left,
        rect.top,
        rect.width(),
        rect.height(),
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
        rim,
        grain,
    ];
    let bytes: Vec<u8> = uniforms
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect();
    let effect = if per_corner_geometry(rect, radii) {
        &CORNER_RIM_EFFECT
    } else {
        &RIM_EFFECT
    };
    let shader = effect.with(|effect| {
        effect.as_ref()?.make_shader(
            Data::new_copy(&bytes),
            &[ChildPtr::Shader(grain_pattern(canvas, grain))],
            None,
        )
    })?;
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    paint.set_shader(shader);
    Some(paint)
}

/// Two rects whose union holds only points at least `band` inside the rounded
/// rect, plus a margin: one clear of the top and bottom corner arcs,
/// one clear of the left and right ones. Outside the corner squares the
/// signed distance is the distance to the nearest straight edge.
fn band_interior(rect: Rect, radii: Corners, band: f32) -> [Rect; 2] {
    const MARGIN: f32 = 2.0;
    let radii = fitted_glass_radii(rect, radii);
    let inset = |radius: f32| {
        if radius < 0.0 {
            -radius + band + MARGIN
        } else {
            radius.max(band) + MARGIN
        }
    };
    let top = inset(radii.top_left).max(inset(radii.top_right));
    let bottom = inset(radii.bottom_left).max(inset(radii.bottom_right));
    let left = inset(radii.top_left).max(inset(radii.bottom_left));
    let right = inset(radii.top_right).max(inset(radii.bottom_right));
    let edge = band + MARGIN;
    [
        Rect::new(
            rect.left + edge,
            rect.top + top,
            rect.right - edge,
            rect.bottom - bottom,
        ),
        Rect::new(
            rect.left + left,
            rect.top + edge,
            rect.right - right,
            rect.bottom - edge,
        ),
    ]
}

fn per_corner_geometry(rect: Rect, radii: Corners) -> bool {
    let half = rect.width().min(rect.height()) * 0.5;
    [
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ]
    .into_iter()
    .any(|r| r < 0.0 || r > half)
}

fn fitted_glass_radii(rect: Rect, radii: Corners) -> Corners {
    if per_corner_geometry(rect, radii) && !has_scoop(radii) {
        crate::shape_geometry::normalize_corners(rect.width(), rect.height(), radii)
    } else {
        radii
    }
}

fn has_scoop(radii: Corners) -> bool {
    radii.top_left < 0.0
        || radii.top_right < 0.0
        || radii.bottom_left < 0.0
        || radii.bottom_right < 0.0
}

pub(crate) fn rim_width_for_edge(edge: f32) -> f32 {
    if edge > 0.0 {
        (edge * 0.15).clamp(1.5, 5.0)
    } else {
        0.0
    }
}

fn is_unrefracted(filter: VisualFilter) -> bool {
    filter.refract_edge <= 0.0 && filter.grain <= 0.0
}

fn grain_pattern(canvas: &Canvas, grain: f32) -> Shader {
    static EMPTY: LazyLock<Shader> =
        LazyLock::new(|| skia_safe::shaders::color(skia_safe::Color::TRANSPARENT));
    if grain <= 0.0 {
        return EMPTY.clone();
    }
    static PATTERN: LazyLock<(skia_safe::Image, Shader)> = LazyLock::new(|| {
        const SIDE: usize = 256;
        let mut value = 0x7f4a7c15u32;
        let bytes: Vec<u8> = (0..SIDE * SIDE)
            .flat_map(|_| {
                value ^= value << 13;
                value ^= value >> 17;
                value ^= value << 5;
                let sample = (value >> 24) as u8;
                let alpha = (2 * i16::from(sample) - 255).unsigned_abs() as u8;
                let gray = if sample >= 128 { alpha } else { 0 };
                [gray, gray, gray, alpha]
            })
            .collect();
        let info = ImageInfo::new(
            (SIDE as i32, SIDE as i32),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        );
        let image = images::raster_from_data(&info, Data::new_copy(&bytes), SIDE * 4)
            .expect("fixed-size grain image");
        let shader = image
            .to_shader(
                (TileMode::Repeat, TileMode::Repeat),
                SamplingOptions::default(),
                None,
            )
            .expect("raster grain shader");
        (image, shader)
    });
    crate::prepared_scene::retain_image(&PATTERN.0);
    let matrix = canvas.local_to_device_as_3x3();
    if !matrix.is_identity()
        && let Some(inverse) = matrix.invert()
    {
        // Keep one grain texel per surface pixel when the pane is transformed.
        PATTERN.1.with_local_matrix(&inverse)
    } else {
        PATTERN.1.clone()
    }
}

fn flat_grain_shader(canvas: &Canvas, backdrop: Shader, grain: f32) -> Option<Shader> {
    FLAT_GRAIN_EFFECT.with(|effect| {
        effect.as_ref()?.make_shader(
            Data::new_copy(&grain.to_ne_bytes()),
            &[
                ChildPtr::Shader(grain_pattern(canvas, grain)),
                ChildPtr::Shader(backdrop),
            ],
            None,
        )
    })
}

fn draw_backdrop(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    backdrop: Shader,
) -> bool {
    if is_unrefracted(filter) {
        draw_shader(canvas, rect, radii, backdrop);
        return true;
    }
    if filter.refract_edge <= 0.0 {
        if let Some(shader) = flat_grain_shader(canvas, backdrop.clone(), filter.grain) {
            draw_shader(canvas, rect, radii, shader);
            return true;
        }
    }
    let interior = flat_lens_interior(canvas, rect, radii, filter);
    #[cfg(feature = "renderer-gpu")]
    let interior = interior.filter(|interior| {
        // Small Ganesh draws cost more to split than they save in fragment work.
        canvas.local_clip_bounds().is_some_and(|mut clip| {
            interior.contains(clip)
                || clip.intersect(*interior) && clip.width() * clip.height() >= 512.0 * 1024.0
        }) || !(crate::prepared_scene::recording_images() || canvas.recording_context().is_some())
    });
    draw_lens(canvas, rect, radii, filter, backdrop, interior)
}

fn flat_lens_interior(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
) -> Option<Rect> {
    let translation = canvas.local_to_device_as_3x3().is_translate();
    #[cfg(feature = "renderer-gpu")]
    let gpu = canvas.recording_context().is_some();
    #[cfg(not(feature = "renderer-gpu"))]
    let gpu = false;
    if !translation && !gpu {
        return None;
    }
    let interiors = band_interior(rect, radii, filter.refract_edge.max(1.0));
    if let Some(clip) = canvas.local_clip_bounds()
        && let Some(interior) = interiors.iter().find(|interior| interior.contains(clip))
    {
        return Some(*interior);
    }
    if translation {
        larger_interior(interiors)
    } else {
        None
    }
}

fn larger_interior([horizontal, vertical]: [Rect; 2]) -> Option<Rect> {
    let area = |r: Rect| r.width().max(0.0) * r.height().max(0.0);
    let interior = if area(horizontal) >= area(vertical) {
        horizontal
    } else {
        vertical
    };
    (!interior.is_empty()).then_some(interior)
}

fn draw_lens(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    backdrop: Shader,
    interior: Option<Rect>,
) -> bool {
    let interior = interior.and_then(|bounds| {
        let shader = if filter.grain > 0.0 {
            flat_grain_shader(canvas, backdrop.clone(), filter.grain)?
        } else {
            backdrop.clone()
        };
        Some((bounds, shader))
    });
    if let Some((bounds, shader)) = &interior
        && canvas
            .local_clip_bounds()
            .is_some_and(|clip| bounds.contains(clip))
    {
        let mut paint = Paint::default();
        paint.set_shader(shader.clone());
        canvas.draw_paint(&paint);
        return true;
    }
    let Some(lens) = lens_shader(canvas, rect, radii, filter, backdrop) else {
        return false;
    };
    if let Some((interior, interior_shader)) = interior {
        // Complementary hard clips composite each translucent pixel exactly once.
        let saved = canvas.save();
        canvas.clip_rect(interior, ClipOp::Intersect, false);
        draw_shader(canvas, rect, radii, interior_shader);
        canvas.restore_to_count(saved);
        let saved = canvas.save();
        canvas.clip_rect(interior, ClipOp::Difference, false);
        draw_shader(canvas, rect, radii, lens);
        canvas.restore_to_count(saved);
    } else {
        draw_shader(canvas, rect, radii, lens);
    }
    true
}

fn lens_shader(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    backdrop: Shader,
) -> Option<Shader> {
    let rim = rim_width_for_edge(filter.refract_edge);
    let radii = fitted_glass_radii(rect, radii);
    let uniforms: [f32; 13] = [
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
        filter.dispersion,
        rim,
        filter.grain,
    ];
    let bytes: Vec<u8> = uniforms
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect();
    let effect = if per_corner_geometry(rect, radii) {
        &CORNER_EFFECT
    } else {
        &EFFECT
    };
    effect.with(|effect| {
        effect.as_ref()?.make_shader(
            Data::new_copy(&bytes),
            &[
                ChildPtr::Shader(grain_pattern(canvas, filter.grain)),
                ChildPtr::Shader(backdrop),
            ],
            None,
        )
    })
}

pub(in crate::surface) fn glass_outline(
    radii: Corners,
) -> (Corners, mesh_core_elements::style::CornerShapes) {
    use mesh_core_elements::style::{CornerShape, CornerShapes};
    let shape = |r| {
        if r < 0.0 {
            CornerShape::Scoop
        } else {
            CornerShape::Round
        }
    };
    let shapes = CornerShapes {
        top_left: shape(radii.top_left),
        top_right: shape(radii.top_right),
        bottom_left: shape(radii.bottom_left),
        bottom_right: shape(radii.bottom_right),
    };
    let radii = Corners {
        top_left: radii.top_left.abs(),
        top_right: radii.top_right.abs(),
        bottom_left: radii.bottom_left.abs(),
        bottom_right: radii.bottom_right.abs(),
    };
    (radii, shapes)
}

fn draw_shader(canvas: &Canvas, rect: Rect, radii: Corners, shader: Shader) {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_shader(shader);
    if has_scoop(radii) {
        let (radii, shapes) = glass_outline(radii);
        canvas.draw_path(
            &crate::shape_geometry::scooped_path(rect, radii, shapes),
            &paint,
        );
        return;
    }
    let rrect = RRect::new_rect_radii(
        rect,
        &[
            (radii.top_left, radii.top_left).into(),
            (radii.top_right, radii.top_right).into(),
            (radii.bottom_right, radii.bottom_right).into(),
            (radii.bottom_left, radii.bottom_left).into(),
        ],
    );
    canvas.draw_rrect(rrect, &paint);
}

#[cfg(test)]
mod tests;

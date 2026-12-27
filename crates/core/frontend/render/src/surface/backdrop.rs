//! Glass optics for surface-local content and configured wallpaper.
//!
//! Surfaces the shell proves to lie over the wallpaper project it in output
//! coordinates. Other surfaces sample only their own previously painted
//! content. The compositor owns effects on the desktop beneath them (spec 04 §11).

mod lens_cache;
mod live;
mod rim_cache;

/// Release lens tiles and rim masks that no recording still draws.
pub(crate) fn release_unreferenced_glass_rasters() -> usize {
    lens_cache::release_unreferenced() + rim_cache::release_unreferenced()
}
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// Where the surface being painted sits on its output, in logical pixels.
/// The shell sets it before each surface paints; refraction samples the
/// backdrop at `origin + local position`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BackdropFrame {
    pub origin: (f32, f32),
    pub output: (f32, f32),
    /// The caller explicitly permits sampling the configured image. The shell
    /// enables this for background-layer wallpaper surfaces and for higher
    /// layers whose reserved extent provably shows only that wallpaper; other
    /// surfaces use compositor blur because foreign content may lie beneath.
    pub source_beneath: bool,
    /// The compositor refracts the real desktop behind layer surfaces.
    pub compositor_glass: bool,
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

/// The blur for a prepared copy, in tenths of a device pixel. Below 4 px,
/// neighbouring radii are indistinguishable. Rounding to half pixels lets
/// panes with nearby radii (0.8, 1.0, 1.2 px) share one copy.
fn prepared_blur_tenths(blur: f32) -> u32 {
    let blur = blur.max(0.0);
    if blur < 4.0 {
        ((blur * 2.0).round() * 5.0) as u32
    } else {
        (blur * 10.0).round() as u32
    }
}

fn prepared_extent(extent: i32, factor: i32) -> i32 {
    extent / factor + i32::from(extent % factor > 0)
}

struct BackdropSource {
    path: PathBuf,
    fingerprint: Option<ResourceFingerprint>,
    pixels: SourcePixels,
    prepared: Mutex<Vec<(PreparedKey, skia_safe::Image)>>,
    samples_as_premul: OnceLock<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreparedKey {
    width: i32,
    height: i32,
    blur_tenths: u32,
    area: SampleArea,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SampleArea {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl SampleArea {
    fn local_matrix(self, origin: (f32, f32), image: &skia_safe::Image) -> Matrix {
        let mut local = Matrix::translate((self.x as f32 - origin.0, self.y as f32 - origin.1));
        local.pre_scale(
            (
                self.w as f32 / image.width() as f32,
                self.h as f32 / image.height() as f32,
            ),
            None,
        );
        local
    }
}

impl PreparedKey {
    fn full(width: i32, height: i32, blur: f32) -> Self {
        Self {
            width,
            height,
            blur_tenths: prepared_blur_tenths(blur),
            area: SampleArea {
                x: 0,
                y: 0,
                w: width,
                h: height,
            },
        }
    }

    fn for_pane(mut self, rect: Rect, origin: (f32, f32), filter: VisualFilter) -> Self {
        let blur = self.blur_tenths as f32 / 10.0;
        if self.blur_tenths == 0 || prepared_downsample(blur) > 1 {
            return self;
        }
        // Keep full pixel density along a bar or dock. Quantizing the short
        // axis shares one copy across siblings and small layout changes. The
        // extra four pixels cover bilinear filtering and the rotated lens taps.
        let pad = (filter.refraction_reach() + 3.0 * blur + 4.0).ceil();
        let bounds = rect.with_offset(origin);
        let strip = |extent: i32, start: f32, end: f32| -> Option<(i32, i32)> {
            let from_start = end + pad;
            let from_end = extent as f32 - start + pad;
            let length = ((from_start.min(from_end) / 128.0).ceil() * 128.0) as i32;
            (length > 0 && length <= extent / 4).then(|| {
                (
                    if from_start <= from_end {
                        0
                    } else {
                        extent - length
                    },
                    length,
                )
            })
        };
        if let Some((y, h)) = strip(self.height, bounds.top, bounds.bottom) {
            self.area.y = y;
            self.area.h = h;
        } else if let Some((x, w)) = strip(self.width, bounds.left, bounds.right) {
            self.area.x = x;
            self.area.w = w;
        }
        self
    }

    fn covers(self, requested: Self) -> bool {
        self.width == requested.width
            && self.height == requested.height
            && self.blur_tenths == requested.blur_tenths
            && self.area.x <= requested.area.x
            && self.area.y <= requested.area.y
            && self.area.x + self.area.w >= requested.area.x + requested.area.w
            && self.area.y + self.area.h >= requested.area.y + requested.area.h
    }
}

static SOURCE: LazyLock<Mutex<Option<Arc<BackdropSource>>>> = LazyLock::new(|| Mutex::new(None));

/// A wallpaper decoded by [`prepare_backdrop_image`], not yet in use.
pub struct PreparedBackdropImage {
    path: Option<PathBuf>,
    /// `None` when the file was already the current source.
    source: Option<Arc<BackdropSource>>,
}

/// Load or clear the wallpaper used by refraction. Reapplying an unchanged
/// file reuses its prepared images. A failed load preserves the current source.
pub fn set_backdrop_image(path: Option<&Path>) -> Result<(), String> {
    let _update = UPDATES
        .lock()
        .map_err(|_| "backdrop update lock poisoned")?;
    install(prepare_backdrop_image(path)?)
}

/// Writers serialize settings changes while painters keep using the last
/// committed image during decode and mipmap construction.
static UPDATES: Mutex<()> = Mutex::new(());

/// Decode the wallpaper at `path` without making it current, so a caller can
/// decode off the paint thread and switch to it later with
/// [`install_backdrop_image`].
pub fn prepare_backdrop_image(path: Option<&Path>) -> Result<PreparedBackdropImage, String> {
    let Some(path) = path else {
        return Ok(PreparedBackdropImage {
            path: None,
            source: None,
        });
    };
    let current = || SOURCE.lock().map_err(|_| "backdrop source lock poisoned");
    let mut file =
        std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let fingerprint = file
        .metadata()
        .ok()
        .and_then(|meta| ResourceFingerprint::from_metadata(&meta));
    if fingerprint.is_some()
        && current()?
            .as_ref()
            .is_some_and(|source| source.path == path && source.fingerprint == fingerprint)
    {
        return Ok(PreparedBackdropImage {
            path: Some(path.to_path_buf()),
            source: None,
        });
    }
    let format = image::ImageFormat::from_path(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let mut encoded = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut encoded)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let pixels = SourcePixels::decode(Arc::from(encoded), format)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(PreparedBackdropImage {
        path: Some(path.to_path_buf()),
        source: Some(Arc::new(BackdropSource {
            path: path.to_path_buf(),
            fingerprint,
            pixels,
            prepared: Mutex::new(Vec::new()),
            samples_as_premul: OnceLock::new(),
        })),
    })
}

/// Make a prepared wallpaper current. One prepared as unchanged is loaded
/// again if the current source has since moved to another file.
pub fn install_backdrop_image(prepared: PreparedBackdropImage) -> Result<(), String> {
    let _update = UPDATES
        .lock()
        .map_err(|_| "backdrop update lock poisoned")?;
    match (&prepared.path, &prepared.source) {
        (Some(path), None) => install(prepare_backdrop_image(Some(path))?),
        _ => install(prepared),
    }
}

fn install(prepared: PreparedBackdropImage) -> Result<(), String> {
    let mut current = SOURCE.lock().map_err(|_| "backdrop source lock poisoned")?;
    let old = match (prepared.path, prepared.source) {
        (None, _) => current.take(),
        (Some(_), Some(source)) => current.replace(source),
        (Some(_), None) => None,
    };
    drop(current);
    drop(old);
    Ok(())
}

pub fn has_backdrop_image() -> bool {
    SOURCE
        .lock()
        .map(|source| source.is_some())
        .unwrap_or(false)
}

/// Estimated RGBA bytes held by the current wallpaper's decoded source and
/// prepared output images. Excludes GPU textures and references in old scenes.
pub fn backdrop_pixel_bytes() -> Option<(usize, usize)> {
    let source = SOURCE.lock().ok()?.clone()?;
    let bytes = |image: &skia_safe::Image| image.width() as usize * image.height() as usize * 4;
    let decoded = source.pixels.decoded.lock().ok()?.as_ref().map_or(0, bytes);
    let prepared = source.prepared.lock().ok()?.iter().map(|(_, image)| bytes(image)).sum();
    Some((decoded, prepared))
}

/// Drop the configured wallpaper's decoded pixels unless a frame draws them
/// directly. Prepared copies stay cached; one not yet built decodes the
/// encoded file again. The shell calls this once startup and idle prewarm
/// have settled, when every visible blur radius has its copy.
///
/// Also purges Skia's process-wide resource cache. Cover-fitting a larger
/// wallpaper into a prepared copy builds mipmaps of the source there (a third
/// of the source again, 12 MiB for 3840×2400), and Skia drops entries of a
/// freed image only on its next cache access, which a settled shell may never
/// make.
pub fn release_backdrop_source_pixels() {
    let source = SOURCE.lock().ok().and_then(|source| source.clone());
    if let Some(source) = source {
        source.pixels.release();
    }
    skia_safe::graphics::purge_resource_cache();
}

/// The wallpaper's pixels: decoded on demand from the file's bytes (~1 MiB
/// for a 3840×2400 JPEG against 37 MiB decoded) and kept until released.
struct SourcePixels {
    encoded: Option<(Arc<[u8]>, image::ImageFormat)>,
    dimensions: ISize,
    alpha_type: AlphaType,
    decoded: Mutex<Option<skia_safe::Image>>,
    drawn_directly: AtomicBool,
}

impl SourcePixels {
    fn decode(encoded: Arc<[u8]>, format: image::ImageFormat) -> Result<Self, String> {
        let image = decode(&encoded, format)?;
        let mut pixels = Self::resident(image);
        pixels.encoded = Some((encoded, format));
        Ok(pixels)
    }

    /// Pixels with no encoded form; they are never released.
    fn resident(image: skia_safe::Image) -> Self {
        Self {
            encoded: None,
            dimensions: image.dimensions(),
            alpha_type: image.alpha_type(),
            decoded: Mutex::new(Some(image)),
            drawn_directly: AtomicBool::new(false),
        }
    }

    fn image(&self) -> Option<skia_safe::Image> {
        let mut decoded = self.decoded.lock().ok()?;
        if decoded.is_none() {
            let (encoded, format) = self.encoded.as_ref()?;
            *decoded = decode(encoded, *format)
                .inspect_err(|error| tracing::warn!("backdrop image decode failed: {error}"))
                .ok();
        }
        decoded.clone()
    }

    /// The pixels for a frame that draws them as they are; such pixels are
    /// read every frame and are no longer released.
    fn image_for_direct_draw(&self) -> Option<skia_safe::Image> {
        self.drawn_directly.store(true, Ordering::Relaxed);
        self.image()
    }

    fn release(&self) -> bool {
        if self.encoded.is_none() || self.drawn_directly.load(Ordering::Relaxed) {
            return false;
        }
        self.decoded
            .lock()
            .map(|mut decoded| decoded.take().is_some())
            .unwrap_or(false)
    }
}

fn decode(encoded: &[u8], format: image::ImageFormat) -> Result<skia_safe::Image, String> {
    let decoded =
        image::load_from_memory_with_format(encoded, format).map_err(|error| error.to_string())?;
    if let image::DynamicImage::ImageRgb8(rgb) = decoded {
        return super::buffer::rgb_raster(&rgb, AlphaType::Opaque);
    }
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
        .ok_or_else(|| "could not upload decoded image".to_string())
}

impl BackdropSource {
    fn cover_fit(&self, width: i32, height: i32) -> Rect {
        let (iw, ih) = (
            self.pixels.dimensions.width as f32,
            self.pixels.dimensions.height as f32,
        );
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
        if i64::from(self.pixels.dimensions.width) * 5 > i64::from(output.0) * 6
            || i64::from(self.pixels.dimensions.height) * 5 > i64::from(output.1) * 6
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
        let Some(image) = self.pixels.image_for_direct_draw() else {
            return false;
        };
        let dst = self
            .cover_fit(output.0, output.1)
            .with_offset((-origin.0, -origin.1));
        crate::prepared_scene::retain_image(&image);
        let saved = canvas.save();
        canvas.clip_rect(rect, None, false);
        canvas.draw_image_rect_with_sampling_options(
            &image,
            None,
            dst,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &Paint::default(),
        );
        canvas.restore_to_count(saved);
        true
    }

    #[cfg(test)]
    fn prepared(&self, width: i32, height: i32, blur: f32) -> Option<skia_safe::Image> {
        self.prepared_with_budget(width, height, blur, PREPARED_CACHE_BYTES)
    }

    #[cfg(test)]
    fn prepared_with_budget(
        &self,
        width: i32,
        height: i32,
        blur: f32,
        budget: usize,
    ) -> Option<skia_safe::Image> {
        self.prepare_area(PreparedKey::full(width, height, blur), budget)
            .map(|(_, image)| image)
    }

    fn prepare_area(
        &self,
        key: PreparedKey,
        budget: usize,
    ) -> Option<(SampleArea, skia_safe::Image)> {
        let PreparedKey {
            width,
            height,
            area,
            ..
        } = key;
        // A straight-alpha image must be premultiplied before a fractional
        // lens sample interpolates its neighbours, unless all pixels are opaque.
        if key.blur_tenths == 0
            && self.pixels.dimensions == ISize::new(width, height)
            && *self.samples_as_premul.get_or_init(|| {
                self.pixels.alpha_type != AlphaType::Unpremul
                    || self.pixels.image().is_some_and(|image| {
                        image
                            .peek_pixels()
                            .is_some_and(|pixels| pixels.compute_is_opaque())
                    })
            })
        {
            return self
                .pixels
                .image_for_direct_draw()
                .map(|image| (area, image));
        }
        let mut cache = self.prepared.lock().ok()?;
        if let Some(index) = cache.iter().position(|(cached, _)| cached.covers(key)) {
            let entry = cache.remove(index);
            let hit = (entry.0.area, entry.1.clone());
            cache.push(entry);
            return Some(hit);
        }
        let blur = key.blur_tenths as f32 / 10.0;
        let factor = prepared_downsample(blur);
        let (copy_w, copy_h) = (
            prepared_extent(area.w, factor),
            prepared_extent(area.h, factor),
        );
        let mut surface = surfaces::raster_n32_premul(ISize::new(copy_w, copy_h))?;
        let canvas = surface.canvas();
        // Cover-fit in output coordinates, then map by the exact copy/output
        // ratio that `draw_refraction` inverts; rounding the copy size up must
        // not shift the image.
        canvas.scale((copy_w as f32 / area.w as f32, copy_h as f32 / area.h as f32));
        canvas.translate((-area.x as f32, -area.y as f32));
        let dst = self.cover_fit(width, height);
        // Attaching mipmaps eagerly also copies the entire source. Let the
        // raster sampler request levels only when the cover fit shrinks it.
        let source = self.pixels.image()?;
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
            &source,
            None,
            dst,
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &paint,
        );
        drop(source);
        let image = surface.image_snapshot();
        let bytes = |image: &skia_safe::Image| image.width() as usize * image.height() as usize * 4;
        let image_bytes = bytes(&image);
        if image_bytes > budget {
            return Some((area, image));
        }
        cache.retain(|(cached, _)| !key.covers(*cached));
        let mut total =
            cache.iter().map(|(_, cached)| bytes(cached)).sum::<usize>() + image_bytes;
        while total > budget && !cache.is_empty() {
            total -= bytes(&cache.remove(0).1);
        }
        cache.push((key, image.clone()));
        Some((area, image))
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
        && filter.declared_tone().is_none()
        && radii == Corners::zero()
        && local_to_surface == mesh_core_elements::AffineTransform::IDENTITY
        && source.draw_plain(canvas, rect, (output_w, output_h), frame.origin)
    {
        return true;
    }
    let mut key = PreparedKey::full(output_w, output_h, filter.blur_radius);
    if local_to_surface == mesh_core_elements::AffineTransform::IDENTITY {
        key = key.for_pane(rect, frame.origin, filter);
    }
    let Some((area, prepared)) = source.prepare_area(key, PREPARED_CACHE_BYTES) else {
        return false;
    };
    crate::prepared_scene::retain_image(&prepared);
    let mut local = area.local_matrix(frame.origin, &prepared);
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
    // Glass lifts the colour of what it shows and dims bright content so
    // light text on it stays legible; an unlensed pane is the wallpaper
    // itself and stays exact unless it declares its own tone.
    let backdrop = if filter.refract_edge > 0.0 {
        backdrop.with_color_filter(glass_tone(filter))
    } else if let Some((saturation, gain)) = filter.declared_tone() {
        backdrop.with_color_filter(tone_matrix(saturation, gain))
    } else {
        backdrop
    };
    if local_to_surface == mesh_core_elements::AffineTransform::IDENTITY
        && lens_cache::draw(
            canvas,
            rect,
            radii,
            filter,
            lens_cache::LensSource {
                prepared: &prepared,
                output: (output_w, output_h),
                origin: frame.origin,
                backdrop: &backdrop,
            },
        )
    {
        return true;
    }
    draw_backdrop(canvas, rect, radii, filter, backdrop)
}

/// Vibrancy, then highlight compression: luminance above `KNEE` rises at
/// `SLOPE` of its source rate, so a sky behind dark-mode glass reads as
/// tinted glass rather than a light pane under white text.
const ADAPT_SKSL: &str = r#"
const half KNEE = 0.42;
const half SLOPE = 0.35;
half4 main(half4 c) {
    half a = max(c.a, 0.0001);
    half luma = dot(c.rgb, half3(0.2126, 0.7152, 0.0722)) / a;
    if (luma <= KNEE) {
        return c;
    }
    half target = KNEE + (luma - KNEE) * SLOPE;
    return half4(c.rgb * (target / luma), c.a);
}
"#;

/// Saturation and gain of a wallpaper lens that declares neither.
const LENS_SATURATION: f32 = 1.5;
const LENS_GAIN: f32 = 1.08;

/// The tone of a wallpaper lens: `saturate()` and `brightness()`, or the
/// lens defaults, then highlight compression.
fn glass_tone(filter: VisualFilter) -> skia_safe::ColorFilter {
    thread_local! {
        static ADAPT: Option<skia_safe::ColorFilter> =
            RuntimeEffect::make_for_color_filter(ADAPT_SKSL, None)
                .map_err(|error| tracing::error!("glass tone filter failed to compile: {error}"))
                .ok()
                .and_then(|effect| effect.make_color_filter(Data::new_empty(), None));
        static DEFAULT: skia_safe::ColorFilter = compressed(tone_matrix(LENS_SATURATION, LENS_GAIN));
    }
    fn compressed(tone: skia_safe::ColorFilter) -> skia_safe::ColorFilter {
        match ADAPT.with(Clone::clone) {
            Some(adapt) => skia_safe::color_filters::compose(adapt, tone.clone()).unwrap_or(tone),
            None => tone,
        }
    }
    match filter.declared_tone() {
        None => DEFAULT.with(Clone::clone),
        Some(_) => compressed(tone_matrix(
            filter.saturate.unwrap_or(LENS_SATURATION),
            filter.brightness.unwrap_or(LENS_GAIN),
        )),
    }
}

/// `saturation` around Rec. 709 luma, which keeps greys neutral, then `gain`.
pub(in crate::surface) fn tone_matrix(saturation: f32, gain: f32) -> skia_safe::ColorFilter {
    let [r, g, b] = [0.2126, 0.7152, 0.0722].map(|luma| luma * (1.0 - saturation) * gain);
    let s = saturation * gain;
    #[rustfmt::skip]
    let matrix = [
        r + s, g,     b,     0.0, 0.0,
        r,     g + s, b,     0.0, 0.0,
        r,     g,     b + s, 0.0, 0.0,
        0.0,   0.0,   0.0,   1.0, 0.0,
    ];
    skia_safe::color_filters::matrix_row_major(&matrix, None)
}

/// Paint the rim highlight and procedural grain over what is already beneath.
/// `rect`, `radii` and `filter` are device-scaled. Returns false when both
/// effects are disabled.
pub(crate) fn draw_rim(canvas: &Canvas, rect: Rect, radii: Corners, filter: VisualFilter) -> bool {
    let rim = rim_width_for_edge(filter.refract_edge);
    if (rim <= 0.0 && filter.grain <= 0.0) || rect.is_empty() {
        return false;
    }
    let light = RimLight::of(filter);
    if filter.grain <= 0.0
        && !has_scoop(radii)
        && rim_cache::draw(canvas, rect, radii, rim, light)
    {
        return true;
    }
    draw_uncached_rim(canvas, rect, radii, rim, filter.grain, light)
}

/// The parts of a filter that shape the rim's lighting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RimLight {
    pub(super) curve: f32,
    pub(super) reflection: f32,
}

impl RimLight {
    pub(super) fn of(filter: VisualFilter) -> Self {
        Self {
            curve: filter.refract_curve,
            reflection: filter.reflection,
        }
    }
}

fn draw_uncached_rim(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    rim: f32,
    grain: f32,
    light: RimLight,
) -> bool {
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
    let Some(paint) = rim_paint(canvas, rect, radii, rim, grain, light) else {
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

fn rim_paint(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    rim: f32,
    grain: f32,
    light: RimLight,
) -> Option<Paint> {
    let radii = fitted_glass_radii(rect, radii);
    let uniforms: [f32; 12] = [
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
        light.curve,
        light.reflection,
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
        edge.clamp(1.5, 16.0)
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
        }) || !gpu_canvas(canvas)
    });
    draw_lens(canvas, rect, radii, filter, backdrop, interior)
}

/// Whether `canvas` draws or records for Ganesh.
fn gpu_canvas(canvas: &Canvas) -> bool {
    #[cfg(feature = "renderer-gpu")]
    {
        crate::prepared_scene::recording_images() || canvas.recording_context().is_some()
    }
    #[cfg(not(feature = "renderer-gpu"))]
    {
        let _ = canvas;
        false
    }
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
    let uniforms: [f32; 15] = [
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
        filter.refract_curve,
        filter.reflection,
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

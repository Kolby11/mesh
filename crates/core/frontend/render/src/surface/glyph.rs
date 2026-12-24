//! Font glyph rasterization for icon font packs (Material Symbols, Nerd
//! Font, etc.). Uses swash to render a single glyph at a requested pixel
//! size with optional variable-font axis settings (FILL, wght, GRAD,
//! opsz). Output is an 8-bit alpha mask that the painter blits with the
//! icon's tint color, so glyphs flow through the same theme-token coloring
//! path as monochrome SVG icons.

use super::profiling;
use super::resource_broker::{PendingResourceConsumers, ResourceBroker, ResourceBrokerContext};
#[cfg(test)]
use super::{PixelBuffer, PixelCanvasSession};
use super::{checked_pixel_bytes, resource_generation_is_current};
use mesh_core_elements::lru::ByteLruCache;
use mesh_core_elements::style::Color;
use mesh_core_icon::SupportedAxes;
use mesh_core_resources::{
    ResourceByteReservation, ResourceFingerprint, SharedBytes, resource_fingerprint,
    resource_revision,
};
use skia_safe::{
    AlphaType, Canvas, ColorType, Data, ImageInfo, Paint, Rect, SamplingOptions, images,
};
use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::Format;
use swash::{FontRef, GlyphId};

/// Variable-font axis settings sourced from CSS `--icon-*` custom
/// properties. Only fields whose corresponding axis is declared
/// `supported` by the font pack actually take effect; others are silently
/// ignored.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GlyphAxes {
    pub fill: Option<f32>,
    pub weight: Option<f32>,
    pub grade: Option<f32>,
    pub optical_size: Option<f32>,
}

impl GlyphAxes {
    pub fn is_default(&self) -> bool {
        self.fill.is_none()
            && self.weight.is_none()
            && self.grade.is_none()
            && self.optical_size.is_none()
    }
}

/// Raster cache key. The mask is tinted when drawn, so its colour is not part
/// of the key; size is quantized to integer px since fractional sizes hash
/// poorly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    font_path: u64,
    resource_revision: u64,
    font_fingerprint: Option<ResourceFingerprint>,
    codepoint: u32,
    px: u32,
    fill_q: i32,
    weight_q: i32,
    grade_q: i32,
    opsz_q: i32,
}

/// Identifies a glyph's rasterized *shape* — everything the alpha mask
/// actually depends on — independent of variable-font axes. Used to
/// find a visually-close, already-rasterized stand-in while the exact
/// `GlyphCacheKey` (which also varies with the axes) is still being
/// rasterized off-thread, so a pseudo-state change like `:hover` never
/// blanks the icon for a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphShapeKey {
    font_path: u64,
    resource_revision: u64,
    font_fingerprint: Option<ResourceFingerprint>,
    codepoint: u32,
    px: u32,
}

impl From<GlyphCacheKey> for GlyphShapeKey {
    fn from(key: GlyphCacheKey) -> Self {
        GlyphShapeKey {
            font_path: key.font_path,
            resource_revision: key.resource_revision,
            font_fingerprint: key.font_fingerprint,
            codepoint: key.codepoint,
            px: key.px,
        }
    }
}

#[derive(Debug, Clone)]
struct CachedGlyph {
    width: u32,
    height: u32,
    placement_left: i32,
    pixels: Arc<[u8]>,
}

struct GlyphJobResult {
    key: GlyphCacheKey,
    glyph: Option<CachedGlyph>,
    cancelled: bool,
    elapsed: std::time::Duration,
    _budget: ResourceByteReservation,
}

struct GlyphRasterQueue {
    result_sender: Sender<GlyphJobResult>,
    receiver: Receiver<GlyphJobResult>,
    pending: PendingResourceConsumers<GlyphCacheKey>,
}

static GLYPH_RASTER_QUEUE: OnceLock<Mutex<GlyphRasterQueue>> = OnceLock::new();
static GLYPH_RASTER_RESULTS_READY: AtomicBool = AtomicBool::new(false);

fn glyph_raster_queue() -> &'static Mutex<GlyphRasterQueue> {
    GLYPH_RASTER_QUEUE.get_or_init(|| {
        let (result_sender, result_receiver) = mpsc::channel::<GlyphJobResult>();
        Mutex::new(GlyphRasterQueue {
            result_sender,
            receiver: result_receiver,
            pending: PendingResourceConsumers::default(),
        })
    })
}

fn drain_glyph_raster_jobs() {
    let results = {
        let Some(queue) = GLYPH_RASTER_QUEUE.get() else {
            return;
        };
        let Ok(mut queue) = queue.lock() else {
            return;
        };
        let mut results = Vec::new();
        while let Ok(result) = queue.receiver.try_recv() {
            let waiters = queue.pending.remove(&result.key);
            results.push((result, waiters));
        }
        results
    };

    let mut completed = false;
    for (result, waiters) in results {
        if result.cancelled || !resource_generation_is_current(result.key.resource_revision) {
            continue;
        }
        profiling::record_icon_image_raster(result.elapsed);
        cache_store(result.key, result.glyph);
        waiters.notify();
        completed = true;
    }
    if completed {
        GLYPH_RASTER_RESULTS_READY.store(true, Ordering::Release);
    }
}

pub fn poll_glyph_raster_jobs() -> bool {
    drain_glyph_raster_jobs();
    GLYPH_RASTER_RESULTS_READY.swap(false, Ordering::AcqRel)
}

pub fn glyph_raster_jobs_pending() -> bool {
    let pending = GLYPH_RASTER_QUEUE
        .get()
        .and_then(|queue| queue.lock().ok())
        .is_some_and(|queue| !queue.pending.is_empty());
    pending || GLYPH_RASTER_RESULTS_READY.load(Ordering::Acquire)
}

/// Queue one font glyph for off-thread byte loading and swash rasterization.
/// `None` means the worker is unavailable; `Some(false)` means an equivalent
/// job is already pending or the bounded queue is full.
fn schedule_glyph_raster_job(
    key: GlyphCacheKey,
    font_path: &Path,
    font_bytes: Option<SharedBytes>,
    codepoint: u32,
    px: u32,
    axes: GlyphAxes,
    supported: SupportedAxes,
) -> Option<bool> {
    let Some(work_bytes) = glyph_work_bytes(px) else {
        return Some(false);
    };
    let Ok(mut queue) = glyph_raster_queue().lock() else {
        return None;
    };
    if !queue.pending.insert(key.clone()) {
        return Some(false);
    }
    let result_sender = queue.result_sender.clone();
    let result_key = key.clone();
    let cancellation_key = key.clone();
    let cancellation_sender = result_sender.clone();
    let job_font_path = font_path.to_path_buf();
    let job_font_bytes = font_bytes;
    let Some(broker) = ResourceBroker::global() else {
        queue.pending.remove(&key);
        return None;
    };
    let scheduled = broker.submit(
        work_bytes,
        move |context: ResourceBrokerContext| {
            let started = std::time::Instant::now();
            let glyph = if context.is_current() {
                rasterize(
                    &job_font_path,
                    job_font_bytes,
                    codepoint,
                    px,
                    axes,
                    supported,
                )
            } else {
                None
            };
            let cancelled = !context.is_current();
            let reservation = context.into_reservation();
            let _ = result_sender.send(GlyphJobResult {
                key: result_key,
                glyph: if cancelled { None } else { glyph },
                cancelled,
                elapsed: started.elapsed(),
                _budget: reservation,
            });
        },
        move |reservation| {
            let _ = cancellation_sender.send(GlyphJobResult {
                key: cancellation_key,
                glyph: None,
                cancelled: true,
                elapsed: std::time::Duration::ZERO,
                _budget: reservation,
            });
        },
    );
    match scheduled {
        Some(true) => Some(true),
        Some(false) => {
            queue.pending.remove(&key);
            Some(false)
        }
        None => {
            queue.pending.remove(&key);
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontBytesCacheKey {
    path: Arc<Path>,
    resource_revision: u64,
    fingerprint: ResourceFingerprint,
}

type FontBytesCache = Mutex<ByteLruCache<FontBytesCacheKey, SharedBytes>>;

static FONT_BYTES: OnceLock<FontBytesCache> = OnceLock::new();
static GLYPH_CACHE: OnceLock<Mutex<ByteLruCache<GlyphCacheKey, Option<CachedGlyph>>>> =
    OnceLock::new();
const FONT_BYTES_CACHE_CAPACITY: usize = 32;
const GLYPH_CACHE_CAPACITY: usize = 1024;
const FONT_BYTES_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
const GLYPH_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_GLYPH_PX: u32 = 2048;

// Thread-local Skia image cache for icon-font glyph renders, keyed by GlyphCacheKey.
// Avoids rebuilding Skia A8 images on every paint frame.
const ICON_GLYPH_SKIA_CAPACITY: usize = 512;
const ICON_GLYPH_SKIA_MAX_BYTES: usize = 8 * 1024 * 1024;
const LAST_GOOD_GLYPH_CAPACITY: usize = 1024;
const LAST_GOOD_GLYPH_MAX_BYTES: usize = 128 * 1024;
thread_local! {
    static ICON_GLYPH_SKIA: RefCell<ByteLruCache<GlyphCacheKey, skia_safe::Image>> =
        RefCell::new(ByteLruCache::new(ICON_GLYPH_SKIA_CAPACITY, ICON_GLYPH_SKIA_MAX_BYTES));
}

// Most recently rasterized exact key per glyph shape, so a miss on a new
// axes combination (e.g. entering `:hover`) can keep drawing the
// previous variant for this shape instead of blanking the icon while the
// real one rasterizes off-thread.
static LAST_GOOD_GLYPH_KEY: OnceLock<Mutex<ByteLruCache<GlyphShapeKey, GlyphCacheKey>>> =
    OnceLock::new();

fn last_good_glyph_key_map() -> &'static Mutex<ByteLruCache<GlyphShapeKey, GlyphCacheKey>> {
    LAST_GOOD_GLYPH_KEY.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            LAST_GOOD_GLYPH_CAPACITY,
            LAST_GOOD_GLYPH_MAX_BYTES,
        ))
    })
}

fn remember_last_good_glyph_key(key: GlyphCacheKey) {
    if let Ok(mut map) = last_good_glyph_key_map().lock() {
        map.insert(
            GlyphShapeKey::from(key),
            key,
            2 * std::mem::size_of::<GlyphCacheKey>(),
        );
    }
}

fn last_good_glyph_key_for_shape(shape: GlyphShapeKey) -> Option<GlyphCacheKey> {
    last_good_glyph_key_map()
        .lock()
        .ok()
        .and_then(|mut map| map.get(&shape).copied())
}

fn font_bytes_cache() -> &'static FontBytesCache {
    FONT_BYTES.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            FONT_BYTES_CACHE_CAPACITY,
            FONT_BYTES_CACHE_MAX_BYTES,
        ))
    })
}

fn glyph_cache() -> &'static Mutex<ByteLruCache<GlyphCacheKey, Option<CachedGlyph>>> {
    GLYPH_CACHE.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            GLYPH_CACHE_CAPACITY,
            GLYPH_CACHE_MAX_BYTES,
        ))
    })
}

fn font_bytes(path: &Path) -> Option<SharedBytes> {
    let revision = resource_revision();
    let fingerprint = resource_fingerprint(path)?;
    let key = FontBytesCacheKey {
        path: Arc::from(path),
        resource_revision: revision,
        fingerprint,
    };
    let cache = font_bytes_cache();
    let entries = match cache.lock() {
        Ok(mut guard) => {
            let entries = guard.len();
            if let Some(bytes) = guard.get(&key) {
                profiling::record_font_bytes_cache_lookup(true, entries, FONT_BYTES_CACHE_CAPACITY);
                return Some(bytes.clone());
            }
            entries
        }
        Err(_) => 0,
    };
    profiling::record_font_bytes_cache_lookup(false, entries, FONT_BYTES_CACHE_CAPACITY);
    let bytes = read_font_bytes(path)?;
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, bytes.clone(), bytes.len());
        profiling::update_font_bytes_cache_entries(guard.len(), FONT_BYTES_CACHE_CAPACITY);
    }
    Some(bytes)
}

fn read_font_bytes(path: &Path) -> Option<SharedBytes> {
    let file = std::fs::File::open(path).ok()?;
    SharedBytes::map_file(&file, FONT_BYTES_CACHE_MAX_BYTES).ok()
}

fn rasterize(
    font_path: &Path,
    prepared_bytes: Option<SharedBytes>,
    codepoint: u32,
    px: u32,
    axes: GlyphAxes,
    supported: SupportedAxes,
) -> Option<CachedGlyph> {
    glyph_work_bytes(px)?;
    let bytes = prepared_bytes.or_else(|| font_bytes(font_path))?;
    if bytes.len() > FONT_BYTES_CACHE_MAX_BYTES {
        return None;
    }
    let font = FontRef::from_index(bytes.as_ref(), 0)?;
    let glyph_id = font.charmap().map(char::from_u32(codepoint)?);
    if glyph_id == 0 {
        return None;
    }
    let mut ctx = ScaleContext::new();
    let mut builder = ctx.builder(font).size(px as f32).hint(true);
    let mut variations: Vec<(&str, f32)> = Vec::new();
    if supported.fill
        && let Some(v) = axes.fill
    {
        variations.push(("FILL", v.clamp(0.0, 1.0)));
    }
    if supported.weight
        && let Some(v) = axes.weight
    {
        variations.push(("wght", v.clamp(100.0, 700.0)));
    }
    if supported.grade
        && let Some(v) = axes.grade
    {
        variations.push(("GRAD", v.clamp(-25.0, 200.0)));
    }
    if supported.optical_size
        && let Some(v) = axes.optical_size
    {
        variations.push(("opsz", v.clamp(20.0, 48.0)));
    }
    if !variations.is_empty() {
        builder = builder.variations(variations.iter().copied());
    }
    let mut scaler = builder.build();
    let image = Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ])
    .format(Format::Alpha)
    .render(&mut scaler, GlyphId::from(glyph_id))?;
    if !matches!(image.content, Content::Mask) {
        // Color/bitmap glyphs aren't supported by the monochrome blit path
        // yet; fall back to "missing" by returning None so the resolver chain
        // can show the built-in glyph.
        return None;
    }
    Some(CachedGlyph {
        width: image.placement.width,
        height: image.placement.height,
        placement_left: image.placement.left,
        pixels: image.data.into(),
    })
}

fn cache_lookup(key: GlyphCacheKey) -> Option<Option<CachedGlyph>> {
    let cache = glyph_cache();
    let mut guard = cache.lock().ok()?;
    let value = guard.get(&key).cloned();
    profiling::record_glyph_cache_lookup(value.is_some(), guard.len(), GLYPH_CACHE_CAPACITY);
    value
}

fn cache_store(key: GlyphCacheKey, value: Option<CachedGlyph>) {
    if value.is_some() {
        remember_last_good_glyph_key(key);
    }
    let cache = glyph_cache();
    if let Ok(mut guard) = cache.lock() {
        let weight = value.as_ref().map_or(1, |glyph| glyph.pixels.len().max(1));
        guard.insert(key, value, weight);
        profiling::update_glyph_cache_entries(guard.len(), GLYPH_CACHE_CAPACITY);
    }
}

fn glyph_work_bytes(px: u32) -> Option<usize> {
    if px == 0 || px > MAX_GLYPH_PX {
        return None;
    }
    checked_pixel_bytes(px, px, 1)
}

fn hash_path(path: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

fn quantize(value: Option<f32>) -> i32 {
    match value {
        Some(v) => (v * 100.0).round() as i32,
        None => i32::MIN,
    }
}

fn glyph_cache_key_with_fingerprint(
    font_path: &Path,
    font_fingerprint: Option<ResourceFingerprint>,
    codepoint: u32,
    px: u32,
    supported_axes: SupportedAxes,
    axes: GlyphAxes,
) -> GlyphCacheKey {
    GlyphCacheKey {
        font_path: hash_path(font_path),
        resource_revision: resource_revision(),
        font_fingerprint,
        codepoint,
        px,
        fill_q: if supported_axes.fill {
            quantize(axes.fill)
        } else {
            i32::MIN
        },
        weight_q: if supported_axes.weight {
            quantize(axes.weight)
        } else {
            i32::MIN
        },
        grade_q: if supported_axes.grade {
            quantize(axes.grade)
        } else {
            i32::MIN
        },
        opsz_q: if supported_axes.optical_size {
            quantize(axes.optical_size)
        } else {
            i32::MIN
        },
    }
}

#[cfg(test)]
fn glyph_cache_key(
    font_path: &Path,
    codepoint: u32,
    px: u32,
    supported_axes: SupportedAxes,
    axes: GlyphAxes,
) -> GlyphCacheKey {
    glyph_cache_key_with_fingerprint(
        font_path,
        resource_fingerprint(font_path),
        codepoint,
        px,
        supported_axes,
        axes,
    )
}

/// Render a glyph from a font pack into the buffer at the given destination
/// rectangle, recoloring the alpha mask to `tint`. Returns `false` when the
/// glyph couldn't be rasterized (font missing, unmapped codepoint, color
/// glyph) so the caller can fall back to the built-in missing-icon glyph.
#[cfg(test)]
pub fn draw_font_glyph(
    buffer: &mut PixelBuffer,
    font_path: &Path,
    codepoint: u32,
    supported_axes: SupportedAxes,
    axes: GlyphAxes,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) -> bool {
    PixelCanvasSession::new(buffer)
        .with_canvas(|canvas| {
            draw_font_glyph_on_canvas(
                canvas,
                font_path,
                None,
                resource_fingerprint(font_path),
                codepoint,
                supported_axes,
                axes,
                dest_x,
                dest_y,
                dest_w,
                dest_h,
                tint,
            )
        })
        .unwrap_or(false)
}

/// Render a glyph from a font pack onto a Skia canvas, using a thread-local
/// Skia image cache to avoid rebuilding the A8 image on every paint frame.
/// Returns `false` when the glyph couldn't be rasterized.
pub fn draw_font_glyph_on_canvas(
    canvas: &Canvas,
    font_path: &Path,
    prepared_bytes: Option<&SharedBytes>,
    font_fingerprint: Option<ResourceFingerprint>,
    codepoint: u32,
    supported_axes: SupportedAxes,
    axes: GlyphAxes,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) -> bool {
    drain_glyph_raster_jobs();
    let raster_scale = super::icon::canvas_raster_scale(canvas);
    let px = (dest_w.max(dest_h).max(1) as f32 * raster_scale).ceil() as u32;
    let fingerprint = font_fingerprint;
    let key = glyph_cache_key_with_fingerprint(
        font_path,
        fingerprint,
        codepoint,
        px,
        supported_axes,
        axes,
    );

    let (glyph, effective_key) = match cache_lookup(key) {
        Some(value) => (value, key),
        None => {
            // Tests draw the exact variant, so their pixels do not depend on
            // what was rasterized before.
            #[cfg(test)]
            {
                rasterize_on_render_thread(
                    key,
                    font_path,
                    prepared_bytes,
                    codepoint,
                    px,
                    axes,
                    supported_axes,
                )
            }
            #[cfg(not(test))]
            {
                stand_in_or_rasterize(
                    key,
                    font_path,
                    prepared_bytes,
                    codepoint,
                    px,
                    axes,
                    supported_axes,
                )
            }
        }
    };
    let Some(glyph) = glyph else {
        return false;
    };
    let key = effective_key;

    let skia_image = ICON_GLYPH_SKIA.with(|cell| {
        let mut atlas = cell.borrow_mut();
        let entries = atlas.len();
        if let Some(img) = atlas.get(&key) {
            profiling::record_skia_glyph_cache_lookup(true, entries, ICON_GLYPH_SKIA_CAPACITY);
            return Some(img.clone());
        }
        profiling::record_skia_glyph_cache_lookup(false, entries, ICON_GLYPH_SKIA_CAPACITY);
        let info = ImageInfo::new(
            (glyph.width as i32, glyph.height as i32),
            ColorType::Alpha8,
            AlphaType::Premul,
            None,
        );
        let row_bytes = glyph.width as usize;
        let data = Data::new_copy(&glyph.pixels);
        let img = images::raster_from_data(&info, data, row_bytes)?;
        atlas.insert(key, img.clone(), glyph.pixels.len());
        profiling::update_skia_glyph_cache_entries(atlas.len(), ICON_GLYPH_SKIA_CAPACITY);
        Some(img)
    });
    let Some(skia_image) = skia_image else {
        return false;
    };

    let dest_rect = if raster_scale == 1.0 {
        let pad_x = ((dest_w - glyph.width as i32).max(0)) / 2;
        let pad_y = ((dest_h - glyph.height as i32).max(0)) / 2;
        let origin_x = dest_x + pad_x + glyph.placement_left.min(0).abs();
        let origin_y = dest_y + pad_y;
        Rect::from_xywh(
            origin_x as f32,
            origin_y as f32,
            glyph.width as f32,
            glyph.height as f32,
        )
    } else {
        let width = glyph.width as f32 / raster_scale;
        let height = glyph.height as f32 / raster_scale;
        let pad_x = ((dest_w as f32 - width).max(0.0) / 2.0).floor();
        let pad_y = ((dest_h as f32 - height).max(0.0) / 2.0).floor();
        let left = glyph.placement_left.min(0).abs() as f32 / raster_scale;
        Rect::from_xywh(dest_x as f32 + pad_x + left, dest_y as f32 + pad_y, width, height)
    };
    let sampling = if raster_scale == 1.0 {
        SamplingOptions::default()
    } else {
        super::icon::resampled_sampling()
    };
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    paint.set_argb(tint.a, tint.r, tint.g, tint.b);
    let (skia_image, source) = crate::surface::image_pages::resolve(&skia_image);
    crate::prepared_scene::retain_image(&skia_image);
    canvas.draw_image_rect_with_sampling_options(
        &skia_image,
        source
            .as_ref()
            .map(|rect| (rect, skia_safe::canvas::SrcRectConstraint::Strict)),
        dest_rect,
        sampling,
        &paint,
    );
    true
}

/// A glyph to draw while `key` is not cached, and the key it is cached under.
///
/// The most recently rasterized variant of the same shape stands in while a
/// worker prepares the exact one, so a pseudo-state change (e.g. `:hover`
/// flipping `--icon-fill`) never blanks the icon for a frame. A shape never
/// drawn before has no stand-in and is rasterized here instead of on a worker.
fn stand_in_or_rasterize(
    key: GlyphCacheKey,
    font_path: &Path,
    prepared_bytes: Option<&SharedBytes>,
    codepoint: u32,
    px: u32,
    axes: GlyphAxes,
    supported_axes: SupportedAxes,
) -> (Option<CachedGlyph>, GlyphCacheKey) {
    let stand_in = last_good_glyph_key_for_shape(GlyphShapeKey::from(key))
        .and_then(|key| Some((cache_lookup(key).flatten()?, key)));
    let Some((glyph, stand_in_key)) = stand_in else {
        return rasterize_on_render_thread(
            key,
            font_path,
            prepared_bytes,
            codepoint,
            px,
            axes,
            supported_axes,
        );
    };
    let _ = schedule_glyph_raster_job(
        key,
        font_path,
        prepared_bytes.cloned(),
        codepoint,
        px,
        axes,
        supported_axes,
    );
    (Some(glyph), stand_in_key)
}

fn rasterize_on_render_thread(
    key: GlyphCacheKey,
    font_path: &Path,
    prepared_bytes: Option<&SharedBytes>,
    codepoint: u32,
    px: u32,
    axes: GlyphAxes,
    supported_axes: SupportedAxes,
) -> (Option<CachedGlyph>, GlyphCacheKey) {
    // A first-frame icon is much more useful than a missing-glyph marker. The
    // bundled icon fonts are already bounded by `glyph_work_bytes`, and the
    // synchronous path is only used when no exact or last-good shape is in the
    // cache. Subsequent paints remain cache-only.
    let started = std::time::Instant::now();
    let glyph = rasterize(
        font_path,
        prepared_bytes.cloned(),
        codepoint,
        px,
        axes,
        supported_axes,
    );
    profiling::record_icon_image_raster(started.elapsed());
    cache_store(key, glyph.clone());
    (glyph, key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    fn glyph_test_lock() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
    }

    fn clear_glyph_cache() {
        if let Some(cache) = GLYPH_CACHE.get() {
            cache.lock().unwrap().clear();
        }
    }

    fn cached_test_key(
        font_path: &Path,
        px: u32,
        supported_axes: SupportedAxes,
        axes: GlyphAxes,
    ) -> GlyphCacheKey {
        glyph_cache_key(font_path, 'a' as u32, px, supported_axes, axes)
    }

    #[test]
    fn cached_font_glyph_hits_do_not_record_raster_time() {
        let _guard = glyph_test_lock();
        clear_glyph_cache();
        profiling::reset_raster_metrics();

        let font_path = Path::new("/tmp/phase26-cached-glyph.ttf");
        let tint = Color {
            r: 32,
            g: 96,
            b: 180,
            a: 255,
        };
        let supported_axes = SupportedAxes::default();
        let axes = GlyphAxes::default();
        let key = cached_test_key(font_path, 12, supported_axes, axes);
        cache_store(
            key,
            Some(CachedGlyph {
                width: 2,
                height: 2,
                placement_left: 0,
                pixels: vec![255, 128, 64, 255].into(),
            }),
        );

        let mut buffer = PixelBuffer::new(8, 8);
        assert!(draw_font_glyph(
            &mut buffer,
            font_path,
            'a' as u32,
            supported_axes,
            axes,
            1,
            1,
            12,
            12,
            tint,
        ));

        let metrics = profiling::raster_metrics();
        assert_eq!(
            metrics.icon_image_raster_micros, 0,
            "cache hits should keep cached glyph blits out of icon_image_raster timing"
        );
        assert_eq!(metrics.glyph_cache_hits, 1);
        assert_eq!(metrics.glyph_cache_misses, 0);
        assert_eq!(metrics.glyph_cache_entries, 1);
        assert_eq!(metrics.glyph_cache_capacity, GLYPH_CACHE_CAPACITY as u64);
        assert!(
            buffer.data().iter().any(|channel| *channel > 0),
            "cached glyph draw should still paint into the destination buffer"
        );

        clear_glyph_cache();
    }

    #[test]
    fn bundled_material_symbols_font_rasterizes_with_variable_axes() {
        let font_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../../modules/icon-packs/material-symbols/assets/MaterialSymbolsRounded.ttf",
        );
        assert!(font_path.is_file());

        let glyph = rasterize(
            &font_path,
            None,
            0xe8b8,
            24,
            GlyphAxes {
                fill: Some(1.0),
                weight: Some(500.0),
                grade: Some(0.0),
                optical_size: Some(24.0),
            },
            SupportedAxes {
                fill: true,
                weight: true,
                grade: true,
                optical_size: true,
            },
        )
        .expect("settings glyph should rasterize");

        assert!(glyph.width > 0 && glyph.height > 0);
        assert!(glyph.pixels.iter().any(|alpha| *alpha > 0));
    }

    #[test]
    fn prepared_font_bytes_rasterize_after_the_source_file_is_removed() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../../modules/icon-packs/material-symbols/assets/MaterialSymbolsRounded.ttf",
        );
        let bytes = SharedBytes::from(std::fs::read(&source).unwrap());
        let temp = tempfile::tempdir().unwrap();
        let replaced = temp.path().join("icons.ttf");
        std::fs::write(&replaced, &bytes).unwrap();
        std::fs::remove_file(&replaced).unwrap();

        let glyph = rasterize(
            &replaced,
            Some(bytes),
            0xe8b8,
            24,
            GlyphAxes::default(),
            SupportedAxes::default(),
        )
        .expect("prepared bytes should be sufficient for glyph rasterization");
        assert!(glyph.pixels.iter().any(|alpha| *alpha > 0));
    }

    #[test]
    fn prepared_font_glyph_draws_visible_pixels_on_skia_canvas() {
        let font_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../../modules/icon-packs/material-symbols/assets/MaterialSymbolsRounded.ttf",
        );
        let bytes = SharedBytes::map_file(
            &std::fs::File::open(&font_path).unwrap(),
            FONT_BYTES_CACHE_MAX_BYTES,
        )
        .unwrap();
        let supported = SupportedAxes {
            fill: true,
            weight: true,
            grade: true,
            optical_size: true,
        };
        let axes = GlyphAxes {
            fill: Some(0.0),
            weight: Some(400.0),
            grade: Some(0.0),
            optical_size: Some(24.0),
        };
        let tint = Color {
            r: 220,
            g: 220,
            b: 240,
            a: 255,
        };
        let mut buffer = PixelBuffer::new(32, 32);
        let mut session = PixelCanvasSession::new(&mut buffer);
        let drew = session
            .with_canvas(|canvas| {
                draw_font_glyph_on_canvas(
                    canvas,
                    &font_path,
                    Some(&bytes),
                    resource_fingerprint(&font_path),
                    0xe8b8,
                    supported,
                    axes,
                    4,
                    4,
                    24,
                    24,
                    tint,
                )
            })
            .expect("Skia canvas should wrap the pixel buffer");
        assert!(
            drew,
            "prepared material glyph should render on the Skia path"
        );
        drop(session);
        assert!(
            buffer.data().chunks_exact(4).any(|pixel| pixel[3] != 0),
            "Skia glyph draw should leave non-transparent pixels in the buffer"
        );
    }

    #[test]
    fn glyph_raster_worker_transfers_font_glyph_to_cache() {
        let _guard = glyph_test_lock();
        clear_glyph_cache();
        let font_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../../modules/icon-packs/material-symbols/assets/MaterialSymbolsRounded.ttf",
        );
        let supported = SupportedAxes {
            fill: true,
            weight: true,
            grade: true,
            optical_size: true,
        };
        let axes = GlyphAxes {
            fill: Some(1.0),
            weight: Some(500.0),
            grade: Some(0.0),
            optical_size: Some(24.0),
        };
        let key = glyph_cache_key(&font_path, 0xe8b8, 24, supported, axes);

        assert_eq!(
            schedule_glyph_raster_job(key, &font_path, None, 0xe8b8, 24, axes, supported,),
            Some(true)
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let prepared = loop {
            drain_glyph_raster_jobs();
            if matches!(cache_lookup(key), Some(Some(_))) {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert!(prepared, "worker did not publish the font glyph");
        assert!(poll_glyph_raster_jobs());
        assert!(!glyph_raster_jobs_pending());
        clear_glyph_cache();
    }

    #[test]
    fn cache_store_remembers_last_good_key_per_shape_across_axes_changes() {
        let _guard = glyph_test_lock();
        clear_glyph_cache();

        let font_path = Path::new("/tmp/last-good-glyph-shape.ttf");
        let supported_axes = SupportedAxes {
            fill: true,
            weight: true,
            grade: false,
            optical_size: false,
        };
        let rest_axes = GlyphAxes {
            fill: Some(0.0),
            weight: Some(400.0),
            ..Default::default()
        };
        let hover_axes = GlyphAxes {
            fill: Some(1.0),
            weight: Some(500.0),
            ..Default::default()
        };
        let rest_key = cached_test_key(font_path, 24, supported_axes, rest_axes);
        let hover_key = cached_test_key(font_path, 24, supported_axes, hover_axes);
        assert_eq!(
            GlyphShapeKey::from(rest_key),
            GlyphShapeKey::from(hover_key)
        );

        // No glyph has ever been rasterized for this shape yet.
        assert_eq!(
            last_good_glyph_key_for_shape(GlyphShapeKey::from(rest_key)),
            None
        );

        let glyph = CachedGlyph {
            width: 4,
            height: 4,
            placement_left: 0,
            pixels: Arc::from(vec![255u8; 16]),
        };
        cache_store(rest_key, Some(glyph.clone()));
        assert_eq!(
            last_good_glyph_key_for_shape(GlyphShapeKey::from(hover_key)),
            Some(rest_key),
            "a hover-state miss for the same glyph shape should find the rest variant as a stand-in"
        );

        // Once the hover variant itself rasterizes, it becomes the new
        // stand-in for the shape (most recent wins).
        cache_store(hover_key, Some(glyph));
        assert_eq!(
            last_good_glyph_key_for_shape(GlyphShapeKey::from(rest_key)),
            Some(hover_key)
        );

        // A failed rasterization must not evict the last good stand-in.
        cache_store(hover_key, None);
        assert_eq!(
            last_good_glyph_key_for_shape(GlyphShapeKey::from(rest_key)),
            Some(hover_key)
        );
    }

    #[test]
    fn glyph_cache_key_separates_size_and_axes() {
        let _guard = glyph_test_lock();
        clear_glyph_cache();

        let font_path = Path::new("/tmp/phase30-cached-glyph.ttf");
        let tint = Color {
            r: 32,
            g: 96,
            b: 180,
            a: 255,
        };
        let supported_axes = SupportedAxes {
            fill: true,
            weight: true,
            grade: false,
            optical_size: false,
        };
        let axes = GlyphAxes {
            fill: Some(0.0),
            weight: Some(400.0),
            ..Default::default()
        };
        let base = cached_test_key(font_path, 12, supported_axes, axes);
        let alternate_size_key = cached_test_key(font_path, 14, supported_axes, axes);
        let alternate_axes_key = cached_test_key(
            font_path,
            12,
            supported_axes,
            GlyphAxes {
                fill: Some(1.0),
                weight: Some(400.0),
                ..Default::default()
            },
        );

        assert_ne!(base, alternate_size_key);
        assert_ne!(base, alternate_axes_key);

        let mut buffer = PixelBuffer::new(16, 16);
        assert!(cache_lookup(base).is_none());
        assert!(!draw_font_glyph(
            &mut buffer,
            font_path,
            'a' as u32,
            supported_axes,
            axes,
            1,
            1,
            12,
            12,
            tint,
        ));
        assert!(matches!(cache_lookup(base), Some(None)));
    }

    #[test]
    fn a_colour_transition_reuses_one_glyph_mask() {
        let _guard = glyph_test_lock();
        clear_glyph_cache();
        let font_path = Path::new("/tmp/tinted-glyph-mask.ttf");
        let supported_axes = SupportedAxes::default();
        let axes = GlyphAxes::default();
        cache_store(
            cached_test_key(font_path, 12, supported_axes, axes),
            Some(CachedGlyph {
                width: 12,
                height: 12,
                placement_left: 0,
                pixels: vec![255; 144].into(),
            }),
        );
        for (r, b) in [(200, 0), (120, 80), (0, 200)] {
            let mut buffer = PixelBuffer::new(12, 12);
            let tint = Color { r, g: 0, b, a: 255 };
            assert!(
                draw_font_glyph(
                    &mut buffer,
                    font_path,
                    'a' as u32,
                    supported_axes,
                    axes,
                    0,
                    0,
                    12,
                    12,
                    tint,
                ),
                "a new tint must draw from the cached mask"
            );
            let pixel = buffer.get_pixel(6, 6);
            assert_eq!((pixel.r, pixel.g, pixel.b), (r, 0, b));
        }
        clear_glyph_cache();
    }

    #[test]
    fn a_cold_glyph_is_rasterized_once() {
        let _guard = glyph_test_lock();
        clear_glyph_cache();
        let font_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../../modules/icon-packs/material-symbols/assets/MaterialSymbolsRounded.ttf",
        );
        let supported = SupportedAxes::default();
        let axes = GlyphAxes::default();
        let key = glyph_cache_key(&font_path, 0xe88a, 37, supported, axes);

        let (glyph, drawn) =
            stand_in_or_rasterize(key, &font_path, None, 0xe88a, 37, axes, supported);

        assert!(glyph.is_some());
        assert_eq!(drawn, key);
        assert!(matches!(cache_lookup(key), Some(Some(_))));
        assert!(
            !glyph_raster_queue().lock().unwrap().pending.contains(&key),
            "the worker must not rasterize the glyph again"
        );
        clear_glyph_cache();
    }

    #[test]
    fn glyph_work_budget_rejects_oversized_raster_requests() {
        assert_eq!(glyph_work_bytes(1), Some(1));
        assert!(glyph_work_bytes(MAX_GLYPH_PX).is_some());
        assert!(glyph_work_bytes(MAX_GLYPH_PX + 1).is_none());
    }
}

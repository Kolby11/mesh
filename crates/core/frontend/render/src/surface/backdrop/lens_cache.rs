use super::*;
use mesh_core_elements::lru::ByteLruCache;
use std::cell::RefCell;

const MAX_BYTES: usize = 16 << 20;
const MAX_TILE_BYTES: usize = 6 << 20;
const MAX_TILES: usize = 128;

/// Everything a raster lens pane's pixels depend on. The wallpaper copy's
/// identity covers the source, its blur and its resolution; `phase` is the
/// device translation relative to the tile's integer origin.
#[derive(Clone, PartialEq, Eq, Hash)]
struct TileKey {
    backdrop: u32,
    output: (i32, i32),
    origin: [u32; 2],
    rect: [u32; 4],
    radii: [u32; 4],
    filter: [u32; 7],
    tone: [Option<u32>; 2],
    phase: [u32; 2],
}

thread_local! {
    static TILES: RefCell<ByteLruCache<TileKey, Option<skia_safe::Image>>> =
        RefCell::new(ByteLruCache::new(MAX_TILES, MAX_BYTES));
}

/// What a wallpaper lens pane samples, as `draw_refraction` built it.
pub(super) struct LensSource<'a> {
    pub(super) prepared: &'a skia_safe::Image,
    pub(super) output: (i32, i32),
    pub(super) origin: (f32, f32),
    pub(super) backdrop: &'a Shader,
}

/// Draw a lensed wallpaper pane on a raster canvas from a raster of its
/// shader colours. The wallpaper and the pane's place on it are static
/// between frames, so the lens shader runs once per geometry instead of on
/// every damaged frame; the outline is still rasterized on the canvas, so
/// its coverage matches a direct draw. A geometry is rasterized the second
/// time it is painted, so an animating pane keeps drawing directly. Returns
/// false when the caller must draw the pane itself.
pub(super) fn draw(
    canvas: &Canvas,
    rect: Rect,
    radii: Corners,
    filter: VisualFilter,
    source: LensSource<'_>,
) -> bool {
    // Grain follows device pixels, which a tile at another origin would shift.
    if filter.refract_edge <= 0.0 || filter.grain > 0.0 || gpu_canvas(canvas) {
        return false;
    }
    let matrix = canvas.local_to_device_as_3x3();
    if !matrix.is_translate() {
        return false;
    }
    let translate = (matrix.translate_x(), matrix.translate_y());
    let device = rect.with_offset(translate);
    let (left, top) = (device.left.floor(), device.top.floor());
    let width = device.right.ceil() - left;
    let height = device.bottom.ceil() - top;
    if !(width >= 1.0 && height >= 1.0)
        || width * height * 16.0 > MAX_TILE_BYTES as f32
    {
        return false;
    }
    let phase = (translate.0 - left, translate.1 - top);
    let key = TileKey {
        backdrop: source.prepared.unique_id(),
        output: source.output,
        origin: [source.origin.0.to_bits(), source.origin.1.to_bits()],
        rect: [rect.left, rect.top, rect.right, rect.bottom].map(f32::to_bits),
        radii: [
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]
        .map(f32::to_bits),
        filter: [
            filter.blur_radius,
            filter.refract_depth,
            filter.refract_edge,
            filter.refract_curve,
            filter.dispersion,
            filter.grain,
            filter.reflection,
        ]
        .map(f32::to_bits),
        tone: [filter.saturate, filter.brightness].map(|amount| amount.map(f32::to_bits)),
        phase: [phase.0.to_bits(), phase.1.to_bits()],
    };
    let tile = TILES.with(|tiles| {
        let mut tiles = tiles.borrow_mut();
        match tiles.get(&key) {
            Some(Some(tile)) => return Some(tile.clone()),
            Some(None) => {}
            None => {
                tiles.insert(key, None, 0);
                return None;
            }
        }
        // Premultiplied f32 holds the shader's unrounded output, so blending
        // a texel rounds once, as a direct draw does.
        let info = ImageInfo::new(
            (width as i32, height as i32),
            ColorType::RGBAF32,
            AlphaType::Premul,
            None,
        );
        let mut surface = surfaces::raster(&info, None, None)?;
        let tile_canvas = surface.canvas();
        tile_canvas.translate(phase);
        let mut paint = Paint::default();
        paint.set_blend_mode(skia_safe::BlendMode::Src);
        paint.set_shader(lens_shader(
            tile_canvas,
            rect,
            radii,
            filter,
            source.backdrop.clone(),
        )?);
        tile_canvas.draw_paint(&paint);
        // The same flat interior a direct draw over the whole pane takes.
        if let Some(interior) = flat_lens_interior(tile_canvas, rect, radii, filter) {
            tile_canvas.clip_rect(interior, ClipOp::Intersect, false);
            paint.set_shader(source.backdrop.clone());
            tile_canvas.draw_paint(&paint);
        }
        let tile = surface.image_snapshot();
        tiles.insert(key, Some(tile.clone()), info.compute_min_byte_size());
        Some(tile)
    });
    let Some(tile) = tile else {
        return false;
    };
    // Texel centres land on device pixel centres.
    let Some(colors) = tile.to_shader(
        (TileMode::Clamp, TileMode::Clamp),
        SamplingOptions::new(FilterMode::Nearest, MipmapMode::None),
        &Matrix::translate((left - translate.0, top - translate.1)),
    ) else {
        return false;
    };
    draw_shader(canvas, rect, radii, colors);
    true
}

#[cfg(test)]
pub(super) fn cached_bytes() -> usize {
    TILES.with(|tiles| tiles.borrow().bytes())
}

#[cfg(test)]
pub(super) fn clear() {
    TILES.with(|tiles| tiles.borrow_mut().clear());
}

/// Drop rasters nothing else draws, and the first-sight markers. Returns
/// the bytes released.
pub(super) fn release_unreferenced() -> usize {
    TILES.with(|cache| {
        cache.borrow_mut().retain(|_, image| {
            image
                .as_ref()
                .is_some_and(|image| !crate::surface::icon::image_is_unique(image))
        })
    })
}

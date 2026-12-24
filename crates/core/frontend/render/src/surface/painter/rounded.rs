//! Clip-invariant rasterization of rounded fills, borders and clipping masks.
//!
//! Skia's anti-aliased rounded-rect coverage depends on the clip it is drawn
//! under: a partial repaint whose clip cuts an arc, or even one that only cuts
//! a straight edge far from the arc, produces different edge pixels than a
//! full paint (up to ~56/255). Partial repaints must reproduce full paints, so
//! each shape's coverage is computed once without any clip and cached:
//!
//! - fully covered pixels (body, integer bands, corner interiors) form one
//!   region drawn as a solid fill;
//! - partially covered corner pixels are packed into one A8 atlas drawn with
//!   integer sprite offsets. Full coverage stays out of the atlas: Skia rounds
//!   a tinted A8 blit differently from a solid fill, which would leave a
//!   1/255 seam around every corner;
//! - a straight edge row or column of partial coverage (a fractional border
//!   width or a phased edge) is a solid fill at scaled alpha.
//!
//! Each corner is rasterized from a symmetric shape twice the corner region's
//! size whose four corners all repeat it, so no clip ever cuts its arc. Shapes
//! whose corner regions overlap (pills, small circles) are rasterized whole.
//! A fractional device translation is part of the cached coverage (its
//! phase), so a shape scrolled by whole pixels keeps its pixels. Any other
//! canvas matrix, or an overlapping shape too large to rasterize whole,
//! returns `false` so the caller can draw it directly. Clipping masks retain their
//! complete curved boundaries. Corners exceeding the scratch raster budget
//! integrate coverage only over visible pixels. Axis-aligned clips share raster alpha
//! masks across backends. Oversized panes stretch the straight interior of a
//! compact mask. Coverage is independent of the damage rectangle.

mod large;

use crate::shape_geometry::{normalize_corners, scooped_path};
use std::cell::RefCell;
use std::sync::Arc;

use mesh_core_elements::lru::ByteLruCache;
use mesh_core_elements::style::{Color, CornerShape, CornerShapes, Corners, Edges};
use skia_safe::{
    AlphaType, BlendMode, Canvas, ClipOp, ColorType, Contains, Data, FilterMode, IRect, ImageInfo,
    Matrix, MipmapMode, Paint, PaintStyle, PictureRecorder, RRect, RSXform, Rect, Region,
    SamplingOptions, Shader, TileMode, Vector, images, region::RegionOp, surfaces,
};

use super::geometry::{ClipRect, intersect_clip};

const COVERAGE_CACHE_ENTRIES: usize = 512;
const COVERAGE_CACHE_BYTES: usize = 4 * 1024 * 1024;
const CLIP_CACHE_ENTRIES: usize = 128;
const CLIP_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Larger overlapping-corner shapes (big circles) are drawn directly rather
/// than rasterized whole on every cache miss.
const MAX_WHOLE_SHAPE_PIXELS: i64 = 256 * 256;

thread_local! {
    static COVERAGE: RefCell<ByteLruCache<ShapeKey, ShapeCoverage>> =
        RefCell::new(ByteLruCache::new(COVERAGE_CACHE_ENTRIES, COVERAGE_CACHE_BYTES));
    static GRADIENT_MASKS: RefCell<ByteLruCache<ShapeKey, skia_safe::Image>> =
        RefCell::new(ByteLruCache::new(COVERAGE_CACHE_ENTRIES, COVERAGE_CACHE_BYTES));
    static CLIP_SHADERS: RefCell<ByteLruCache<ClipKey, (Shader, Option<skia_safe::Image>)>> =
        RefCell::new(ByteLruCache::new(CLIP_CACHE_ENTRIES, CLIP_CACHE_BYTES));
    // Runtime evaluation keeps mask composition on Skia's high-precision
    // pipeline; the bitmap fast path rounds differently for narrow spans.
    static MASK_EFFECT: skia_safe::RuntimeEffect = skia_safe::RuntimeEffect::make_for_shader(
        "uniform shader mask; half4 main(float2 p) { return half4(mask.eval(p).a); }", None
    ).expect("valid rounded coverage shader");
    static COMPACT_MASK_EFFECT: skia_safe::RuntimeEffect = skia_safe::RuntimeEffect::make_for_shader(
        "uniform shader mask; uniform float2 seam; uniform float2 removed;
         half4 main(float2 p) { return half4(mask.eval(p - clamp(p - seam, float2(0), removed)).a); }", None
    ).expect("valid compact rounded coverage shader");
}

/// Drop clip masks and gradient masks that no recording or scene still draws.
/// A clip mask is as large as the box it clips, so the sizes a panel passes
/// through while it morphs add up to tens of megabytes. Returns the bytes
/// released.
pub(super) fn release_unreferenced_masks() -> usize {
    use crate::surface::icon::{image_is_unique, shader_is_unique};
    CLIP_SHADERS
        .with(|cache| cache.borrow_mut().retain(|_, (shader, _)| !shader_is_unique(shader)))
        + GRADIENT_MASKS
            .with(|cache| cache.borrow_mut().retain(|_, image| !image_is_unique(image)))
}

/// Small rounded gradients reuse the raster coverage mask. Larger gradients
/// clip the destination analytically without allocating a full-size mask.
pub(super) fn clip_gradient(canvas: &Canvas, rect: ClipRect, radii: Corners) {
    let shape = RoundedShape {
        rect,
        outer: normalize_corners(rect.width as f32, rect.height as f32, radii),
        ring: None,
    };
    let bounds = Rect::from_wh(rect.width as f32, rect.height as f32);
    let pixels = i64::from(rect.width) * i64::from(rect.height);
    let matrix = canvas.local_to_device_as_3x3();
    if pixels <= MAX_WHOLE_SHAPE_PIXELS
        && matrix.is_translate()
        && matrix.translate_x().fract() == 0.0
        && matrix.translate_y().fract() == 0.0
    {
        let mask = GRADIENT_MASKS.with(|cache| {
            let mut cache = cache.borrow_mut();
            let key = shape.key(Phase::ZERO);
            if let Some(image) = cache.get(&key) {
                return Some(image.clone());
            }
            let info = ImageInfo::new(
                (rect.width, rect.height),
                ColorType::Alpha8,
                AlphaType::Premul,
                None,
            );
            let mut surface = surfaces::raster(&info, None, None)?;
            let mut paint = Paint::default();
            paint.set_anti_alias(true);
            draw_shape(surface.canvas(), bounds, shape.outer, None, &paint);
            let image = surface.image_snapshot();
            cache.insert(key, image.clone(), pixels as usize);
            Some(image)
        });
        if let Some(image) = mask
            && let Some(shader) = image.to_shader(
                (TileMode::Decal, TileMode::Decal),
                SamplingOptions::new(FilterMode::Nearest, MipmapMode::None),
                &Matrix::translate((rect.x as f32, rect.y as f32)),
            )
        {
            crate::prepared_scene::retain_image(&image);
            canvas.clip_shader(shader, None);
            return;
        }
    }
    canvas.clip_rrect(
        rrect(
            bounds.with_offset((rect.x as f32, rect.y as f32)),
            shape.outer,
        ),
        None,
        true,
    );
}

struct RasterClipMask {
    bounds: Rect,
    pixels: (i32, i32),
    mapping: [f32; 4],
}

impl RasterClipMask {
    fn for_shape(canvas: &Canvas, shape: &RoundedShape) -> Option<Self> {
        let rect = shape.rect;
        let matrix = canvas.local_to_device_as_3x3();
        let scale = matrix.decompose_scale(None)?;
        let area = f64::from(rect.width) * f64::from(rect.height);
        let budget = (CLIP_CACHE_BYTES / 4) as f64;
        if area <= budget && !matrix.is_scale_translate() {
            return None;
        }
        let compact = area.max(area * f64::from(scale.width) * f64::from(scale.height)) > budget;
        let outer = shape.outer;
        let span = |extent: i32, leading: f32, trailing: f32| {
            if !compact {
                return (extent, 0.0, 0.0);
            }
            let left = leading.ceil() as i32;
            let right = trailing.ceil() as i32;
            // Keep straight pixels on both sides of the seam. Removing whole
            // 8px blocks preserves the edge phase at eighth-step display scales.
            let smallest = left.saturating_add(right).saturating_add(4);
            let removed = extent.saturating_sub(smallest).max(0) / 8 * 8;
            (extent - removed, left as f32 + 2.0, removed as f32)
        };
        let (width, sx, dx) = span(
            rect.width,
            outer.top_left.max(outer.bottom_left),
            outer.top_right.max(outer.bottom_right),
        );
        let (height, sy, dy) = span(
            rect.height,
            outer.top_left.max(outer.top_right),
            outer.bottom_left.max(outer.bottom_right),
        );
        let bounds = Rect::from_wh(width as f32, height as f32);
        let pixels = (
            (bounds.width() * scale.width).ceil() as i32,
            (bounds.height() * scale.height).ceil() as i32,
        );
        if pixels.0 <= 0
            || pixels.1 <= 0
            || i64::from(pixels.0) * i64::from(pixels.1) > CLIP_CACHE_BYTES as i64
        {
            return None;
        }
        Some(Self {
            bounds,
            pixels,
            mapping: [sx, sy, dx, dy],
        })
    }

    fn shader(
        &self,
        draw: impl FnOnce(&Canvas),
    ) -> Option<(Shader, Option<skia_safe::Image>, usize)> {
        let info = ImageInfo::new(self.pixels, ColorType::Alpha8, AlphaType::Premul, None);
        let mut raster = surfaces::raster(&info, None, None)?;
        let scale = (
            self.pixels.0 as f32 / self.bounds.width(),
            self.pixels.1 as f32 / self.bounds.height(),
        );
        raster.canvas().scale(scale);
        draw(raster.canvas());
        let image = raster.image_snapshot();
        let shader = image.to_shader(
            (TileMode::Decal, TileMode::Decal),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
            &Matrix::scale((1.0 / scale.0, 1.0 / scale.1)),
        )?;
        let child = [skia_safe::runtime_effect::ChildPtr::Shader(shader)];
        let shader = if self.mapping[2] == 0.0 && self.mapping[3] == 0.0 {
            MASK_EFFECT.with(|effect| effect.make_shader(Data::new_empty(), &child, None))
        } else {
            let bytes = self.mapping.map(f32::to_ne_bytes);
            COMPACT_MASK_EFFECT.with(|effect| {
                effect.make_shader(Data::new_copy(bytes.as_flattened()), &child, None)
            })
        }?;
        Some((shader, Some(image), info.compute_min_byte_size()))
    }
}

/// Intersect with coverage rasterized independently of the damage clip.
/// Corners that `shapes` marks as scooped curve inward instead of outward.
pub(super) fn clip(canvas: &Canvas, rect: ClipRect, radii: Corners, shapes: CornerShapes) {
    let shape = RoundedShape {
        rect,
        outer: normalize_corners(rect.width as f32, rect.height as f32, radii),
        ring: None,
    };
    let scooped = shapes.scoops(shape.outer);
    let mask = RasterClipMask::for_shape(canvas, &shape);
    let key = ClipKey {
        shape: shape.key(Phase::ZERO),
        shapes: if scooped {
            shapes
        } else {
            CornerShapes::default()
        },
        raster_size: mask.as_ref().map(|mask| mask.pixels),
    };
    let shader = CLIP_SHADERS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(cached) = cache.get(&key) {
            return Some(cached.clone());
        }
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let bounds = mask.as_ref().map_or_else(
            || Rect::from_wh(rect.width as f32, rect.height as f32),
            |mask| mask.bounds,
        );
        let draw = |canvas: &Canvas| {
            let mut paint = solid_paint(Color::WHITE, 1.0);
            paint.set_anti_alias(true);
            if scooped {
                canvas.draw_path(&scooped_path(bounds, shape.outer, shapes), &paint);
            } else {
                draw_shape(canvas, bounds, shape.outer, None, &paint);
            }
        };
        let (shader, image, bytes) = if let Some(mask) = mask {
            mask.shader(draw)?
        } else {
            let mut recorder = PictureRecorder::new();
            draw(recorder.begin_recording(bounds, false));
            let picture = recorder.finish_recording_as_picture(None)?;
            let child = picture.to_shader(
                (TileMode::Decal, TileMode::Decal),
                FilterMode::Nearest,
                None,
                &bounds,
            );
            let shader = MASK_EFFECT.with(|effect| {
                effect.make_shader(
                    Data::new_empty(),
                    &[skia_safe::runtime_effect::ChildPtr::Shader(child)],
                    None,
                )
            })?;
            let bytes = (rect.width as usize)
                .saturating_mul(rect.height as usize)
                .saturating_mul(4)
                .saturating_add(picture.approximate_bytes_used());
            (shader, None, bytes)
        };
        let cached = (shader, image);
        cache.insert(key, cached.clone(), bytes.max(1));
        Some(cached)
    });
    if let Some((shader, image)) = shader {
        if let Some(image) = image {
            crate::prepared_scene::retain_image(&image);
        }
        let matrix = Matrix::translate((rect.x as f32, rect.y as f32));
        canvas.clip_shader(shader.with_local_matrix(&matrix), None);
    } else if scooped {
        let path = scooped_path(
            Rect::from_wh(rect.width as f32, rect.height as f32),
            shape.outer,
            shapes,
        );
        canvas.clip_path(
            &path.make_offset((rect.x as f32, rect.y as f32)),
            None,
            true,
        );
    } else {
        canvas.clip_rrect(
            rrect(
                Rect::from_xywh(
                    rect.x as f32,
                    rect.y as f32,
                    rect.width as f32,
                    rect.height as f32,
                ),
                shape.outer,
            ),
            None,
            true,
        );
    }
}

/// Remove the scooped corners' quarter discs from everything drawn after it,
/// leaving the rest of the canvas, including outside `rect`, unclipped.
/// Outer shadows of a scooped box use this so they do not fill the scoops.
pub(super) fn clip_out_scoops(
    canvas: &Canvas,
    rect: ClipRect,
    radii: Corners,
    shapes: CornerShapes,
) {
    let radii = normalize_corners(rect.width as f32, rect.height as f32, radii);
    let bounds = Rect::from_xywh(
        rect.x as f32,
        rect.y as f32,
        rect.width as f32,
        rect.height as f32,
    );
    let corners = [
        (shapes.top_left, radii.top_left, (bounds.left, bounds.top)),
        (
            shapes.top_right,
            radii.top_right,
            (bounds.right, bounds.top),
        ),
        (
            shapes.bottom_right,
            radii.bottom_right,
            (bounds.right, bounds.bottom),
        ),
        (
            shapes.bottom_left,
            radii.bottom_left,
            (bounds.left, bounds.bottom),
        ),
    ];
    for (shape, radius, (x, y)) in corners {
        if shape == CornerShape::Scoop && radius > 0.0 {
            let disc = Rect::from_ltrb(x - radius, y - radius, x + radius, y + radius);
            canvas.clip_rrect(RRect::new_oval(disc), ClipOp::Difference, true);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ClipKey {
    raster_size: Option<(i32, i32)>,
    shape: ShapeKey,
    shapes: CornerShapes,
}

/// A rounded rectangle at integer local bounds, optionally hollowed into a
/// border ring.
#[derive(Debug, Clone, Copy)]
pub(super) struct RoundedShape {
    pub rect: ClipRect,
    /// Outer radii, already normalized to fit `rect`.
    pub outer: Corners,
    pub ring: Option<Ring>,
}

/// The hollow of a border ring: side widths and inner radii normalized to the
/// inner rectangle. The inner rectangle must be non-empty.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ring {
    pub widths: Edges,
    pub inner: Corners,
}

/// The fractional part of a shape's device origin. Content scrolled to a
/// fractional offset draws every shape at a phase; coverage computed for it
/// is identical at every whole-pixel translation, so pixels shifted in place
/// match a fresh paint. A shape with a phase covers one more device row or
/// column than its size.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Phase {
    x: f32,
    y: f32,
}

impl Phase {
    const ZERO: Self = Self { x: 0.0, y: 0.0 };

    fn extra(self) -> (i32, i32) {
        (i32::from(self.x > 0.0), i32::from(self.y > 0.0))
    }
}

#[derive(Default)]
struct Sprites {
    transforms: smallvec::SmallVec<[RSXform; 4]>,
    sources: smallvec::SmallVec<[Rect; 4]>,
}

impl Sprites {
    fn intersects(&self, clip: Rect) -> bool {
        self.transforms
            .iter()
            .zip(&self.sources)
            .any(|(t, source)| {
                clip.intersects(Rect::from_xywh(t.tx, t.ty, source.width(), source.height()))
            })
    }
}

/// Coverage of one shape relative to its grid origin.
#[derive(Clone)]
struct ShapeCoverage {
    full: Region,
    /// Partially covered pixels of every masked part, stacked vertically.
    atlas: Option<skia_safe::Image>,
    sprites: Arc<Sprites>,
    /// Rows or columns of one partial coverage along straight edges: phased
    /// edges and fractional border widths.
    bands: Arc<[(IRect, f32)]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ShapeKey {
    width: i32,
    height: i32,
    outer: [u32; 4],
    widths: Option<[u32; 4]>,
    inner: [u32; 4],
    phase: [u32; 2],
}

/// Corner order shared by every per-corner array in this module.
const TL: usize = 0;
const TR: usize = 1;
const BR: usize = 2;
const BL: usize = 3;

fn corners_array(corners: Corners) -> [f32; 4] {
    [
        corners.top_left,
        corners.top_right,
        corners.bottom_right,
        corners.bottom_left,
    ]
}

fn bits(values: [f32; 4]) -> [u32; 4] {
    values.map(f32::to_bits)
}

impl RoundedShape {
    fn widths(&self) -> Option<Edges> {
        self.ring.map(|ring| ring.widths)
    }

    /// Horizontal and vertical side widths meeting at `corner`; zero for a
    /// fill.
    fn corner_widths(&self, corner: usize) -> (f32, f32) {
        let Some(widths) = self.widths() else {
            return (0.0, 0.0);
        };
        match corner {
            TL => (widths.left, widths.top),
            TR => (widths.right, widths.top),
            BR => (widths.right, widths.bottom),
            _ => (widths.left, widths.bottom),
        }
    }

    /// The device pixels the shape touches at `phase`.
    fn grid(&self, phase: Phase) -> (i32, i32) {
        let (extra_x, extra_y) = phase.extra();
        (self.rect.width + extra_x, self.rect.height + extra_y)
    }

    /// Size of each corner's region: it covers the arc and, for a ring, the
    /// square where the two sides meet, so the straight parts left over are
    /// plain bands.
    fn corner_regions(&self, phase: Phase) -> [(i32, i32); 4] {
        let outer = corners_array(self.outer);
        let (extra_x, extra_y) = phase.extra();
        std::array::from_fn(|corner| {
            let arc = outer[corner].ceil() as i32;
            let (side_x, side_y) = self.corner_widths(corner);
            (
                arc.max(side_x.ceil() as i32).saturating_add(extra_x),
                arc.max(side_y.ceil() as i32).saturating_add(extra_y),
            )
        })
    }

    /// Origin of `corner`'s region relative to the grid origin.
    fn corner_origin(
        corner: usize,
        (width, height): (i32, i32),
        (grid_width, grid_height): (i32, i32),
    ) -> (i32, i32) {
        let x = match corner {
            TL | BL => 0,
            _ => grid_width - width,
        };
        let y = match corner {
            TL | TR => 0,
            _ => grid_height - height,
        };
        (x, y)
    }

    fn overlapping(regions: &[(i32, i32); 4], (width, height): (i32, i32)) -> bool {
        regions[TL].0 > width - regions[TR].0
            || regions[BL].0 > width - regions[BR].0
            || regions[TL].1 > height - regions[BL].1
            || regions[TR].1 > height - regions[BR].1
    }

    fn key(&self, phase: Phase) -> ShapeKey {
        ShapeKey {
            width: self.rect.width,
            height: self.rect.height,
            outer: bits(corners_array(self.outer)),
            widths: self
                .widths()
                .map(|widths| bits([widths.top, widths.right, widths.bottom, widths.left])),
            inner: bits(self.ring.map_or([0.0; 4], |ring| corners_array(ring.inner))),
            phase: [phase.x.to_bits(), phase.y.to_bits()],
        }
    }
}

#[cfg(feature = "renderer-gpu")]
pub(super) fn draw_gpu_fill(
    canvas: &Canvas,
    shape: &RoundedShape,
    color: Color,
    clip: ClipRect,
) -> bool {
    use skia_safe::canvas::lattice::Lattice;
    let matrix = canvas.local_to_device_as_3x3();
    if !matrix.is_translate()
        || matrix.translate_x().fract() != 0.0
        || matrix.translate_y().fract() != 0.0
    {
        return false;
    }
    let arc = corners_array(shape.outer)
        .into_iter()
        .fold(0.0, f32::max)
        .ceil() as i32;
    if arc > 96 {
        return false;
    }
    // Skia replays a 1×1 lattice cell as a solid pixel, losing the tint
    // of an A8 mask. Keep every cell at least 2×2, with one straight
    // pixel between the stretch band and the antialiased corners.
    let span = 2 * arc + 4;
    let rect = shape.rect;
    let width = span.min(rect.width);
    let height = span.min(rect.height);
    if width < 6 || height < 6 {
        return false;
    }
    let tile = RoundedShape {
        rect: ClipRect::new(0, 0, width, height),
        outer: shape.outer,
        ring: None,
    };
    thread_local! {
        static MASKS: RefCell<ByteLruCache<ShapeKey, skia_safe::Image>> =
            RefCell::new(ByteLruCache::new(COVERAGE_CACHE_ENTRIES, COVERAGE_CACHE_BYTES));
    }
    let Some(mask) = MASKS.with(|cache| {
        let key = tile.key(Phase::ZERO);
        let mut cache = cache.borrow_mut();
        if let Some(image) = cache.get(&key) {
            return Some(image.clone());
        }
        let regions = tile.corner_regions(Phase::ZERO);
        if RoundedShape::overlapping(&regions, (width, height)) {
            return None;
        }
        let info = ImageInfo::new((width, height), ColorType::Alpha8, AlphaType::Premul, None);
        let mut surface = surfaces::raster(&info, None, None)?;
        surface.canvas().clear(skia_safe::Color::WHITE);
        for (corner, &size) in regions.iter().enumerate() {
            if size.0 == 0 {
                continue;
            }
            let (pixels, region) = rasterize_corner(&tile, Phase::ZERO, corner, size)?;
            let stride = 2 * size.0 as usize;
            let start = region.top as usize * stride + region.left as usize;
            let origin = RoundedShape::corner_origin(corner, size, (width, height));
            if !surface.canvas().write_pixels(
                &info.with_dimensions(size),
                &pixels[start..],
                stride,
                origin,
            ) {
                return None;
            }
        }
        let image = surface.image_snapshot();
        cache.insert(key, image.clone(), info.compute_min_byte_size());
        Some(image)
    }) else {
        return false;
    };
    let cuts = |extent: i32| [extent / 2 - 1, extent / 2 + 1];
    let lattice = Lattice {
        x_divs: &cuts(width),
        y_divs: &cuts(height),
        rect_types: None,
        colors: None,
        bounds: None,
    };
    crate::prepared_scene::retain_image(&mask);
    let saved = canvas.save();
    canvas.clip_rect(
        Rect::from_xywh(
            clip.x as f32,
            clip.y as f32,
            clip.width as f32,
            clip.height as f32,
        ),
        None,
        false,
    );
    canvas.draw_image_lattice(
        &mask,
        &lattice,
        Rect::from_xywh(
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
        ),
        FilterMode::Nearest,
        Some(&solid_paint(color, 1.0)),
    );
    canvas.restore_to_count(saved);
    true
}

fn corner_rasters_fit(regions: &[(i32, i32); 4]) -> bool {
    let budget = COVERAGE_CACHE_BYTES as i64;
    let mut atlas_width = 0;
    let mut atlas_height = 0;
    for &(w, h) in regions {
        if w == 0 || h == 0 {
            continue;
        }
        let (w, h) = (i64::from(w), i64::from(h));
        // Each quadrant is cut from a symmetric raster twice as wide and tall.
        if w * h > budget / 4 {
            return false;
        }
        atlas_width = atlas_width.max(w);
        atlas_height += h;
    }
    atlas_width * atlas_height <= budget
}

/// Draw `shape` in `color` under `clip` with clip-invariant pixels. Returns
/// `false`, having drawn nothing, when the shape must be drawn directly.
pub(super) fn draw(canvas: &Canvas, shape: &RoundedShape, color: Color, clip: ClipRect) -> bool {
    let matrix = canvas.local_to_device_as_3x3();
    if !matrix.is_translate() {
        return false;
    }
    let phase = Phase {
        x: matrix.translate_x() - matrix.translate_x().floor(),
        y: matrix.translate_y() - matrix.translate_y().floor(),
    };
    let rect = shape.rect;
    let clipped = intersect_clip(rect, clip);
    if clipped.width <= 0 || clipped.height <= 0 || color.a == 0 {
        return true;
    }
    let extra = phase.extra();
    if rect.width.checked_add(extra.0).is_none() || rect.height.checked_add(extra.1).is_none() {
        large::draw(canvas, shape, color, clipped);
        return true;
    }
    let grid = shape.grid(phase);
    let regions = shape.corner_regions(phase);
    let overlapping = RoundedShape::overlapping(&regions, grid);
    if !corner_rasters_fit(&regions) {
        large::draw(canvas, shape, color, clipped);
        return true;
    }
    if overlapping && i64::from(grid.0) * i64::from(grid.1) > MAX_WHOLE_SHAPE_PIXELS {
        return false;
    }
    let Some(coverage) = coverage(shape, phase, &regions, overlapping) else {
        return false;
    };

    let paint = solid_paint(color, 1.0);
    let save_count = canvas.save();
    // The coverage already holds the phase; draw it on whole device pixels.
    // `floor` makes the subtraction exact, so the translation is integral.
    if phase.x != 0.0 || phase.y != 0.0 || clipped != rect {
        canvas.translate((-phase.x, -phase.y));
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32 + phase.x,
                clipped.y as f32 + phase.y,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
    }
    canvas.translate((rect.x as f32, rect.y as f32));
    let partial = canvas
        .local_clip_bounds()
        .filter(|bounds| !bounds.contains(Rect::from_wh(grid.0 as f32, grid.1 as f32)));
    if let Some(bounds) = partial {
        use skia_safe::RoundOut;
        let area: IRect = bounds.round_out();
        // Full pixels are disjoint from the partial bands and corner atlas.
        // A clip wholly inside a full run needs only a single solid fill.
        if coverage.full.contains_rect(area) {
            canvas.draw_irect(area, &paint);
            canvas.restore_to_count(save_count);
            return true;
        }
    }
    canvas.draw_region(&coverage.full, &paint);
    // Skia builds a raster pipeline even when every sprite misses the clip.
    if let Some(atlas) = &coverage.atlas
        && partial.is_none_or(|clip| coverage.sprites.intersects(clip))
    {
        crate::prepared_scene::retain_image(atlas);
        canvas.draw_atlas(
            atlas,
            &coverage.sprites.transforms,
            &coverage.sprites.sources,
            None,
            BlendMode::Modulate,
            SamplingOptions::new(FilterMode::Nearest, MipmapMode::None),
            None,
            &paint,
        );
    }
    for &(band, band_coverage) in coverage.bands.iter() {
        canvas.draw_irect(band, &solid_paint(color, band_coverage));
    }
    canvas.restore_to_count(save_count);
    true
}

/// Add the straight run `start..end` of the interval `from..to` across it,
/// one row (`horizontal`) or column per device pixel it touches: whole pixels
/// to the full region, partial ones as bands.
fn add_straight(
    builder: &mut CoverageBuilder,
    (start, end): (i32, i32),
    (from, to): (f32, f32),
    horizontal: bool,
) {
    if end <= start || to <= from {
        return;
    }
    let band = |lo, hi| {
        if horizontal {
            IRect::from_ltrb(start, lo, end, hi)
        } else {
            IRect::from_ltrb(lo, start, hi, end)
        }
    };
    let first = from.floor() as i32;
    let last = to.ceil() as i32;
    let full_start = from.ceil() as i32;
    let full_end = to.floor() as i32;
    if first < full_start {
        builder
            .bands
            .push((band(first, full_start), to.min(full_start as f32) - from));
    }
    if full_start < full_end {
        builder.full.push(band(full_start, full_end));
    }
    if full_end >= full_start && full_end < last {
        builder
            .bands
            .push((band(full_end, last), to - full_end as f32));
    }
}

fn solid_paint(color: Color, coverage: f32) -> Paint {
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    paint.set_style(PaintStyle::Fill);
    paint.set_color(crate::surface::buffer::skia_color(color));
    if coverage < 1.0 {
        paint.set_alpha_f(f32::from(color.a) / 255.0 * coverage);
    }
    paint
}

fn coverage(
    shape: &RoundedShape,
    phase: Phase,
    regions: &[(i32, i32); 4],
    overlapping: bool,
) -> Option<ShapeCoverage> {
    let key = shape.key(phase);
    COVERAGE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(coverage) = cache.get(&key) {
            return Some(coverage.clone());
        }
        let (coverage, bytes) = if overlapping {
            rasterize_whole(shape, phase)?
        } else {
            rasterize_parts(shape, phase, regions)?
        };
        cache.insert(key, coverage.clone(), bytes.max(1));
        Some(coverage)
    })
}

/// Collects full-coverage runs into a region and partial pixels into stacked
/// atlas rows.
#[derive(Default)]
struct CoverageBuilder {
    full: Vec<IRect>,
    atlas_rows: Vec<Vec<u8>>,
    atlas_width: i32,
    sprites: Sprites,
    bands: Vec<(IRect, f32)>,
}

impl CoverageBuilder {
    /// Add the `region` of a rasterized `pixels` buffer `stride` wide, placed
    /// at `origin` in the shape.
    fn add(&mut self, pixels: &[u8], stride: i32, region: IRect, origin: (i32, i32)) {
        let mut rows = Vec::with_capacity(region.height() as usize);
        let mut partial = false;
        for row in region.top..region.bottom {
            let start = (row * stride + region.left) as usize;
            let line = &pixels[start..start + region.width() as usize];
            let y = origin.1 + row - region.top;
            let mut run_start = None;
            for (column, &coverage) in line.iter().enumerate() {
                let column = column as i32;
                if coverage == 255 {
                    run_start.get_or_insert(column);
                } else if let Some(run) = run_start.take() {
                    self.full.push(IRect::from_ltrb(
                        origin.0 + run,
                        y,
                        origin.0 + column,
                        y + 1,
                    ));
                }
                partial |= coverage != 0 && coverage != 255;
            }
            if let Some(run) = run_start {
                self.full.push(IRect::from_ltrb(
                    origin.0 + run,
                    y,
                    origin.0 + region.width(),
                    y + 1,
                ));
            }
            rows.push(
                line.iter()
                    .map(|&coverage| if coverage == 255 { 0 } else { coverage })
                    .collect(),
            );
        }
        if !partial {
            return;
        }
        let top = self.atlas_rows.len() as f32;
        self.sprites.sources.push(Rect::from_xywh(
            0.0,
            top,
            region.width() as f32,
            region.height() as f32,
        ));
        self.sprites
            .transforms
            .push(RSXform::new(1.0, 0.0, (origin.0 as f32, origin.1 as f32)));
        self.atlas_width = self.atlas_width.max(region.width());
        self.atlas_rows.extend(rows);
    }

    fn finish(self) -> Option<(ShapeCoverage, usize)> {
        let mut full = Region::new();
        full.set_rects(&self.full);
        let atlas_height = self.atlas_rows.len() as i32;
        let atlas = if self.sprites.sources.is_empty() {
            None
        } else {
            let width = self.atlas_width as usize;
            let mut bytes = vec![0u8; width * atlas_height as usize];
            for (index, row) in self.atlas_rows.iter().enumerate() {
                bytes[index * width..index * width + row.len()].copy_from_slice(row);
            }
            let info = ImageInfo::new(
                (self.atlas_width, atlas_height),
                ColorType::Alpha8,
                AlphaType::Premul,
                None,
            );
            Some(images::raster_from_data(
                &info,
                Data::new_copy(&bytes),
                width,
            )?)
        };
        let bytes = (self.atlas_width * atlas_height) as usize
            + self.full.len() * 16
            + self.bands.len() * 20
            + std::mem::size_of::<Sprites>();
        Some((
            ShapeCoverage {
                full,
                atlas,
                sprites: self.sprites.into(),
                bands: self.bands.into(),
            },
            bytes,
        ))
    }
}

fn rasterize_whole(shape: &RoundedShape, phase: Phase) -> Option<(ShapeCoverage, usize)> {
    let (width, height) = shape.grid(phase);
    let outer_rect = Rect::from_xywh(
        phase.x,
        phase.y,
        shape.rect.width as f32,
        shape.rect.height as f32,
    );
    let pixels = rasterize(width, height, |canvas, paint| {
        draw_shape(canvas, outer_rect, shape.outer, shape.ring, paint);
    })?;
    let mut builder = CoverageBuilder::default();
    builder.add(&pixels, width, IRect::from_wh(width, height), (0, 0));
    builder.finish()
}

fn rasterize_parts(
    shape: &RoundedShape,
    phase: Phase,
    regions: &[(i32, i32); 4],
) -> Option<(ShapeCoverage, usize)> {
    let grid = shape.grid(phase);
    let mut builder = CoverageBuilder::default();
    for (corner, &size) in regions.iter().enumerate() {
        if size.0 <= 0 || size.1 <= 0 {
            continue;
        }
        let (pixels, region) = rasterize_corner(shape, phase, corner, size)?;
        builder.add(
            &pixels,
            size.0 * 2,
            region,
            RoundedShape::corner_origin(corner, size, grid),
        );
    }
    let (width, height) = (shape.rect.width as f32, shape.rect.height as f32);
    let (grid_width, grid_height) = grid;
    let top = (regions[TL].0, grid_width - regions[TR].0);
    let bottom = (regions[BL].0, grid_width - regions[BR].0);
    let left = (regions[TL].1, grid_height - regions[BL].1);
    let right = (regions[TR].1, grid_height - regions[BR].1);
    match shape.widths() {
        None => {
            // Phased outer edges are partial rows and columns; whatever the
            // corners and those leave is fully covered.
            let mut body = Region::from_rect(IRect::from_wh(grid_width, grid_height));
            for (corner, &size) in regions.iter().enumerate() {
                let (x, y) = RoundedShape::corner_origin(corner, size, grid);
                body.op_rect(IRect::from_xywh(x, y, size.0, size.1), RegionOp::Difference);
            }
            if phase.y > 0.0 {
                add_straight(&mut builder, top, (phase.y, 1.0), true);
                add_straight(&mut builder, bottom, (height, phase.y + height), true);
                body.op_rect(IRect::from_xywh(0, 0, grid_width, 1), RegionOp::Difference);
                body.op_rect(
                    IRect::from_xywh(0, grid_height - 1, grid_width, 1),
                    RegionOp::Difference,
                );
            }
            if phase.x > 0.0 {
                add_straight(&mut builder, left, (phase.x, 1.0), false);
                add_straight(&mut builder, right, (width, phase.x + width), false);
                body.op_rect(IRect::from_xywh(0, 0, 1, grid_height), RegionOp::Difference);
                body.op_rect(
                    IRect::from_xywh(grid_width - 1, 0, 1, grid_height),
                    RegionOp::Difference,
                );
            }
            builder.full.extend(skia_safe::region::Iterator::new(&body));
        }
        Some(widths) => {
            let (x, y) = (phase.x, phase.y);
            add_straight(&mut builder, top, (y, y + widths.top), true);
            add_straight(
                &mut builder,
                bottom,
                (y + height - widths.bottom, y + height),
                true,
            );
            add_straight(&mut builder, left, (x, x + widths.left), false);
            add_straight(
                &mut builder,
                right,
                (x + width - widths.right, x + width),
                false,
            );
        }
    }
    builder.finish()
}

/// Rasterize a corner from a symmetric shape about twice the region's size
/// whose four corners all repeat this one, so the quadrant holds exactly this
/// corner's local geometry at `phase`. Returns the pixels and the quadrant.
fn rasterize_corner(
    shape: &RoundedShape,
    phase: Phase,
    corner: usize,
    (width, height): (i32, i32),
) -> Option<(Vec<u8>, IRect)> {
    let (mini_width, mini_height) = (width * 2, height * 2);
    let (extra_x, extra_y) = phase.extra();
    // The shape's far edge sits where the real shape's does relative to its
    // corner region, which ends one pixel past a phased shape.
    let outer_rect = Rect::from_xywh(
        phase.x,
        phase.y,
        (mini_width - extra_x) as f32,
        (mini_height - extra_y) as f32,
    );
    let radius = corners_array(shape.outer)[corner];
    let ring = shape.ring.map(|ring| {
        let (side_x, side_y) = shape.corner_widths(corner);
        Ring {
            widths: Edges {
                top: side_y,
                right: side_x,
                bottom: side_y,
                left: side_x,
            },
            inner: Corners::all(corners_array(ring.inner)[corner]),
        }
    });
    let pixels = rasterize(mini_width, mini_height, |canvas, paint| {
        draw_shape(canvas, outer_rect, Corners::all(radius), ring, paint);
    })?;
    let x = if matches!(corner, TL | BL) { 0 } else { width };
    let y = if matches!(corner, TL | TR) { 0 } else { height };
    Some((pixels, IRect::from_xywh(x, y, width, height)))
}

fn draw_shape(
    canvas: &Canvas,
    outer_rect: Rect,
    outer: Corners,
    ring: Option<Ring>,
    paint: &Paint,
) {
    let outer_rrect = rrect(outer_rect, outer);
    let inner = ring.and_then(|ring| {
        let widths = ring.widths;
        let inner_rect = Rect::from_ltrb(
            outer_rect.left + widths.left,
            outer_rect.top + widths.top,
            outer_rect.right - widths.right,
            outer_rect.bottom - widths.bottom,
        );
        (inner_rect.width() > 0.0 && inner_rect.height() > 0.0)
            .then(|| rrect(inner_rect, ring.inner))
    });
    match inner {
        Some(inner) => canvas.draw_drrect(outer_rrect, inner, paint),
        None => canvas.draw_rrect(outer_rrect, paint),
    };
}

fn rrect(rect: Rect, corners: Corners) -> RRect {
    let radius = |value: f32| Vector::new(value, value);
    RRect::new_rect_radii(
        rect,
        &[
            radius(corners.top_left),
            radius(corners.top_right),
            radius(corners.bottom_right),
            radius(corners.bottom_left),
        ],
    )
}

fn rasterize(width: i32, height: i32, draw: impl FnOnce(&Canvas, &Paint)) -> Option<Vec<u8>> {
    let info = ImageInfo::new((width, height), ColorType::Alpha8, AlphaType::Premul, None);
    let mut surface = surfaces::raster(&info, None, None)?;
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    draw(surface.canvas(), &paint);
    let mut pixels = vec![0u8; (width * height) as usize];
    surface
        .read_pixels(&info, &mut pixels, width as usize, (0, 0))
        .then_some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: i32 = 64;

    #[test]
    fn idle_release_drops_only_clip_masks_no_recording_draws() {
        let clip_box = |canvas: &Canvas, width| {
            clip(
                canvas,
                ClipRect::new(0, 0, width, 100),
                Corners::all(12.0),
                CornerShapes::default(),
            );
        };
        release_unreferenced_masks();
        let mut recorder = PictureRecorder::new();
        clip_box(recorder.begin_recording(Rect::from_wh(200.0, 100.0), false), 200);
        let held = recorder.finish_recording_as_picture(None);
        let mut surface = surfaces::raster_n32_premul((300, 100)).unwrap();
        surface.canvas().save();
        clip_box(surface.canvas(), 300);
        surface.canvas().restore();
        assert_eq!(release_unreferenced_masks(), 300 * 100);
        drop(held);
        drop(recorder);
        assert_eq!(release_unreferenced_masks(), 200 * 100);
    }

    #[test]
    #[ignore = "release-only cost of rasterizing one panel clip mask"]
    fn panel_clip_mask_profile() {
        let mut surface = surfaces::raster_n32_premul((16, 16)).unwrap();
        let mut times = Vec::new();
        for width in 1400..1430 {
            surface.canvas().save();
            let started = std::time::Instant::now();
            clip(
                surface.canvas(),
                ClipRect::new(0, 0, width, 1200),
                Corners::all(40.0),
                CornerShapes::default(),
            );
            times.push(started.elapsed());
            surface.canvas().restore();
        }
        times.sort();
        println!("MESH_PERF panel_clip_mask p50={:?} max={:?}", times[15], times[29]);
    }

    /// Paint `shape` with the canvas translated by `(0, offset)` under
    /// `clip`, returning the RGBA pixels.
    fn paint(shape: &RoundedShape, offset: f32, clip: ClipRect) -> Vec<u8> {
        paint_damage(shape, offset, clip, None)
    }

    fn paint_damage(
        shape: &RoundedShape,
        offset: f32,
        clip: ClipRect,
        damage: Option<IRect>,
    ) -> Vec<u8> {
        let info = ImageInfo::new((SIZE, SIZE), ColorType::RGBA8888, AlphaType::Premul, None);
        let mut surface = surfaces::raster(&info, None, None).unwrap();
        let canvas = surface.canvas();
        if let Some(area) = damage {
            canvas.clip_irect(area, None);
        }
        canvas.translate((0.0, offset));
        assert!(draw(
            canvas,
            shape,
            Color {
                r: 224,
                g: 175,
                b: 104,
                a: 41
            },
            clip,
        ));
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        assert!(surface.read_pixels(&info, &mut pixels, SIZE as usize * 4, (0, 0)));
        pixels
    }

    fn row(pixels: &[u8], y: i32) -> &[u8] {
        let stride = SIZE as usize * 4;
        &pixels[y as usize * stride..(y as usize + 1) * stride]
    }

    fn shapes() -> [RoundedShape; 3] {
        let card = ClipRect {
            x: 4,
            y: 2,
            width: 50,
            height: 30,
        };
        let pill = ClipRect {
            x: 9,
            y: 6,
            width: 43,
            height: 19,
        };
        [
            RoundedShape {
                rect: card,
                outer: Corners::all(8.0),
                ring: None,
            },
            RoundedShape {
                rect: pill,
                outer: Corners::all(9.5),
                ring: None,
            },
            RoundedShape {
                rect: card,
                outer: Corners::all(8.0),
                ring: Some(Ring {
                    widths: Edges::all(1.5),
                    inner: Corners::all(6.5),
                }),
            },
        ]
    }

    #[test]
    fn rounded_damage_matches_full_pixels_across_corners_and_middle() {
        let all = ClipRect::new(0, 0, SIZE, SIZE);
        for shape in shapes() {
            for offset in [0.0, 0.25, 2.5, -0.75] {
                let full = paint(&shape, offset, all);
                for (left, top, width, height) in [
                    (20, 12, 12, 6),
                    (24, 9, 8, 2),
                    (0, 0, 13, 14),
                    (39, 0, 25, 11),
                    (16, 0, 20, 64),
                    (0, 15, 64, 3),
                    (0, 23, 64, 32),
                    (47, 22, 16, 18),
                ] {
                    let damage = IRect::from_xywh(left, top, width, height);
                    let pixels = paint_damage(&shape, offset, all, Some(damage));
                    let mut expected = vec![0; full.len()];
                    for y in top..top + height {
                        let start = ((y * SIZE + left) * 4) as usize;
                        let end = start + width as usize * 4;
                        expected[start..end].copy_from_slice(&full[start..end]);
                    }
                    assert!(pixels == expected, "{shape:?} at {offset} under {damage:?}");
                }
            }
        }
    }

    #[test]
    #[ignore = "release rounded partial repaint comparison"]
    fn rounded_partial_replay_profile() {
        let info = ImageInfo::new((800, 600), ColorType::RGBA8888, AlphaType::Premul, None);
        let mut surface = surfaces::raster(&info, None, None).unwrap();
        let canvas = surface.canvas();
        let color = Color {
            r: 190,
            g: 137,
            b: 92,
            a: 163,
        };
        let rect = ClipRect::new(12, 12, 240, 96);
        let shape = RoundedShape {
            rect,
            outer: Corners::all(16.0),
            ring: None,
        };
        for (label, damage) in [
            ("middle", IRect::from_xywh(44, 24, 140, 18)),
            ("corner", IRect::from_xywh(8, 8, 40, 40)),
            ("full", IRect::from_wh(800, 600)),
        ] {
            let saved = canvas.save();
            canvas.clip_irect(damage, None);
            assert!(draw(canvas, &shape, color, rect));
            for _ in 0..5 {
                let start = std::time::Instant::now();
                for _ in 0..2_000 {
                    assert!(draw(canvas, &shape, color, rect));
                }
                eprintln!(
                    "rounded {label} {:.3}",
                    start.elapsed().as_secs_f64() * 1000.0
                );
            }
            canvas.restore_to_count(saved);
        }
    }

    #[test]
    fn a_wide_fractional_border_uses_one_full_span_and_two_partial_edges() {
        let mut builder = CoverageBuilder::default();
        add_straight(&mut builder, (3, 10), (1.25, 1_000_000.5), false);
        assert_eq!(builder.full, [IRect::new(2, 3, 1_000_000, 10)]);
        assert_eq!(
            builder.bands,
            [
                (IRect::new(1, 3, 2, 10), 0.75),
                (IRect::new(1_000_000, 3, 1_000_001, 10), 0.5)
            ]
        );
        let mut thin = CoverageBuilder::default();
        add_straight(&mut thin, (1, 5), (2.25, 2.5), true);
        assert!(thin.full.is_empty());
        assert_eq!(thin.bands, [(IRect::new(1, 2, 5, 3), 0.25)]);
    }

    #[test]
    #[cfg(feature = "renderer-gpu")]
    fn lattice_replay_keeps_the_tint_of_small_and_stretched_fills() {
        for (width, height) in [(6, 6), (7, 9), (40, 20)] {
            let rect = ClipRect::new(0, 0, width, height);
            let shape = RoundedShape {
                rect,
                outer: Corners::all(2.0),
                ring: None,
            };
            for a in [192, 255] {
                let color = Color {
                    r: 255,
                    g: 128,
                    b: 64,
                    a,
                };
                let render = |lattice| {
                    let mut pixels = crate::PixelBuffer::new(width as u32, height as u32);
                    let fill = if lattice { draw_gpu_fill } else { draw };
                    assert!(pixels.with_skia_canvas(|canvas| {
                        assert!(fill(canvas, &shape, color, rect));
                    }));
                    pixels
                };
                assert_eq!(
                    render(true).data(),
                    render(false).data(),
                    "{rect:?} {color:?}"
                );
            }
        }
    }

    #[test]
    fn phased_shapes_keep_their_pixels_across_whole_pixel_shifts_and_clips() {
        let everything = ClipRect {
            x: -SIZE,
            y: -SIZE,
            width: SIZE * 3,
            height: SIZE * 3,
        };
        for shape in shapes() {
            let near = paint(&shape, 3.5, everything);
            let far = paint(&shape, 7.5, everything);
            for y in 0..SIZE - 4 {
                assert_eq!(row(&near, y), row(&far, y + 4), "row {y} of {shape:?}");
            }
            // A clip cutting through the arc keeps the pixels it leaves.
            let clip = ClipRect {
                x: 0,
                y: shape.rect.y + shape.rect.height - 5,
                width: shape.rect.x + 6,
                height: 4,
            };
            let clipped = paint(&shape, 3.5, clip);
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let index = ((y * SIZE + x) * 4) as usize;
                    let pixel = &clipped[index..index + 4];
                    if pixel != [0, 0, 0, 0] {
                        assert_eq!(pixel, &near[index..index + 4], "({x}, {y}) of {shape:?}");
                    }
                }
            }
        }
    }
}

#[test]
#[cfg(feature = "renderer-gpu")]
#[ignore = "release GPU rounded fill comparison"]
fn gpu_rounded_fill_cost() {
    let mut context = crate::gpu::GpuContext::headless().unwrap();
    let mut target = context.offscreen_target(1280, 720).unwrap();
    let clip = ClipRect::new(0, 0, 1280, 720);
    let color = Color {
        r: 32,
        g: 155,
        b: 200,
        a: 192,
    };
    for trial in 0..5 {
        for tile in [trial % 2 == 0, trial % 2 != 0] {
            let frame = |canvas: &Canvas| {
                canvas.clear(skia_safe::Color::TRANSPARENT);
                for i in 0..256 {
                    let shape = RoundedShape {
                        rect: ClipRect::new(i % 16 * 80 + 2, i / 16 * 45 + 2, 76, 41),
                        outer: Corners::all(13.0),
                        ring: None,
                    };
                    assert!(if tile {
                        draw_gpu_fill(canvas, &shape, color, clip)
                    } else {
                        draw(canvas, &shape, color, clip)
                    });
                }
            };
            frame(target.canvas());
            context.finish();
            let start = std::time::Instant::now();
            for _ in 0..20 {
                frame(target.canvas());
                context.finish();
            }
            eprintln!(
                "{} tile={tile} 20 frames of 256 rounded fills {:?}",
                context.renderer(),
                start.elapsed()
            );
        }
    }
}

#[test]
fn clip_mask_compresses_large_device_allocations_at_fractional_scale() {
    let mut surface = surfaces::raster_n32_premul((32, 32)).unwrap();
    let canvas = surface.canvas();
    canvas.scale((1.5, 1.5));
    let shape = RoundedShape {
        rect: ClipRect::new(0, 0, 2560, 1600),
        outer: Corners::all(40.0),
        ring: None,
    };
    let mask = RasterClipMask::for_shape(canvas, &shape).unwrap();
    assert_eq!(mask.pixels, (132, 132));
    assert_eq!(mask.mapping[2..], [2472.0, 1512.0]);
}

#[test]
#[cfg(feature = "renderer-gpu")]
#[ignore = "release GPU rounded overflow clip comparison"]
fn gpu_rounded_clip_comparison() {
    fn draw(canvas: &Canvas, rect: ClipRect, native: bool, radius: Corners) {
        let saved = canvas.save();
        let bounds = apply_test_clip(canvas, rect, native, radius);
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::from_argb(179, 34, 127, 224));
        canvas.draw_rect(bounds, &paint);
        paint.set_color(skia_safe::Color::from_argb(207, 220, 34, 127));
        canvas.draw_rect(
            Rect::from_ltrb(bounds.left, bounds.top, bounds.right, bounds.center_y()),
            &paint,
        );
        canvas.restore_to_count(saved);
    }
    let mut context = crate::gpu::GpuContext::headless().unwrap();
    let mut target = context.offscreen_target(1280, 720).unwrap();
    for trial in 0..5 {
        for native in [trial % 2 == 0, trial % 2 != 0] {
            let frame = |canvas: &Canvas| {
                canvas.clear(skia_safe::Color::TRANSPARENT);
                for i in 0..256 {
                    draw(
                        canvas,
                        ClipRect::new(i % 16 * 80 + 2, i / 16 * 45 + 2, 76, 41),
                        native,
                        Corners::all(13.0),
                    );
                }
            };
            frame(target.canvas());
            context.finish();
            let start = std::time::Instant::now();
            for _ in 0..20 {
                frame(target.canvas());
                context.finish();
            }
            eprintln!(
                "{} native={native} 20 frames of 256 overflow clips {:?}",
                context.renderer(),
                start.elapsed()
            );
        }
    }
    compare_clip_pixels(&mut context, true);
}

#[cfg(feature = "renderer-gpu")]
#[test]
fn gpu_overflow_clip_matches_raster_across_damage_and_scale() {
    if std::env::var_os("MESH_REQUIRE_GPU").is_some() {
        let mut context = crate::gpu::GpuContext::headless().unwrap();
        compare_clip_pixels(&mut context, false);
    }
}

#[cfg(all(test, feature = "renderer-gpu"))]
fn apply_test_clip(canvas: &Canvas, rect: ClipRect, native: bool, radius: Corners) -> Rect {
    let bounds = Rect::from_xywh(
        rect.x as f32,
        rect.y as f32,
        rect.width as f32,
        rect.height as f32,
    );
    if native {
        canvas.clip_rrect(rrect(bounds, radius), None, true);
    } else {
        clip(canvas, rect, radius, CornerShapes::default());
    }
    bounds
}

#[cfg(all(test, feature = "renderer-gpu"))]
fn compare_clip_pixels(context: &mut crate::gpu::GpuContext, native: bool) {
    let mut small = context.offscreen_target(136, 104).unwrap();
    let region = IRect::from_ltrb(12, 9, 44, 37);
    for scale in [1.0, 1.25, 1.5] {
        let render = |canvas: &Canvas, native, sparse| {
            canvas.clear(skia_safe::Color::TRANSPARENT);
            let saved = canvas.save();
            if sparse {
                canvas.clip_irect(region, None);
            }
            canvas.scale((scale, scale));
            apply_test_clip(
                canvas,
                ClipRect::new(8, 6, 76, 48),
                native,
                Corners {
                    top_left: 19.0,
                    top_right: 4.5,
                    bottom_left: 8.0,
                    bottom_right: 17.25,
                },
            );
            canvas.draw_paint(&solid_paint(Color::WHITE, 1.0));
            canvas.restore_to_count(saved);
        };
        let mut reference = crate::PixelBuffer::new(136, 104);
        crate::PixelCanvasSession::new(&mut reference)
            .with_canvas(|canvas| render(canvas, false, false));
        render(small.canvas(), native, false);
        let full = small.read_back(context).unwrap();
        render(small.canvas(), native, true);
        let sparse = small.read_back(context).unwrap();
        let delta = full
            .data()
            .iter()
            .zip(reference.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        let mut damage_delta = 0;
        for y in region.top..region.bottom {
            let start = (y as usize * 136 + region.left as usize) * 4;
            let end = start + region.width() as usize * 4;
            damage_delta = damage_delta.max(
                full.data()[start..end]
                    .iter()
                    .zip(&sparse.data()[start..end])
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap(),
            );
        }
        if !native {
            assert!(
                delta <= 2 && damage_delta == 0,
                "scale={scale} raster delta={delta} sparse delta={damage_delta}"
            );
        }
        eprintln!(
            "{} native={native} scale={scale} raster delta={delta} sparse delta={damage_delta}",
            context.renderer()
        );
    }
}

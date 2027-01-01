use super::*;
use crate::shape_geometry::{device_transform, normalize_corners, skia_matrix};
use crate::surface::icon;
use mesh_core_elements::style::{
    Color, CornerShapes, Corners, Edges, GradientGeometry, RadialExtent, RadialShape,
};
use mesh_core_elements::{
    AffineClip, AffineClipMask, AffineTransform, BoxShadow, ShapeFillRule, VisualFilter,
};
use skia_safe::{
    BlurStyle, Canvas, Color4f, ImageInfo, MaskFilter, Matrix, PaintStyle, Path as SkiaPath,
    PathBuilder, Point, RRect, Rect, TileMode, Vector, canvas::SaveLayerRec,
    gradient as skia_gradient, image_filters,
};
use smallvec::SmallVec;

use mesh_core_elements::lru::ByteLruCache;
use skia_safe::SamplingOptions;
#[cfg(test)]
use std::cell::Cell;
use std::cell::RefCell;
use std::sync::Arc;

pub(crate) const MAX_EFFECT_BLUR_RADIUS: f32 = 96.0;

/// The one lever that measurably changes blur cost is how many times the
/// kernel runs. Pre-resampling the layer is *not* one: Skia's raster blur
/// already downsamples for wide kernels, so an explicit resample chain only
/// adds passes (~2x slower; see `.planning/log/performance-log.md`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlurQuality {
    /// Each pass runs at `sigma / sqrt(passes)`, so more passes buy a smoother
    /// falloff, not a wider blur. Clamped to `1..=MAX_BLUR_PASSES`.
    pub passes: u8,
    /// Larger radii are dropped with a diagnostic rather than rasterized.
    pub max_radius: f32,
}

/// Beyond three passes the visual difference stops being measurable.
pub const MAX_BLUR_PASSES: u8 = 3;

impl Default for BlurQuality {
    fn default() -> Self {
        Self {
            passes: 1,
            max_radius: MAX_EFFECT_BLUR_RADIUS,
        }
    }
}

impl BlurQuality {
    pub(crate) fn resolved_passes(self) -> u8 {
        self.passes.clamp(1, MAX_BLUR_PASSES)
    }
}

const GRADIENT_SHADER_CACHE_CAPACITY: usize = 64;
const GRADIENT_SHADER_CACHE_MAX_BYTES: usize = 64 * 1024;
const GRADIENT_SHADER_ENTRY_BYTES: usize = 1024;
const MAX_GRADIENT_DIMENSION: i32 = 4096;
const MAX_SKIA_IMAGE_DIMENSION: u32 = 8192;
const EFFECT_RASTER_CACHE_ENTRIES: usize = 128;
const EFFECT_RASTER_CACHE_BYTES: usize = 32 * 1024 * 1024;
type ShadowRasterKey = (
    i32,
    i32,
    [u32; 4],
    u32,
    u32,
    Option<[u32; 3]>,
    Option<(i32, i32, i32, i32, [u32; 4])>,
);
type GradientShaderCacheKey = (u32, u32, Vec<u32>, i32, i32);
type RoundedGradientKey = (GradientShaderCacheKey, [u32; 4]);

fn effect_raster_bytes(width: i32, height: i32) -> Option<usize> {
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    if width > MAX_SKIA_IMAGE_DIMENSION || height > MAX_SKIA_IMAGE_DIMENSION {
        return None;
    }
    let bytes = width as usize * height as usize * 4;
    (bytes <= EFFECT_RASTER_CACHE_BYTES).then_some(bytes)
}

/// Keyed by geometry, every stop and its position, plus dimensions, so a
/// moving same-sized gradient reuses its shader without conflating angles,
/// radial shapes or positions.
fn gradient_shader_cache_key(
    gradient: &mesh_core_elements::style::StyleGradient,
    width: i32,
    height: i32,
) -> GradientShaderCacheKey {
    let mut stops = Vec::with_capacity(gradient.stops.len() * 2);
    for stop in &gradient.stops {
        stops.push(u32::from_be_bytes([
            stop.color.r,
            stop.color.g,
            stop.color.b,
            stop.color.a,
        ]));
        stops.push(stop.position.to_bits());
    }
    match gradient.geometry {
        mesh_core_elements::style::GradientGeometry::Linear { angle_degrees } => {
            stops.push(0);
            stops.push(angle_degrees.to_bits());
        }
        mesh_core_elements::style::GradientGeometry::Radial {
            shape,
            extent,
            center,
        } => {
            stops.push(1);
            stops.push(match shape {
                mesh_core_elements::style::RadialShape::Ellipse => 0_u32,
                mesh_core_elements::style::RadialShape::Circle => 1_u32,
            });
            stops.push(match extent {
                mesh_core_elements::style::RadialExtent::ClosestSide => 0_u32,
                mesh_core_elements::style::RadialExtent::ClosestCorner => 1_u32,
                mesh_core_elements::style::RadialExtent::FarthestSide => 2_u32,
                mesh_core_elements::style::RadialExtent::FarthestCorner => 3_u32,
            });
            stops.push(center.0.to_bits());
            stops.push(center.1.to_bits());
        }
    }
    (0, 0, stops, width, height)
}

/// Build one Skia shader for a `StyleGradient` over `rect`, with the rect's
/// origin as (0, 0).
fn build_gradient_shader(
    gradient: &mesh_core_elements::style::StyleGradient,
    rect: Rect,
) -> Option<skia_safe::Shader> {
    // Skia wants strictly increasing positions. Equal authored positions are
    // the CSS hard band, so nudge them apart by an invisible epsilon; at the
    // far edge the earlier stop is zero-width and is dropped instead.
    const POSITION_EPSILON: f32 = 1e-5;
    let mut colors = Vec::with_capacity(gradient.stops.len());
    let mut positions = Vec::with_capacity(gradient.stops.len());
    for stop in &gradient.stops {
        let mut position = stop.position.clamp(0.0, 1.0);
        while let Some(last) = positions.last().copied() {
            if position > last {
                break;
            }
            let nudged = (last + POSITION_EPSILON).min(1.0);
            if nudged > last {
                position = nudged;
                break;
            }
            // At the far edge the earlier stop is zero-width; keep the later
            // colour so the band boundary stays at 1.
            positions.pop();
            colors.pop();
            position = position.max(last);
        }
        colors.push(Color4f::from(crate::surface::buffer::skia_color(stop.color)));
        positions.push(position);
    }
    if colors.len() < 2 {
        return None;
    }
    let gradient_colors = skia_gradient::Colors::new(
        colors.as_slice(),
        Some(positions.as_slice()),
        TileMode::Clamp,
        None,
    );
    let shader_gradient =
        skia_gradient::Gradient::new(gradient_colors, skia_gradient::Interpolation::default());
    match gradient.geometry {
        GradientGeometry::Linear { angle_degrees } => {
            // CSS angles: 0deg points up, increasing clockwise. The gradient
            // line passes through the box centre; its endpoints touch the box
            // edges, so the line length is |W·sinθ| + |H·cosθ|.
            let theta = angle_degrees.to_radians();
            let (sin, cos) = (theta.sin(), theta.cos());
            let (width, height) = (rect.width(), rect.height());
            let length = (width * sin).abs() + (height * cos).abs();
            let (center_x, center_y) = (width / 2.0, height / 2.0);
            let direction = (sin, -cos);
            skia_gradient::shaders::linear_gradient(
                (
                    Point::new(
                        center_x - direction.0 * length / 2.0,
                        center_y - direction.1 * length / 2.0,
                    ),
                    Point::new(
                        center_x + direction.0 * length / 2.0,
                        center_y + direction.1 * length / 2.0,
                    ),
                ),
                &shader_gradient,
                None,
            )
        }
        GradientGeometry::Radial {
            shape,
            extent,
            center,
        } => {
            RadialProjection::new(shape, extent, center, rect).shader(&shader_gradient)
        }
    }
}

struct RadialProjection {
    shape: RadialShape,
    center_x: f32,
    center_y: f32,
    radius_x: f32,
    radius_y: f32,
}

impl RadialProjection {
    fn new(shape: RadialShape, extent: RadialExtent, center: (f32, f32), rect: Rect) -> Self {
        let (width, height) = (rect.width(), rect.height());
        let center_x = center.0 * width;
        let center_y = center.1 * height;
        // Per-axis side distances from the centre to the box edges.
        let sides = (
            center_x.min(width - center_x),
            center_y.min(height - center_y),
        );
        let farthest_sides = (center_x.max(width - center_x), center_y.max(height - center_y));
        let corner_distances = [
            center_x.hypot(center_y),
            (width - center_x).hypot(center_y),
            center_x.hypot(height - center_y),
            (width - center_x).hypot(height - center_y),
        ];
        let closest_corner = corner_distances.into_iter().fold(f32::INFINITY, f32::min);
        let farthest_corner = corner_distances.into_iter().fold(0.0, f32::max);
        let (radius_x, radius_y) = match (shape, extent) {
            (RadialShape::Circle, RadialExtent::ClosestSide) => {
                let radius = sides.0.min(sides.1);
                (radius, radius)
            }
            (RadialShape::Circle, RadialExtent::FarthestSide) => {
                let radius = farthest_sides.0.max(farthest_sides.1);
                (radius, radius)
            }
            (RadialShape::Circle, RadialExtent::ClosestCorner) => {
                (closest_corner, closest_corner)
            }
            (RadialShape::Circle, RadialExtent::FarthestCorner) => {
                (farthest_corner, farthest_corner)
            }
            // An ellipse through a corner scales both side radii by the
            // factor that puts that corner on the ellipse's edge.
            (RadialShape::Ellipse, RadialExtent::ClosestSide) => sides,
            (RadialShape::Ellipse, RadialExtent::FarthestSide) => farthest_sides,
            (RadialShape::Ellipse, RadialExtent::ClosestCorner)
            | (RadialShape::Ellipse, RadialExtent::FarthestCorner) => {
                let base = if extent == RadialExtent::ClosestCorner {
                    sides
                } else {
                    farthest_sides
                };
                // In the side ellipse's unit coordinates the corner is (1, 1).
                let factor = std::f32::consts::SQRT_2;
                (base.0 * factor, base.1 * factor)
            }
        };
        Self { shape, center_x, center_y, radius_x, radius_y }
    }

    fn shader(&self, shader_gradient: &skia_gradient::Gradient<'_>) -> Option<skia_safe::Shader> {
        let Self { shape, center_x, center_y, radius_x, radius_y } = *self;
        match shape {
            RadialShape::Circle => skia_gradient::shaders::radial_gradient(
                (Point::new(center_x, center_y), radius_x.max(0.0)),
                shader_gradient,
                None,
            ),
            RadialShape::Ellipse => {
                // Skia's radial shader is circular; an ellipse is the same
                // shader scaled per axis around its centre.
                let radius = radius_x.max(radius_y.max(1.0));
                let shader = skia_gradient::shaders::radial_gradient(
                    (Point::new(center_x, center_y), radius),
                    shader_gradient,
                    None,
                )?;
                let scale = Matrix::scale((
                    radius_x.max(0.0) / radius,
                    radius_y.max(0.0) / radius,
                ));
                let local = Matrix::translate((center_x, center_y))
                    * scale
                    * Matrix::translate((-center_x, -center_y));
                Some(shader.with_local_matrix(&local))
            }
        }
    }
}

thread_local! {
    #[cfg(test)]
    static GRADIENT_SHADER_CREATIONS: Cell<usize> = const { Cell::new(0) };
    static ROUNDED_GRADIENT_CACHE: RefCell<ByteLruCache<RoundedGradientKey, skia_safe::Image>> =
        RefCell::new(ByteLruCache::new(EFFECT_RASTER_CACHE_ENTRIES, EFFECT_RASTER_CACHE_BYTES));
    static SHADOW_RASTER_CACHE: RefCell<ByteLruCache<ShadowRasterKey, skia_safe::Image>> =
        RefCell::new(ByteLruCache::new(EFFECT_RASTER_CACHE_ENTRIES, EFFECT_RASTER_CACHE_BYTES));
    // Keyed by every stop and dimensions rather than position, so a moving
    // same-sized gradient reuses its shader instead of churning the cache.
    static GRADIENT_SHADER_CACHE:
        RefCell<ByteLruCache<GradientShaderCacheKey, skia_safe::Shader>> = RefCell::new(
        ByteLruCache::new(
            GRADIENT_SHADER_CACHE_CAPACITY,
            GRADIENT_SHADER_CACHE_MAX_BYTES,
        ),
    );
}

/// Drop cached shadow, rounded-gradient and rounded-clip rasters that no
/// recording or scene still draws. Returns the bytes released.
pub(crate) fn release_unreferenced_effect_rasters() -> usize {
    let unreferenced = |image: &skia_safe::Image| crate::surface::icon::image_is_unique(image);
    ROUNDED_GRADIENT_CACHE.with(|cache| cache.borrow_mut().retain(|_, image| !unreferenced(image)))
        + SHADOW_RASTER_CACHE.with(|cache| cache.borrow_mut().retain(|_, image| !unreferenced(image)))
        + super::rounded::release_unreferenced_masks()
}

#[cfg(test)]
pub(super) fn reset_gradient_shader_cache_for_tests() {
    GRADIENT_SHADER_CACHE.with(|cache| cache.borrow_mut().clear());
    GRADIENT_SHADER_CREATIONS.set(0);
}

#[cfg(test)]
pub(super) fn gradient_shader_creations_for_tests() -> usize {
    GRADIENT_SHADER_CREATIONS.get()
}

#[allow(dead_code)]
pub(crate) trait PaintBackend: Send + Sync {
    fn id(&self) -> &'static str;

    fn capabilities(&self) -> PainterBackendCapabilities;

    /// Execute commands on the session's target, raster or GPU. Several
    /// invocations in one paint pass share the session's canvas.
    fn execute_commands_in_session(
        &self,
        session: &mut PixelCanvasSession<'_>,
        commands: &[PainterCommand],
        diagnostics: &mut Vec<PainterDiagnostic>,
    );

    fn execute_commands(
        &self,
        buffer: &mut PixelBuffer,
        commands: &[PainterCommand],
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) {
        self.execute_commands_in_session(
            &mut PixelCanvasSession::new(buffer),
            commands,
            diagnostics,
        );
    }

    /// Begin painting one node in its cumulative local-to-surface affine
    /// coordinate system. Backends without affine support retain their
    /// existing command behavior; Skia applies the exact matrix and ancestor
    /// overflow clips to the active canvas.
    fn begin_affine_node(
        &self,
        _session: &mut PixelCanvasSession<'_>,
        _transform: AffineTransform,
        _ancestor_clips: &[AffineClip],
        _scale: f32,
        _device_clip: ClipRect,
    ) -> Option<usize> {
        None
    }

    fn end_affine_node(&self, _session: &mut PixelCanvasSession<'_>, _save_count: Option<usize>) {}

    /// The layer stack outlives this call: a filtered subtree opens a layer in
    /// one command buffer and closes it in a later one, so open layers cannot
    /// live in a local of the execute loop the way clips do.
    fn execute_commands_in_session_with_layers(
        &self,
        session: &mut PixelCanvasSession<'_>,
        commands: &[PainterCommand],
        _layers: &mut PainterLayerStack,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) {
        self.execute_commands_in_session(session, commands, diagnostics);
    }

    /// Restore the canvas to its state before the outermost unbalanced push.
    fn close_open_layers(
        &self,
        _session: &mut PixelCanvasSession<'_>,
        layers: &mut PainterLayerStack,
    ) {
        layers.clear();
    }

    fn fill_rect(&self, buffer: &mut PixelBuffer, rect: ClipRect, color: Color, clip: ClipRect) {
        let mut diagnostics = Vec::new();
        self.execute_commands(
            buffer,
            &[PainterCommand::DrawRect {
                rect,
                paint: PainterPaint::fill(color),
                clip,
            }],
            &mut diagnostics,
        );
    }

    fn fill_rounded_rect(
        &self,
        buffer: &mut PixelBuffer,
        rect: ClipRect,
        radius: f32,
        color: Color,
        clip: ClipRect,
    ) {
        let mut diagnostics = Vec::new();
        self.execute_commands(
            buffer,
            &[PainterCommand::DrawRoundedRect {
                rect,
                radii: Corners::all(radius),
                paint: PainterPaint::fill(color),
                clip,
            }],
            &mut diagnostics,
        );
    }

    fn stroke_rounded_rect(
        &self,
        buffer: &mut PixelBuffer,
        rect: ClipRect,
        radius: f32,
        stroke_width: i32,
        color: Color,
        clip: ClipRect,
    ) -> bool {
        let mut diagnostics = Vec::new();
        self.execute_commands(
            buffer,
            &[PainterCommand::DrawRoundedRect {
                rect,
                radii: Corners::all(radius),
                paint: PainterPaint::stroke(color, stroke_width as f32),
                clip,
            }],
            &mut diagnostics,
        );
        diagnostics.is_empty()
    }

    fn draw_box_shadow(
        &self,
        buffer: &mut PixelBuffer,
        rect: ClipRect,
        radius: f32,
        shadow: BoxShadow,
        clip: ClipRect,
    ) {
        let mut diagnostics = Vec::new();
        self.execute_commands(
            buffer,
            &[PainterCommand::DrawShadow {
                rect,
                radii: Corners::all(radius),
                shadow,
                clip,
            }],
            &mut diagnostics,
        );
    }

    fn apply_backdrop_filter(
        &self,
        buffer: &mut PixelBuffer,
        rect: ClipRect,
        radius: f32,
        filter: VisualFilter,
        clip: ClipRect,
    ) {
        let mut diagnostics = Vec::new();
        self.execute_commands(
            buffer,
            &[PainterCommand::ApplyFilter {
                rect,
                radii: Corners::all(radius),
                filter: PainterFilter::Backdrop(filter, None),
                clip,
            }],
            &mut diagnostics,
        );
    }
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub(crate) enum PainterCommand {
    PushClip(PainterClip),
    PushPathClip { path: PainterPath, clip: ClipRect },
    PopClip,
    PushLayer(PainterLayer),
    PopLayer,
    DrawRect {
        rect: ClipRect,
        paint: PainterPaint,
        clip: ClipRect,
    },
    DrawRoundedRect {
        rect: ClipRect,
        radii: Corners,
        paint: PainterPaint,
        clip: ClipRect,
    },
    DrawBorder {
        rect: ClipRect,
        radii: Corners,
        widths: Edges,
        paint: PainterPaint,
        clip: ClipRect,
    },
    DrawPath {
        path: PainterPath,
        paint: PainterPaint,
        clip: ClipRect,
    },
    /// A ring `gap` to `gap + width` away from the path. For a `filled`
    /// path it lies outside the filled region only, like a box outline; an
    /// open or unfilled path is ringed on both sides of its contour.
    DrawPathOutline {
        path: PainterPath,
        color: Color,
        width: f32,
        gap: f32,
        filled: bool,
        clip: ClipRect,
    },
    DrawImage {
        image: PainterImage,
        rect: ClipRect,
        paint: PainterPaint,
        clip: ClipRect,
    },
    DrawLinearGradient {
        gradient: PainterLinearGradient,
        rect: ClipRect,
        radii: Corners,
        clip: ClipRect,
    },
    DrawGradient {
        gradient: mesh_core_elements::style::StyleGradient,
        rect: ClipRect,
        radii: Corners,
        clip: ClipRect,
    },
    /// A background image or gradient sized and repeated within `rect`.
    DrawTiledBackground {
        background: TiledBackground,
        rect: ClipRect,
        radii: Corners,
        clip: ClipRect,
    },
    DrawShadow {
        rect: ClipRect,
        radii: Corners,
        shadow: BoxShadow,
        clip: ClipRect,
    },
    ApplyFilter {
        rect: ClipRect,
        radii: Corners,
        filter: PainterFilter,
        clip: ClipRect,
    },
    /// Paint the shell backdrop source, refracted, into a rounded rect.
    /// `frame` places the surface on its output, in device pixels.
    DrawBackdropRefraction {
        rect: ClipRect,
        radii: Corners,
        filter: VisualFilter,
        frame: crate::surface::backdrop::BackdropFrame,
        local_to_surface: AffineTransform,
        clip: ClipRect,
    },
    /// Paint a refracting element's rim highlight over what is beneath.
    DrawGlassRim {
        rect: ClipRect,
        radii: Corners,
        filter: VisualFilter,
        clip: ClipRect,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PainterClip {
    pub rect: ClipRect,
    pub radii: Corners,
    pub shapes: CornerShapes,
    pub mode: PainterClipMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PainterClipMode {
    /// Keep only the shape.
    Inside,
    /// Keep everything except the shape's scooped corners.
    OutsideScoops,
}

impl PainterClip {
    pub(crate) fn shape(rect: ClipRect, radii: Corners, shapes: CornerShapes) -> Self {
        Self {
            rect,
            radii,
            shapes,
            mode: PainterClipMode::Inside,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PainterLayer {
    pub copy_backdrop: bool,
    pub bounds: ClipRect,
    pub backdrop_root: ClipRect,
    pub opacity: f32,
    pub blend_mode: PainterBlendMode,
    pub filter: PainterFilter,
    pub blur_quality: BlurQuality,
    pub material: Option<super::material::PainterMaterial>,
    pub clip_masks: Option<(Arc<[AffineClip]>, f32)>,
    /// Alpha mask multiplied into the layer's pixels before it composites.
    pub mask: Option<PainterMask>,
}

/// A `mask-image` gradient and/or `scroll-fade` edges over one box. Content
/// outside the box is masked out, as with CSS `mask-clip: border-box`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PainterMask {
    /// Maps the box's local device pixels into the layer's device space.
    pub transform: AffineTransform,
    pub width: f32,
    pub height: f32,
    /// Device pixels per logical pixel, for the gradient's length stops.
    pub scale: f32,
    pub image: Option<Arc<mesh_core_elements::style::MaskImage>>,
    /// Fade lengths at the top, right, bottom and left edges, in device pixels.
    pub fade: [f32; 4],
}

impl PainterLayer {
    /// An unfiltered layer used for opacity/blend isolation.
    pub(crate) fn isolated(bounds: ClipRect, opacity: f32, blend_mode: PainterBlendMode) -> Self {
        Self {
            bounds,
            backdrop_root: bounds,
            copy_backdrop: false,
            opacity,
            blend_mode,
            filter: PainterFilter::None,
            blur_quality: BlurQuality::default(),
            material: None,
            clip_masks: None,
            mask: None,
        }
    }

    /// A layer that blurs everything drawn into it before compositing.
    pub(crate) fn blurred(
        bounds: ClipRect,
        filter: VisualFilter,
        blur_quality: BlurQuality,
    ) -> Self {
        Self {
            bounds,
            backdrop_root: bounds,
            copy_backdrop: false,
            opacity: 1.0,
            blend_mode: PainterBlendMode::SrcOver,
            filter: PainterFilter::Blur(filter),
            blur_quality,
            material: None,
            clip_masks: None,
            mask: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActivePainterLayer {
    /// `None` when the backend declined the push; still recorded so the
    /// matching pop stays balanced.
    save_count: Option<usize>,
    device_backdrop_root: Option<Rect>,
    /// The mask to apply on pop, with the save count just inside the layer,
    /// whose matrix is the one the layer's content was drawn under.
    mask: Option<(usize, PainterMask)>,
}

/// Layers opened by `PushLayer` and not yet closed. Owned by the render engine
/// for a whole paint pass, since a filtered subtree spans many command buffers.
#[derive(Debug, Default)]
pub(crate) struct PainterLayerStack {
    layers: SmallVec<[ActivePainterLayer; 4]>,
}

impl PainterLayerStack {
    pub(crate) fn depth(&self) -> usize {
        self.layers.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    fn push(&mut self, layer: ActivePainterLayer) {
        self.layers.push(layer);
    }

    fn pop(&mut self) -> Option<ActivePainterLayer> {
        self.layers.pop()
    }

    /// Restoring to this count closes every open layer at once.
    fn outermost_save_count(&self) -> Option<usize> {
        self.layers.iter().find_map(|layer| layer.save_count)
    }

    fn clear(&mut self) {
        self.layers.clear();
    }
}

/// Each nesting level is an offscreen allocation plus a blur pass over it, so
/// a runaway nest is a frame-time cliff rather than a visual improvement.
pub(crate) const MAX_BLUR_LAYER_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PainterPaint {
    pub color: Color,
    pub style: PainterPaintStyle,
    pub blend_mode: PainterBlendMode,
    pub border_style: mesh_core_elements::BorderStyle,
}

impl PainterPaint {
    pub(crate) fn fill(color: Color) -> Self {
        Self {
            color,
            style: PainterPaintStyle::Fill,
            blend_mode: PainterBlendMode::SrcOver,
            border_style: mesh_core_elements::BorderStyle::Solid,
        }
    }

    pub(crate) fn stroke(color: Color, width: f32) -> Self {
        Self {
            color,
            style: PainterPaintStyle::Stroke(PainterStroke { width }),
            blend_mode: PainterBlendMode::SrcOver,
            border_style: mesh_core_elements::BorderStyle::Solid,
        }
    }

    pub(crate) fn with_border_style(
        mut self,
        border_style: mesh_core_elements::BorderStyle,
    ) -> Self {
        self.border_style = border_style;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_blend_mode(mut self, blend_mode: PainterBlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }
}

impl PainterBlendMode {
    /// Maps the element-model `mix-blend-mode` to the painter's blend mode.
    pub(crate) fn from_style(blend: mesh_core_elements::BlendMode) -> Self {
        match blend {
            mesh_core_elements::BlendMode::Normal => PainterBlendMode::SrcOver,
            mesh_core_elements::BlendMode::Multiply => PainterBlendMode::Multiply,
            mesh_core_elements::BlendMode::Screen => PainterBlendMode::Screen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PainterPaintStyle {
    Fill,
    Stroke(PainterStroke),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PainterStroke {
    pub width: f32,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct PainterPath {
    pub elements: Vec<PainterPathElement>,
    pub fill_rule: ShapeFillRule,
    pub round_stroke: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub(crate) enum PainterPathElement {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PainterImage {
    pub source: PainterImageSource,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TiledBackgroundSource {
    Image(PainterImage),
    Gradient(mesh_core_elements::style::StyleGradient),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TiledBackground {
    pub source: TiledBackgroundSource,
    pub size: mesh_core_elements::style::BackgroundSize,
    pub repeat: mesh_core_elements::style::BackgroundRepeat,
    /// Device pixels per logical pixel, for `px` sizes and image sizes.
    pub scale: f32,
    pub alpha: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PainterImageSource {
    Path(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PainterLinearGradient {
    pub intermediate: Vec<Color>,
    pub from: Color,
    pub to: Color,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[allow(dead_code)]
pub(crate) enum PainterFilter {
    #[default]
    None,
    Blur(VisualFilter),
    Backdrop(VisualFilter, Option<mesh_core_elements::NodeId>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PainterBlendMode {
    SrcOver,
    Multiply,
    Screen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PainterBackendCapabilities {
    pub backend_id: &'static str,
    pub clips: bool,
    pub layers: bool,
    pub rects: bool,
    pub rounded_rects: bool,
    pub paths: bool,
    pub text: bool,
    pub images: bool,
    pub shadows: bool,
    pub filters: bool,
    /// Whether `ApplyBackdropFilter::InSurface` can read and filter the
    /// already-painted surface buffer.
    pub backdrop_blur: bool,
    pub blend_modes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum UnsupportedPainterFeature {
    ClipStack,
    LayerStack,
    Path,
    Image,
    Gradient,
    Filter,
    BackdropBlur,
    BlendMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PainterDiagnosticSource {
    pub node_id: Option<mesh_core_elements::NodeId>,
    pub property: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PainterDiagnostic {
    pub backend_id: &'static str,
    pub feature: UnsupportedPainterFeature,
    pub message: String,
    pub source: Option<PainterDiagnosticSource>,
}

#[derive(Debug, Default)]
pub(crate) struct SkiaPaintBackend;

impl PaintBackend for SkiaPaintBackend {
    fn id(&self) -> &'static str {
        "skia"
    }

    fn capabilities(&self) -> PainterBackendCapabilities {
        PainterBackendCapabilities {
            backend_id: self.id(),
            clips: true,
            layers: true,
            rects: true,
            rounded_rects: true,
            paths: true,
            text: false,
            images: true,
            shadows: true,
            filters: true,
            backdrop_blur: true,
            blend_modes: true,
        }
    }

    fn begin_affine_node(
        &self,
        session: &mut PixelCanvasSession<'_>,
        transform: AffineTransform,
        ancestor_clips: &[AffineClip],
        scale: f32,
        device_clip: ClipRect,
    ) -> Option<usize> {
        session.with_canvas(|canvas| {
            let save_count = canvas.save();
            canvas.clip_rect(
                Rect::from_xywh(
                    device_clip.x as f32,
                    device_clip.y as f32,
                    device_clip.width.max(0) as f32,
                    device_clip.height.max(0) as f32,
                ),
                None,
                false,
            );
            for clip in ancestor_clips {
                if corners_have_radius(clip.radii) {
                    let matrix = canvas.local_to_device();
                    canvas.concat(&skia_matrix(clip.transform, scale));
                    canvas.scale((1.0 / scale, 1.0 / scale));
                    rounded::clip(
                        canvas,
                        ClipRect {
                            x: (clip.rect.x * scale).round() as i32,
                            y: (clip.rect.y * scale).round() as i32,
                            width: (clip.rect.width * scale).round() as i32,
                            height: (clip.rect.height * scale).round() as i32,
                        },
                        Corners {
                            top_left: clip.radii.top_left * scale,
                            top_right: clip.radii.top_right * scale,
                            bottom_right: clip.radii.bottom_right * scale,
                            bottom_left: clip.radii.bottom_left * scale,
                        },
                        clip.shapes,
                    );
                    canvas.set_matrix(&matrix);
                } else {
                    let path = affine_clip_path(clip, scale);
                    canvas.clip_path(&path, None, true);
                }
                apply_vector_mask(canvas, clip, scale);
            }
            canvas.concat(&skia_matrix(device_transform(transform, scale), 1.0));
            save_count
        })
    }

    fn end_affine_node(&self, session: &mut PixelCanvasSession<'_>, save_count: Option<usize>) {
        if let Some(save_count) = save_count {
            let _ = session.with_canvas(|canvas| {
                canvas.restore_to_count(save_count);
            });
        }
    }

    fn execute_commands_in_session(
        &self,
        session: &mut PixelCanvasSession<'_>,
        commands: &[PainterCommand],
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) {
        let mut layers = PainterLayerStack::default();
        let _ = session.with_canvas_and_blur_cache(|canvas, cache| {
            self.execute_commands_on_canvas(canvas, commands, &mut layers, diagnostics, cache);
            close_open_layers_on_canvas(canvas, &mut layers);
        });
    }

    fn execute_commands_in_session_with_layers(
        &self,
        session: &mut PixelCanvasSession<'_>,
        commands: &[PainterCommand],
        layers: &mut PainterLayerStack,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) {
        let _ = session.with_canvas_and_blur_cache(|canvas, cache| {
            self.execute_commands_on_canvas(canvas, commands, layers, diagnostics, cache);
        });
    }

    fn close_open_layers(
        &self,
        session: &mut PixelCanvasSession<'_>,
        layers: &mut PainterLayerStack,
    ) {
        if layers.is_empty() {
            return;
        }
        let _ = session.with_canvas(|canvas| {
            close_open_layers_on_canvas(canvas, layers);
        });
    }
}

fn close_open_layers_on_canvas(canvas: &Canvas, layers: &mut PainterLayerStack) {
    if let Some(save_count) = layers.outermost_save_count() {
        canvas.restore_to_count(save_count);
    }
    layers.clear();
}

impl SkiaPaintBackend {
    fn execute_commands_on_canvas(
        &self,
        canvas: &Canvas,
        commands: &[PainterCommand],
        layer_stack: &mut PainterLayerStack,
        diagnostics: &mut Vec<PainterDiagnostic>,
        mut cache: Option<&mut crate::surface::blur_cache::BlurCache>,
    ) {
        let mut clip_stack: SmallVec<[ClipRect; 8]> = SmallVec::new();
        let mut clip_saves: SmallVec<[usize; 8]> = SmallVec::new();
        for command in commands {
            match command {
                PainterCommand::PushClip(clip) if clip.mode == PainterClipMode::OutsideScoops => {
                    // The rectangular stack is unchanged; an unbounded entry
                    // keeps it balanced with the PopClip.
                    clip_stack.push(clip_stack.last().copied().unwrap_or(ClipRect {
                        x: -(1 << 28),
                        y: -(1 << 28),
                        width: 1 << 29,
                        height: 1 << 29,
                    }));
                    clip_saves.push(canvas.save());
                    rounded::clip_out_scoops(canvas, clip.rect, clip.radii, clip.shapes);
                }
                PainterCommand::PushClip(clip) => {
                    let effective = clip_stack
                        .last()
                        .copied()
                        .map(|current| intersect_clip(current, clip.rect))
                        .unwrap_or(clip.rect);
                    clip_stack.push(effective);
                    clip_saves.push(canvas.save());
                    if corners_have_radius(clip.radii) {
                        rounded::clip(canvas, clip.rect, clip.radii, clip.shapes);
                    } else {
                        canvas.clip_irect(
                            skia_safe::IRect::from_xywh(
                                effective.x,
                                effective.y,
                                effective.width,
                                effective.height,
                            ),
                            None,
                        );
                    }
                }
                PainterCommand::PushPathClip { path, clip } => {
                    clip_stack.push(effective_clip(*clip, &clip_stack));
                    clip_saves.push(canvas.save());
                    if let Some(path) = skia_path(path) {
                        canvas.clip_path(&path, None, true);
                    }
                }
                PainterCommand::PopClip => {
                    clip_stack.pop();
                    if let Some(save) = clip_saves.pop() {
                        canvas.restore_to_count(save);
                    }
                }
                PainterCommand::PushLayer(layer) => {
                    let blur_radius = match layer.filter {
                        PainterFilter::Blur(filter) => filter.blur_radius,
                        _ => 0.0,
                    };
                    let over_budget = matches!(layer.filter, PainterFilter::Blur(filter)
                    if self.diagnose_blur_over_budget(
                        filter,
                        layer.blur_quality.max_radius,
                        diagnostics,
                    ));
                    let too_deep = blur_radius > 0.0 && layer_stack.depth() >= MAX_BLUR_LAYER_DEPTH;
                    if too_deep {
                        diagnostics.push(PainterDiagnostic {
                            backend_id: self.id(),
                            feature: UnsupportedPainterFeature::Filter,
                            message: format!(
                                "blur layers nested deeper than {MAX_BLUR_LAYER_DEPTH}; \
                                 painting subtree unblurred"
                            ),
                            source: None,
                        });
                    }
                    let layer = if over_budget || too_deep {
                        PainterLayer {
                            filter: PainterFilter::None,
                            ..layer.clone()
                        }
                    } else {
                        layer.clone()
                    };
                    layer_stack.push(self.push_layer_command(
                        canvas,
                        &layer,
                        clip_stack.last().copied(),
                        layer_stack.depth() < MAX_BLUR_LAYER_DEPTH,
                        diagnostics,
                    ));
                }
                PainterCommand::PopLayer => {
                    if let Some(layer) = layer_stack.pop()
                        && let Some(save_count) = layer.save_count
                    {
                        if let Some((inside, mask)) = &layer.mask {
                            canvas.restore_to_count(*inside);
                            apply_layer_mask(canvas, mask);
                        }
                        canvas.restore_to_count(save_count);
                    }
                }
                PainterCommand::DrawRect { rect, paint, clip } => {
                    let paint = *paint;
                    self.draw_rect_command(
                        canvas,
                        *rect,
                        paint,
                        effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawRoundedRect {
                    rect,
                    radii,
                    paint,
                    clip,
                } => {
                    let paint = *paint;
                    self.draw_rounded_rect_command(
                        canvas,
                        *rect,
                        *radii,
                        paint,
                        effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawBorder {
                    rect,
                    radii,
                    widths,
                    paint,
                    clip,
                } => {
                    self.draw_border_command(
                        canvas,
                        *rect,
                        *radii,
                        *widths,
                        *paint,
                        effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawPath { path, paint, clip } => {
                    let paint = *paint;
                    self.draw_path_command(canvas, path, paint, effective_clip(*clip, &clip_stack));
                }
                PainterCommand::DrawPathOutline { path, color, width, gap, filled, clip } => {
                    self.draw_path_outline_command(
                        canvas, path, *color, *width, *gap, *filled, effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawImage {
                    image,
                    rect,
                    paint,
                    clip,
                } => {
                    let paint = *paint;
                    self.draw_image_command(
                        canvas,
                        image,
                        *rect,
                        paint,
                        effective_clip(*clip, &clip_stack),
                        diagnostics,
                    );
                }
                PainterCommand::DrawLinearGradient {
                    gradient,
                    rect,
                    radii,
                    clip,
                } => {
                    self.draw_linear_gradient_command(
                        canvas,
                        gradient.clone(),
                        *rect,
                        *radii,
                        effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawGradient {
                    gradient,
                    rect,
                    radii,
                    clip,
                } => {
                    self.draw_gradient_command(
                        canvas,
                        gradient.clone(),
                        *rect,
                        *radii,
                        effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawTiledBackground {
                    background,
                    rect,
                    radii,
                    clip,
                } => {
                    self.draw_tiled_background_command(
                        canvas,
                        background,
                        *rect,
                        *radii,
                        effective_clip(*clip, &clip_stack),
                        diagnostics,
                    );
                }
                PainterCommand::DrawShadow {
                    rect,
                    radii,
                    shadow,
                    clip,
                } => {
                    if self.diagnose_excessive_blur(
                        VisualFilter::blur(shadow.blur_radius),
                        diagnostics,
                    ) {
                        continue;
                    }
                    self.draw_box_shadow_impl(
                        canvas,
                        *rect,
                        *radii,
                        *shadow,
                        effective_clip(*clip, &clip_stack),
                    );
                }
                PainterCommand::DrawBackdropRefraction {
                    rect,
                    radii,
                    filter,
                    frame,
                    local_to_surface,
                    clip,
                } => {
                    let clip = effective_clip(*clip, &clip_stack);
                    if clip.width <= 0 || clip.height <= 0 {
                        continue;
                    }
                    let save_count = canvas.save();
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
                    crate::surface::backdrop::draw_refraction(
                        canvas,
                        Rect::from_xywh(
                            rect.x as f32,
                            rect.y as f32,
                            rect.width as f32,
                            rect.height as f32,
                        ),
                        *radii,
                        *filter,
                        *frame,
                        *local_to_surface,
                    );
                    canvas.restore_to_count(save_count);
                }
                PainterCommand::DrawGlassRim {
                    rect,
                    radii,
                    filter,
                    clip,
                } => {
                    let clip = effective_clip(*clip, &clip_stack);
                    if clip.width <= 0 || clip.height <= 0 {
                        continue;
                    }
                    let save_count = canvas.save();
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
                    crate::surface::backdrop::draw_rim(
                        canvas,
                        Rect::from_xywh(
                            rect.x as f32,
                            rect.y as f32,
                            rect.width as f32,
                            rect.height as f32,
                        ),
                        *radii,
                        *filter,
                    );
                    canvas.restore_to_count(save_count);
                }
                PainterCommand::ApplyFilter {
                    rect,
                    radii,
                    filter,
                    clip,
                } => match filter {
                    PainterFilter::None => {}
                    // PushLayer/PopLayer around the whole subtree is the only
                    // lowering that blurs descendants, not just the node.
                    PainterFilter::Blur(filter) => {
                        diagnostics.push(PainterDiagnostic {
                            backend_id: self.id(),
                            feature: UnsupportedPainterFeature::Filter,
                            message: format!(
                                "blur filter of radius {} must be lowered into a layer scope",
                                filter.blur_radius
                            ),
                            source: None,
                        });
                    }
                    PainterFilter::Backdrop(filter, owner) => {
                        if self.diagnose_excessive_blur(*filter, diagnostics) {
                            continue;
                        }
                        self.apply_backdrop_filter_impl(
                            canvas,
                            *owner,
                            diagnostics,
                            *rect,
                            *radii,
                            *filter,
                            effective_clip(*clip, &clip_stack),
                            layer_stack
                                .layers
                                .iter()
                                .rev()
                                .find_map(|layer| layer.device_backdrop_root),
                            if layer_stack.is_empty() {
                                cache.as_deref_mut()
                            } else {
                                None
                            },
                        );
                    }
                },
            }
        }
    }

    fn push_layer_command(
        &self,
        canvas: &Canvas,
        layer: &PainterLayer,
        current_clip: Option<ClipRect>,
        material_within_budget: bool,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) -> ActivePainterLayer {
        let bounds = current_clip
            .map(|clip| intersect_clip(layer.bounds, clip))
            .unwrap_or(layer.bounds);
        if bounds.width <= 0 || bounds.height <= 0 {
            return ActivePainterLayer {
                save_count: None,
                device_backdrop_root: None,
                mask: None,
            };
        }

        if layer.opacity <= 0.0
            && layer.blend_mode == PainterBlendMode::SrcOver
            && matches!(layer.filter, PainterFilter::None)
            && layer.material.is_none()
        {
            // Nothing in a fully transparent layer is visible; an empty clip
            // lets Skia reject the subtree without rasterizing an offscreen.
            let save_count = canvas.save();
            canvas.clip_rect(Rect::new_empty(), None, false);
            return ActivePainterLayer {
                save_count: Some(save_count),
                device_backdrop_root: None,
                mask: None,
            };
        }

        let mut paint = skia_safe::Paint::default();
        paint.set_alpha_f(layer.opacity.clamp(0.0, 1.0));
        paint.set_blend_mode(blend_mode_to_skia(layer.blend_mode));

        let blur = match layer.filter {
            PainterFilter::Blur(filter) => blur_image_filter(filter.blur_radius, layer.blur_quality),
            _ => None,
        };
        let bounds = Rect::from_xywh(
            bounds.x as f32,
            bounds.y as f32,
            bounds.width as f32,
            bounds.height as f32,
        );
        let filter = if let Some(material) = &layer.material {
            match material.image_filter(&bounds, blur.clone(), material_within_budget) {
                Ok(filter) => Some(filter),
                Err(message) => {
                    diagnostics.push(PainterDiagnostic {
                        backend_id: self.id(),
                        feature: UnsupportedPainterFeature::Filter,
                        message,
                        source: Some(PainterDiagnosticSource {
                            node_id: Some(material.node_id),
                            property: Some("material".into()),
                        }),
                    });
                    blur
                }
            }
        } else {
            blur
        };
        if let Some(filter) = filter {
            paint.set_image_filter(filter);
        }
        let mask_save = layer.clip_masks.as_ref().map(|(clips, scale)| {
            let save = canvas.save();
            for clip in clips.iter().filter(|clip| clip.mask.is_some()) {
                canvas.clip_path(&affine_clip_path(clip, *scale), None, true);
                apply_vector_mask(canvas, clip, *scale);
            }
            save
        });
        let save_count = if layer.copy_backdrop {
            // The layer holds a complete premultiplied result, including translucent
            // parent pixels. Interpolate it once with the parent on restore.
            let opacity = layer.opacity.clamp(0.0, 1.0);
            paint.set_alpha_f(1.0);
            paint.set_blender(skia_safe::blenders::arithmetic(
                0.0,
                opacity,
                1.0 - opacity,
                0.0,
                true,
            ));
            let save = canvas.save();
            canvas.clip_rect(bounds, None, false);
            canvas.save_layer(
                &SaveLayerRec::default()
                    .bounds(&bounds)
                    .paint(&paint)
                    .flags(skia_safe::canvas::SaveLayerFlags::INIT_WITH_PREVIOUS),
            );
            save
        } else {
            canvas.save_layer(&SaveLayerRec::default().bounds(&bounds).paint(&paint))
        };
        let mask = layer
            .mask
            .clone()
            .map(|mask| (canvas.save_count(), mask));
        ActivePainterLayer {
            mask,
            save_count: Some(mask_save.unwrap_or(save_count)),
            device_backdrop_root: (!layer.copy_backdrop).then(|| {
                canvas
                    .local_to_device_as_3x3()
                    .map_rect(Rect::from_xywh(
                        layer.backdrop_root.x as f32,
                        layer.backdrop_root.y as f32,
                        layer.backdrop_root.width as f32,
                        layer.backdrop_root.height as f32,
                    ))
                    .0
            }),
        }
    }

    fn diagnose_excessive_blur(
        &self,
        filter: VisualFilter,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) -> bool {
        self.diagnose_blur_over_budget(filter, MAX_EFFECT_BLUR_RADIUS, diagnostics)
    }

    /// Reports and rejects a blur wider than the caller's budget. Filtered
    /// layers carry the user's configured cap; shadows and backdrops use the
    /// built-in one.
    fn diagnose_blur_over_budget(
        &self,
        filter: VisualFilter,
        max_radius: f32,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) -> bool {
        if filter.blur_radius <= max_radius {
            return false;
        }
        diagnostics.push(PainterDiagnostic {
            backend_id: self.id(),
            feature: UnsupportedPainterFeature::Filter,
            message: format!(
                "excessive blur radius {} exceeds max {max_radius}",
                filter.blur_radius
            ),
            source: None,
        });
        true
    }

    fn fill_rect_impl(&self, canvas: &Canvas, rect: ClipRect, color: Color, clip: ClipRect) {
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        let rect = Rect::from_xywh(
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
        );
        let mut paint = skia_paint(color, false);
        paint.set_style(PaintStyle::Fill);
        canvas.draw_rect(rect, &paint);
        canvas.restore_to_count(save_count);
    }

    fn fill_rounded_rect_impl(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        color: Color,
        clip: ClipRect,
    ) {
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }

        if !corners_have_radius(radii) {
            self.fill_rect_impl(canvas, rect, color, clip);
            return;
        }

        let shape = rounded::RoundedShape {
            rect,
            outer: normalize_corners(rect.width as f32, rect.height as f32, radii),
            ring: None,
        };
        #[cfg(feature = "renderer-gpu")]
        if (crate::prepared_scene::recording_images() || canvas.recording_context().is_some())
            && rounded::draw_gpu_fill(canvas, &shape, color, clipped)
        {
            return;
        }
        if rounded::draw(canvas, &shape, color, clip) {
            return;
        }

        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        let skia_rect = Rect::from_xywh(
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
        );
        let mut paint = skia_paint(color, true);
        paint.set_style(PaintStyle::Fill);
        canvas.draw_rrect(rrect_from_corners(skia_rect, radii), &paint);
        canvas.restore_to_count(save_count);
    }

    fn stroke_rounded_rect_impl(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        stroke_width: i32,
        color: Color,
        clip: ClipRect,
    ) {
        if stroke_width <= 0 {
            return;
        }

        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }

        if !corners_have_radius(radii) {
            self.stroke_rect_impl(canvas, rect, stroke_width, color, clip);
            return;
        }

        let stroke_width = stroke_width as f32;
        if rect.width as f32 <= stroke_width || rect.height as f32 <= stroke_width {
            return;
        }
        // A centred stroke of the inset rect covers exactly the ring between
        // the outer radii and radii one stroke width smaller.
        if let Some(shape) = ring_shape(rect, radii, Edges::all(stroke_width))
            && rounded::draw(canvas, &shape, color, clip)
        {
            return;
        }
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        let inset = stroke_width * 0.5;
        let stroke_w = (rect.width as f32 - stroke_width).max(0.0);
        let stroke_h = (rect.height as f32 - stroke_width).max(0.0);
        if stroke_w > 0.0 && stroke_h > 0.0 {
            let rect = Rect::from_xywh(
                rect.x as f32 + inset,
                rect.y as f32 + inset,
                stroke_w,
                stroke_h,
            );
            let radii = inset_corners(radii, inset);
            let mut paint = skia_paint(color, true);
            paint.set_style(PaintStyle::Stroke);
            paint.set_stroke_width(stroke_width);
            canvas.draw_rrect(rrect_from_corners(rect, radii), &paint);
        }
        canvas.restore_to_count(save_count);
    }

    fn draw_border_command(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        widths: Edges,
        paint: PainterPaint,
        clip: ClipRect,
    ) {
        self.draw_with_blend(canvas, paint.blend_mode, rect, clip, |_, canvas| {
            let clipped = intersect_clip(rect, clip);
            if clipped.width <= 0 || clipped.height <= 0 || paint.color.a == 0 {
                return;
            }
            if paint.border_style == mesh_core_elements::BorderStyle::None {
                return;
            }
            if ![widths.top, widths.right, widths.bottom, widths.left]
                .into_iter()
                .any(|width| width > 0.0)
            {
                return;
            }

            if matches!(
                paint.border_style,
                mesh_core_elements::BorderStyle::Dashed
                    | mesh_core_elements::BorderStyle::Dotted
            ) {
                let stroke_width = widths
                    .top
                    .max(widths.right)
                    .max(widths.bottom)
                    .max(widths.left)
                    .max(1.0);
                let inset = stroke_width * 0.5;
                let outer = Rect::from_xywh(
                    rect.x as f32 + inset,
                    rect.y as f32 + inset,
                    (rect.width.max(0) as f32 - stroke_width).max(0.0),
                    (rect.height.max(0) as f32 - stroke_width).max(0.0),
                );
                let stroke_radii = normalize_corners(
                    outer.width(),
                    outer.height(),
                    Corners {
                        top_left: (radii.top_left - inset).max(0.0),
                        top_right: (radii.top_right - inset).max(0.0),
                        bottom_right: (radii.bottom_right - inset).max(0.0),
                        bottom_left: (radii.bottom_left - inset).max(0.0),
                    },
                );
                let mut skia_paint = skia_paint(paint.color, true);
                skia_paint.set_style(PaintStyle::Stroke);
                skia_paint.set_stroke_width(stroke_width);
                let intervals = match paint.border_style {
                    mesh_core_elements::BorderStyle::Dashed => {
                        [stroke_width * 3.0, stroke_width * 2.0]
                    }
                    mesh_core_elements::BorderStyle::Dotted => {
                        skia_paint.set_stroke_cap(skia_safe::paint::Cap::Round);
                        [0.01, stroke_width * 2.0]
                    }
                    _ => unreachable!(),
                };
                if let Some(effect) = skia_safe::PathEffect::dash(&intervals, 0.0) {
                    skia_paint.set_path_effect(effect);
                }
                canvas.save();
                canvas.clip_rect(
                    Rect::from_xywh(
                        clipped.x as f32,
                        clipped.y as f32,
                        clipped.width as f32,
                        clipped.height as f32,
                    ),
                    None,
                    false,
                );
                canvas.draw_rrect(rrect_from_corners(outer, stroke_radii), &skia_paint);
                canvas.restore();
                return;
            }

            if let Some(shape) = ring_shape(rect, radii, widths)
                && rounded::draw(canvas, &shape, paint.color, clip)
            {
                return;
            }

            let outer = Rect::from_xywh(
                rect.x as f32,
                rect.y as f32,
                rect.width.max(0) as f32,
                rect.height.max(0) as f32,
            );
            let outer_rrect = rrect_from_corners(outer, radii);
            let inner_width = (outer.width() - widths.left - widths.right).max(0.0);
            let inner_height = (outer.height() - widths.top - widths.bottom).max(0.0);
            let inner = Rect::from_xywh(
                outer.left + widths.left,
                outer.top + widths.top,
                inner_width,
                inner_height,
            );
            let inner_radii = normalize_corners(
                inner.width(),
                inner.height(),
                Corners {
                    top_left: (radii.top_left - widths.top.max(widths.left)).max(0.0),
                    top_right: (radii.top_right - widths.top.max(widths.right)).max(0.0),
                    bottom_right: (radii.bottom_right - widths.bottom.max(widths.right)).max(0.0),
                    bottom_left: (radii.bottom_left - widths.bottom.max(widths.left)).max(0.0),
                },
            );
            let mut skia_paint = skia_paint(paint.color, true);
            skia_paint.set_style(PaintStyle::Fill);
            canvas.save();
            canvas.clip_rect(
                Rect::from_xywh(
                    clipped.x as f32,
                    clipped.y as f32,
                    clipped.width as f32,
                    clipped.height as f32,
                ),
                None,
                false,
            );
            if inner_width <= 0.0 || inner_height <= 0.0 {
                canvas.draw_rrect(outer_rrect, &skia_paint);
            } else {
                canvas.draw_drrect(
                    outer_rrect,
                    rrect_from_corners(inner, inner_radii),
                    &skia_paint,
                );
            }
            canvas.restore();
        });
    }

    fn cached_shadow_image(
        &self,
        border_rect: ClipRect,
        radii: Corners,
        shadow: BoxShadow,
        shadow_rect: ClipRect,
        blur_pad: i32,
    ) -> Option<skia_safe::Image> {
        let shadow_radii = if shadow.inset {
            radii
        } else {
            add_corner_radius(radii, shadow.spread_radius)
        };
        let outer_cutout = (!shadow.inset).then_some((
            border_rect.x - shadow_rect.x,
            border_rect.y - shadow_rect.y,
            border_rect.width,
            border_rect.height,
            [
                radii.top_left.to_bits(),
                radii.top_right.to_bits(),
                radii.bottom_right.to_bits(),
                radii.bottom_left.to_bits(),
            ],
        ));
        let key = (
            shadow_rect.width,
            shadow_rect.height,
            [
                shadow_radii.top_left.to_bits(),
                shadow_radii.top_right.to_bits(),
                shadow_radii.bottom_right.to_bits(),
                shadow_radii.bottom_left.to_bits(),
            ],
            shadow.blur_radius.to_bits(),
            u32::from_be_bytes([
                shadow.color.r,
                shadow.color.g,
                shadow.color.b,
                shadow.color.a,
            ]),
            shadow.inset.then_some([
                shadow.offset_x.to_bits(),
                shadow.offset_y.to_bits(),
                shadow.spread_radius.to_bits(),
            ]),
            outer_cutout,
        );
        SHADOW_RASTER_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(image) = cache.get(&key) {
                return Some(image.clone());
            }
            let padding = blur_pad.checked_mul(2)?;
            let width = shadow_rect.width.checked_add(padding)?;
            let height = shadow_rect.height.checked_add(padding)?;
            let bytes = effect_raster_bytes(width, height)?;
            let info = ImageInfo::new(
                (width, height),
                skia_safe::ColorType::RGBA8888,
                skia_safe::AlphaType::Premul,
                None,
            );
            let mut surface = skia_safe::surfaces::raster(&info, None, None)?;
            let mut paint = skia_paint(shadow.color, true);
            if shadow.blur_radius > 0.0 {
                paint.set_mask_filter(MaskFilter::blur(
                    BlurStyle::Normal,
                    blur_radius_to_sigma(shadow.blur_radius),
                    Some(false),
                ));
            }
            let rect = Rect::from_xywh(
                blur_pad as f32,
                blur_pad as f32,
                shadow_rect.width as f32,
                shadow_rect.height as f32,
            );
            if shadow.inset {
                draw_inset_mask(surface.canvas(), rect, shadow_radii, shadow, &paint);
            } else {
                surface
                    .canvas()
                    .draw_rrect(rrect_from_corners(rect, shadow_radii), &paint);
                if border_rect.width > 0 && border_rect.height > 0 {
                    let punch_rect = Rect::from_xywh(
                        (blur_pad + border_rect.x - shadow_rect.x) as f32,
                        (blur_pad + border_rect.y - shadow_rect.y) as f32,
                        border_rect.width as f32,
                        border_rect.height as f32,
                    );
                    let mut clear_paint = skia_safe::Paint::default();
                    clear_paint.set_blend_mode(skia_safe::BlendMode::Clear);
                    clear_paint.set_anti_alias(true);
                    if corners_have_radius(radii) {
                        surface
                            .canvas()
                            .draw_rrect(rrect_from_corners(punch_rect, radii), &clear_paint);
                    } else {
                        surface.canvas().draw_rect(punch_rect, &clear_paint);
                    }
                }
            }
            let image = surface.image_snapshot();
            cache.insert(key, image.clone(), bytes);
            Some(image)
        })
    }

    fn draw_box_shadow_impl(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        shadow: BoxShadow,
        clip: ClipRect,
    ) {
        if shadow.is_none() {
            return;
        }
        let shadow_rect = if shadow.inset {
            rect
        } else {
            ClipRect {
                x: (rect.x as f32 + shadow.offset_x - shadow.spread_radius).round() as i32,
                y: (rect.y as f32 + shadow.offset_y - shadow.spread_radius).round() as i32,
                width: (rect.width as f32 + shadow.spread_radius * 2.0)
                    .round()
                    .max(0.0) as i32,
                height: (rect.height as f32 + shadow.spread_radius * 2.0)
                    .round()
                    .max(0.0) as i32,
            }
        };
        let blur_pad = if shadow.inset {
            0
        } else {
            (shadow.blur_radius * 3.0).ceil() as i32
        };
        let clipped = shadow_rect.outset_intersect(blur_pad, clip);
        if clipped.width <= 0
            || clipped.height <= 0
            || shadow_rect.width <= 0
            || shadow_rect.height <= 0
        {
            return;
        }

        if !shadow.inset && shadow.blur_radius <= 0.0 && !corners_have_radius(radii) {
            let save_count = canvas.save();
            canvas.clip_rect(
                Rect::from_xywh(
                    clipped.x as f32,
                    clipped.y as f32,
                    clipped.width as f32,
                    clipped.height as f32,
                ),
                None,
                false,
            );
            let rect = Rect::from_xywh(
                shadow_rect.x as f32,
                shadow_rect.y as f32,
                shadow_rect.width as f32,
                shadow_rect.height as f32,
            );
            let mut paint = skia_paint(shadow.color, false);
            paint.set_style(PaintStyle::Fill);
            canvas.draw_rect(rect, &paint);
            canvas.restore_to_count(save_count);
            return;
        }

        // GPU scenes blur the shape natively. The image cache exists for CPU
        // raster, where a mask blur per paint would dominate the frame.
        let native = crate::prepared_scene::recording_images();
        // Direct GPU paints must use the same inset clip and mask coverage
        // as recorded scenes, especially around the padding box's corners.
        #[cfg(feature = "renderer-gpu")]
        let native = native || (shadow.inset && canvas.recording_context().is_some());
        let image = if native {
            None
        } else {
            self.cached_shadow_image(rect, radii, shadow, shadow_rect, blur_pad)
        };
        if let Some(image) = image {
            crate::prepared_scene::retain_image(&image);
            let save_count = canvas.save();
            canvas.clip_irect(
                skia_safe::IRect::from_xywh(clipped.x, clipped.y, clipped.width, clipped.height),
                None,
            );
            canvas.draw_image(
                image,
                (
                    shadow_rect.x as f32 - blur_pad as f32,
                    shadow_rect.y as f32 - blur_pad as f32,
                ),
                None,
            );
            canvas.restore_to_count(save_count);
            return;
        }

        let skia_clip = (clipped.x, clipped.y, clipped.width, clipped.height);
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                skia_clip.0 as f32,
                skia_clip.1 as f32,
                skia_clip.2 as f32,
                skia_clip.3 as f32,
            ),
            None,
            false,
        );
        let shadow_rect_f = Rect::from_xywh(
            shadow_rect.x as f32,
            shadow_rect.y as f32,
            shadow_rect.width as f32,
            shadow_rect.height as f32,
        );
        let mut paint = skia_paint(shadow.color, true);
        paint.set_style(PaintStyle::Fill);
        if shadow.blur_radius > 0.0 {
            paint.set_mask_filter(MaskFilter::blur(
                BlurStyle::Normal,
                blur_radius_to_sigma(shadow.blur_radius),
                Some(false),
            ));
        }
        if shadow.inset {
            draw_inset_mask(canvas, shadow_rect_f, radii, shadow, &paint);
        } else if !native
            && let Some(pad_2) = blur_pad.checked_mul(2)
            && let (Some(w), Some(h)) = (
                clipped.width.checked_add(pad_2),
                clipped.height.checked_add(pad_2),
            )
            && effect_raster_bytes(w, h).is_some()
            && let Some(mut offscreen) = skia_safe::surfaces::raster(
                &ImageInfo::new(
                    (w, h),
                    skia_safe::ColorType::RGBA8888,
                    skia_safe::AlphaType::Premul,
                    None,
                ),
                None,
                None,
            )
        {
            let off_canvas = offscreen.canvas();
            off_canvas.translate((
                (blur_pad - clipped.x) as f32,
                (blur_pad - clipped.y) as f32,
            ));
            let shadow_radii = add_corner_radius(radii, shadow.spread_radius);
            if corners_have_radius(shadow_radii) {
                off_canvas.draw_rrect(rrect_from_corners(shadow_rect_f, shadow_radii), &paint);
            } else {
                off_canvas.draw_rect(shadow_rect_f, &paint);
            }
            if rect.width > 0 && rect.height > 0 {
                let border_f = Rect::from_xywh(
                    rect.x as f32,
                    rect.y as f32,
                    rect.width as f32,
                    rect.height as f32,
                );
                let mut clear_paint = skia_safe::Paint::default();
                clear_paint.set_blend_mode(skia_safe::BlendMode::Clear);
                clear_paint.set_anti_alias(true);
                if corners_have_radius(radii) {
                    off_canvas.draw_rrect(rrect_from_corners(border_f, radii), &clear_paint);
                } else {
                    off_canvas.draw_rect(border_f, &clear_paint);
                }
            }
            let image = offscreen.image_snapshot();
            canvas.draw_image(
                image,
                (
                    (clipped.x - blur_pad) as f32,
                    (clipped.y - blur_pad) as f32,
                ),
                None,
            );
        } else {
            let shadow_radii = add_corner_radius(radii, shadow.spread_radius);
            if corners_have_radius(shadow_radii) {
                canvas.draw_rrect(rrect_from_corners(shadow_rect_f, shadow_radii), &paint);
            } else {
                canvas.draw_rect(shadow_rect_f, &paint);
            }
        }
        canvas.restore_to_count(save_count);
    }

    fn apply_backdrop_filter_impl(
        &self,
        canvas: &Canvas,
        owner: Option<mesh_core_elements::NodeId>,
        diagnostics: &mut Vec<PainterDiagnostic>,
        rect: ClipRect,
        radii: Corners,
        filter: VisualFilter,
        clip: ClipRect,
        device_backdrop_root: Option<Rect>,
        cache: Option<&mut crate::surface::blur_cache::BlurCache>,
    ) {
        if filter.is_none() {
            return;
        }
        let blur_pad = (filter.blur_radius * 3.0 + filter.refraction_reach()).ceil() as i32;
        let clipped = rect.outset_intersect(blur_pad, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let root_input = device_backdrop_root.and_then(|bounds| {
            let inverse = canvas.local_to_device_as_3x3().invert()?;
            image_filters::crop(inverse.map_rect(bounds).0, TileMode::Clamp, None)
        });
        let blurred = if filter.blur_radius > 0.0 {
            let sigma = blur_radius_to_sigma(filter.blur_radius);
            image_filters::blur((sigma, sigma), Some(TileMode::Clamp), root_input, None)
        } else {
            root_input
        };
        // The lens and its raster path read this input, so both show the
        // declared tone.
        let blurred = match filter.declared_tone() {
            Some((saturation, gain)) => image_filters::color_filter(
                crate::surface::backdrop::tone_matrix(saturation, gain),
                blurred,
                None,
            ),
            None => blurred,
        };
        let bounds = Rect::from_xywh(
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
        );
        let lens = if filter.refraction_reach() > 0.0 {
            let lens =
                crate::surface::backdrop::live_lens_filter(bounds, radii, filter, blurred.clone());
            if lens.is_none() {
                diagnostics.push(PainterDiagnostic {
                    backend_id: self.id(),
                    feature: UnsupportedPainterFeature::BackdropBlur,
                    message: "unable to prepare the live glass displacement filter; using ordinary backdrop blur".into(),
                    source: owner.map(|id| PainterDiagnosticSource { node_id: Some(id), property: Some("backdrop-filter".into()) }),
                });
            }
            lens
        } else {
            None
        };
        let Some(backdrop) = lens.as_ref().or(blurred.as_ref()) else {
            return;
        };
        let raster = cache.is_some() && device_backdrop_root.is_none() && lens.is_some();
        let paint = || {
            let direct = if raster {
                crate::surface::backdrop::raster_lens(
                    canvas,
                    bounds,
                    radii,
                    filter,
                    backdrop,
                    blurred.as_ref(),
                )
            } else {
                None
            };
            Self::paint_backdrop(canvas, rect, radii, clipped, backdrop, direct);
        };
        if let Some(cache) = cache
            && intersect_clip(clipped, rect) == rect
        {
            let pane = skia_safe::IRect::from_xywh(rect.x, rect.y, rect.width, rect.height);
            cache.paint(canvas, pane, owner, radii, filter, backdrop, || {
                diagnostics.push(PainterDiagnostic {
                    backend_id: self.id(),
                    feature: UnsupportedPainterFeature::BackdropBlur,
                    message: format!("{}×{} software backdrop blur could not reuse its cached pixels for 16 consecutive paints", rect.width, rect.height),
                    source: owner.map(|id| PainterDiagnosticSource {
                        node_id: Some(id),
                        property: Some("backdrop-filter".into()),
                    }),
                });
            }, paint);
        } else {
            paint();
        }
    }

    fn paint_backdrop(
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        clipped: ClipRect,
        backdrop: &skia_safe::ImageFilter,
        direct: Option<crate::surface::backdrop::RasterLens>,
    ) {
        let save_count = canvas.save();
        // The backdrop save_layer snapshots and redraws the canvas clip.
        // Its bounds hint alone cannot confine a sparse repaint.
        let bounds = Rect::from_xywh(
            clipped.x as f32,
            clipped.y as f32,
            clipped.width as f32,
            clipped.height as f32,
        );
        canvas.clip_rect(bounds, None, false);
        let (radii, shapes) = crate::surface::backdrop::glass_outline(radii);
        if corners_have_radius(radii) {
            rounded::clip(canvas, rect, radii, shapes);
        } else {
            canvas.clip_rect(
                Rect::from_xywh(
                    rect.x as f32,
                    rect.y as f32,
                    rect.width as f32,
                    rect.height as f32,
                ),
                None,
                false,
            );
        }
        // SrcOver would composite a translucent backdrop over itself.
        let mut replacement = skia_safe::Paint::default();
        replacement.set_blend_mode(skia_safe::BlendMode::Src);
        if let Some(lens) = direct {
            lens.draw(canvas, &mut replacement);
            canvas.restore_to_count(save_count);
            return;
        }
        let rec = SaveLayerRec::default()
            .bounds(&bounds)
            .paint(&replacement)
            .backdrop(backdrop)
            .backdrop_tile_mode(TileMode::Clamp);
        let layer_count = canvas.save_layer(&rec);
        canvas.restore_to_count(layer_count);
        canvas.restore_to_count(save_count);
    }

    /// Runs `draw` directly for the default `SrcOver` mode, or inside an
    /// isolated `save_layer` whose compositing blend mode is `blend` otherwise.
    /// A `save_layer` draws `draw` into an offscreen and composites the result
    /// onto the backdrop with the requested blend mode (the correct semantics
    /// for `mix-blend-mode`), so callers don't have to thread the mode through
    /// every fill/stroke primitive.
    fn draw_with_blend<F: FnOnce(&Self, &Canvas)>(
        &self,
        canvas: &Canvas,
        blend: PainterBlendMode,
        bounds: ClipRect,
        clip: ClipRect,
        draw: F,
    ) {
        if blend == PainterBlendMode::SrcOver {
            draw(self, canvas);
            return;
        }
        let region = intersect_clip(bounds, clip);
        if region.width <= 0 || region.height <= 0 {
            return;
        }
        let mut paint = skia_safe::Paint::default();
        paint.set_blend_mode(blend_mode_to_skia(blend));
        let rect = Rect::from_xywh(
            region.x as f32,
            region.y as f32,
            region.width as f32,
            region.height as f32,
        );
        let save_count = canvas.save_layer(&SaveLayerRec::default().bounds(&rect).paint(&paint));
        draw(self, canvas);
        canvas.restore_to_count(save_count);
    }

    fn draw_rect_command(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        paint: PainterPaint,
        clip: ClipRect,
    ) {
        self.draw_with_blend(
            canvas,
            paint.blend_mode,
            rect,
            clip,
            |this, canvas| match paint.style {
                PainterPaintStyle::Fill => {
                    this.fill_shape(canvas, rect, Corners::zero(), paint.color, clip)
                }
                PainterPaintStyle::Stroke(stroke) => {
                    this.stroke_rect_impl(
                        canvas,
                        rect,
                        stroke.width.round() as i32,
                        paint.color,
                        clip,
                    );
                }
            },
        );
    }

    fn draw_rounded_rect_command(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        paint: PainterPaint,
        clip: ClipRect,
    ) {
        self.draw_with_blend(
            canvas,
            paint.blend_mode,
            rect,
            clip,
            |this, canvas| match paint.style {
                PainterPaintStyle::Fill => this.fill_shape(canvas, rect, radii, paint.color, clip),
                PainterPaintStyle::Stroke(stroke) => {
                    this.stroke_rounded_rect_impl(
                        canvas,
                        rect,
                        radii,
                        stroke.width.round() as i32,
                        paint.color,
                        clip,
                    );
                }
            },
        );
    }

    fn draw_path_command(
        &self,
        canvas: &Canvas,
        path: &PainterPath,
        paint: PainterPaint,
        clip: ClipRect,
    ) {
        let round_stroke = path.round_stroke;
        let Some(path) = skia_path(path) else {
            return;
        };
        if clip.width <= 0 || clip.height <= 0 {
            return;
        }
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clip.x as f32,
                clip.y as f32,
                clip.width as f32,
                clip.height as f32,
            ),
            None,
            true,
        );
        let mut skia_paint = skia_paint(paint.color, true);
        skia_paint.set_blend_mode(blend_mode_to_skia(paint.blend_mode));
        match paint.style {
            PainterPaintStyle::Fill => {
                skia_paint.set_style(PaintStyle::Fill);
            }
            PainterPaintStyle::Stroke(stroke) => {
                skia_paint.set_style(PaintStyle::Stroke);
                skia_paint.set_stroke_width(stroke.width.max(0.0));
                if round_stroke {
                    skia_paint
                        .set_stroke_cap(skia_safe::paint::Cap::Round)
                        .set_stroke_join(skia_safe::paint::Join::Round);
                }
            }
        }
        canvas.draw_path(&path, &skia_paint);
        canvas.restore_to_count(save_count);
    }

    fn draw_path_outline_command(
        &self,
        canvas: &Canvas,
        path: &PainterPath,
        color: Color,
        width: f32,
        gap: f32,
        filled: bool,
        clip: ClipRect,
    ) {
        let Some(path) = skia_path(path) else {
            return;
        };
        if width <= 0.0 || clip.width <= 0 || clip.height <= 0 {
            return;
        }
        let save_count = canvas.save();
        canvas.clip_irect(
            skia_safe::IRect::from_xywh(clip.x, clip.y, clip.width, clip.height),
            None,
        );
        // The ring is a stroke centred on the contour, so half of it falls
        // inside the shape; a filled shape keeps only the outer half.
        if filled {
            canvas.clip_path(&path, skia_safe::ClipOp::Difference, true);
        }
        let mut paint = skia_paint(color, true);
        paint
            .set_style(PaintStyle::Stroke)
            .set_stroke_width(2.0 * gap)
            .set_stroke_cap(skia_safe::paint::Cap::Round)
            .set_stroke_join(skia_safe::paint::Join::Round);
        if gap > 0.0 {
            let mut inner = PathBuilder::new();
            if skia_safe::path_utils::fill_path_with_paint(&path, &paint, &mut inner, None, None) {
                canvas.clip_path(&inner.detach(), skia_safe::ClipOp::Difference, true);
            }
        }
        paint.set_stroke_width(2.0 * (gap + width));
        canvas.draw_path(&path, &paint);
        canvas.restore_to_count(save_count);
    }

    fn draw_linear_gradient_command(
        &self,
        canvas: &Canvas,
        gradient: PainterLinearGradient,
        rect: ClipRect,
        radii: Corners,
        clip: ClipRect,
    ) {
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let from_rgba = u32::from_be_bytes([
            gradient.from.r,
            gradient.from.g,
            gradient.from.b,
            gradient.from.a,
        ]);
        let to_rgba =
            u32::from_be_bytes([gradient.to.r, gradient.to.g, gradient.to.b, gradient.to.a]);
        let grad_cache_key = (
            from_rgba,
            to_rgba,
            gradient
                .intermediate
                .iter()
                .map(|c| u32::from_be_bytes([c.r, c.g, c.b, c.a]))
                .collect(),
            rect.width,
            rect.height,
        );
        if corners_have_radius(radii) {
            let bytes = effect_raster_bytes(rect.width, rect.height);
            let Some(bytes) = bytes.filter(|_| !crate::prepared_scene::recording_images()) else {
                let save = canvas.save();
                rounded::clip_gradient(canvas, rect, radii);
                self.draw_linear_gradient_command(canvas, gradient, rect, Corners::zero(), clip);
                canvas.restore_to_count(save);
                return;
            };
            let key = (
                grad_cache_key.clone(),
                [
                    radii.top_left.to_bits(),
                    radii.top_right.to_bits(),
                    radii.bottom_right.to_bits(),
                    radii.bottom_left.to_bits(),
                ],
            );
            let image = ROUNDED_GRADIENT_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if let Some(image) = cache.get(&key) {
                    return Some(image.clone());
                }
                let info = ImageInfo::new(
                    (rect.width, rect.height),
                    skia_safe::ColorType::RGBA8888,
                    skia_safe::AlphaType::Premul,
                    None,
                );
                let mut surface = skia_safe::surfaces::raster(&info, None, None)?;
                let local = ClipRect { x: 0, y: 0, ..rect };
                rounded::clip(surface.canvas(), local, radii, CornerShapes::default());
                // Gradient span evaluation and coverage multiplication must
                // both happen before the destination damage clip is applied.
                self.draw_linear_gradient_command(
                    surface.canvas(),
                    gradient.clone(),
                    local,
                    Corners::zero(),
                    local,
                );
                let image = surface.image_snapshot();
                cache.insert(key, image.clone(), bytes);
                Some(image)
            });
            if let Some(image) = image {
                crate::prepared_scene::retain_image(&image);
                let save = canvas.save();
                canvas.clip_irect(
                    skia_safe::IRect::from_xywh(
                        clipped.x,
                        clipped.y,
                        clipped.width,
                        clipped.height,
                    ),
                    None,
                );
                canvas.draw_image(image, (rect.x as f32, rect.y as f32), None);
                canvas.restore_to_count(save);
                return;
            }
        }
        let cacheable =
            rect.width <= MAX_GRADIENT_DIMENSION && rect.height <= MAX_GRADIENT_DIMENSION;
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        canvas.translate((rect.x as f32, rect.y as f32));
        let rect = Rect::from_xywh(0.0, 0.0, rect.width as f32, rect.height as f32);
        let cache_key = grad_cache_key;
        let cached_shader = cacheable
            .then(|| GRADIENT_SHADER_CACHE.with(|c| c.borrow_mut().get(&cache_key).cloned()));
        let cached_shader = cached_shader.flatten();
        let shader = if let Some(s) = cached_shader {
            s
        } else {
            let colors: Vec<_> = std::iter::once(&gradient.from)
                .chain(&gradient.intermediate)
                .chain(std::iter::once(&gradient.to))
                .map(|color| Color4f::from(crate::surface::buffer::skia_color(*color)))
                .collect();
            let gradient_colors =
                skia_gradient::Colors::new_evenly_spaced(colors.as_slice(), TileMode::Clamp, None);
            let shader_gradient = skia_gradient::Gradient::new(
                gradient_colors,
                skia_gradient::Interpolation::default(),
            );
            let Some(new_shader) = skia_gradient::shaders::linear_gradient(
                (Point::new(0.0, 0.0), Point::new(0.0, rect.height())),
                &shader_gradient,
                None,
            ) else {
                canvas.restore_to_count(save_count);
                return;
            };
            #[cfg(test)]
            GRADIENT_SHADER_CREATIONS.with(|count| count.set(count.get() + 1));
            if cacheable {
                GRADIENT_SHADER_CACHE.with(|c| {
                    c.borrow_mut().insert(
                        cache_key,
                        new_shader.clone(),
                        GRADIENT_SHADER_ENTRY_BYTES,
                    )
                });
            }
            new_shader
        };
        let mut paint = skia_safe::Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        if corners_have_radius(radii) {
            rounded::clip(
                canvas,
                ClipRect {
                    x: 0,
                    y: 0,
                    width: rect.width() as i32,
                    height: rect.height() as i32,
                },
                radii,
                CornerShapes::default(),
            );
        }
        canvas.draw_rect(rect, &paint);
        canvas.restore_to_count(save_count);
    }

    /// Angled, positioned-stop and radial gradients. Mirrors
    /// `draw_linear_gradient_command` — damage clip, rounded-radii paths and
    /// the same dimension-gated shader cache — with the geometry taken from
    /// `StyleGradient` instead of a fixed top-to-bottom axis.
    fn draw_gradient_command(
        &self,
        canvas: &Canvas,
        gradient: mesh_core_elements::style::StyleGradient,
        rect: ClipRect,
        radii: Corners,
        clip: ClipRect,
    ) {
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let cache_key = gradient_shader_cache_key(&gradient, rect.width, rect.height);
        if corners_have_radius(radii) {
            let bytes = effect_raster_bytes(rect.width, rect.height);
            let Some(bytes) = bytes.filter(|_| !crate::prepared_scene::recording_images()) else {
                let save = canvas.save();
                rounded::clip_gradient(canvas, rect, radii);
                self.draw_gradient_command(canvas, gradient, rect, Corners::zero(), clip);
                canvas.restore_to_count(save);
                return;
            };
            let key = (
                cache_key.clone(),
                [
                    radii.top_left.to_bits(),
                    radii.top_right.to_bits(),
                    radii.bottom_right.to_bits(),
                    radii.bottom_left.to_bits(),
                ],
            );
            let image = ROUNDED_GRADIENT_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if let Some(image) = cache.get(&key) {
                    return Some(image.clone());
                }
                let info = ImageInfo::new(
                    (rect.width, rect.height),
                    skia_safe::ColorType::RGBA8888,
                    skia_safe::AlphaType::Premul,
                    None,
                );
                let mut surface = skia_safe::surfaces::raster(&info, None, None)?;
                let local = ClipRect { x: 0, y: 0, ..rect };
                rounded::clip(surface.canvas(), local, radii, CornerShapes::default());
                self.draw_gradient_command(
                    surface.canvas(),
                    gradient.clone(),
                    local,
                    Corners::zero(),
                    local,
                );
                let image = surface.image_snapshot();
                cache.insert(key, image.clone(), bytes);
                Some(image)
            });
            if let Some(image) = image {
                crate::prepared_scene::retain_image(&image);
                let save = canvas.save();
                canvas.clip_irect(
                    skia_safe::IRect::from_xywh(
                        clipped.x,
                        clipped.y,
                        clipped.width,
                        clipped.height,
                    ),
                    None,
                );
                canvas.draw_image(image, (rect.x as f32, rect.y as f32), None);
                canvas.restore_to_count(save);
                return;
            }
        }
        let cacheable =
            rect.width <= MAX_GRADIENT_DIMENSION && rect.height <= MAX_GRADIENT_DIMENSION;
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        canvas.translate((rect.x as f32, rect.y as f32));
        let local = Rect::from_xywh(0.0, 0.0, rect.width as f32, rect.height as f32);
        let cached_shader = cacheable
            .then(|| GRADIENT_SHADER_CACHE.with(|c| c.borrow_mut().get(&cache_key).cloned()));
        let cached_shader = cached_shader.flatten();
        let shader = if let Some(shader) = cached_shader {
            shader
        } else {
            let Some(new_shader) = build_gradient_shader(&gradient, local) else {
                canvas.restore_to_count(save_count);
                return;
            };
            #[cfg(test)]
            GRADIENT_SHADER_CREATIONS.with(|count| count.set(count.get() + 1));
            if cacheable {
                GRADIENT_SHADER_CACHE.with(|c| {
                    c.borrow_mut()
                        .insert(cache_key, new_shader.clone(), GRADIENT_SHADER_ENTRY_BYTES)
                });
            }
            new_shader
        };
        let mut paint = skia_safe::Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        if corners_have_radius(radii) {
            rounded::clip(
                canvas,
                ClipRect {
                    x: 0,
                    y: 0,
                    width: local.width() as i32,
                    height: local.height() as i32,
                },
                radii,
                CornerShapes::default(),
            );
        }
        canvas.draw_rect(local, &paint);
        canvas.restore_to_count(save_count);
    }

    /// Paint `background` into `rect` as `background-size` and
    /// `background-repeat` lay it out. A single tile covering the box takes
    /// the untiled image or gradient path; otherwise the tile is recorded
    /// once and repeated through a picture shader.
    fn draw_tiled_background_command(
        &self,
        canvas: &Canvas,
        background: &TiledBackground,
        rect: ClipRect,
        radii: Corners,
        clip: ClipRect,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) {
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let raster = match &background.source {
            TiledBackgroundSource::Image(image) => {
                let PainterImageSource::Path(path) = &image.source;
                let Some(raster) = icon::load_raster_image(std::path::Path::new(path)) else {
                    diagnostics.push(PainterDiagnostic {
                        backend_id: self.id(),
                        feature: UnsupportedPainterFeature::Image,
                        message: format!("missing image asset '{path}'"),
                        source: None,
                    });
                    return;
                };
                Some((path, raster))
            }
            TiledBackgroundSource::Gradient(_) => None,
        };
        let intrinsic = raster
            .as_ref()
            .map(|(_, raster)| (raster.width() as f32, raster.height() as f32));
        let Some(layout) = super::background_tiling::tile_layout(
            (rect.width as f32, rect.height as f32),
            intrinsic,
            background.size,
            background.repeat,
            background.scale,
        ) else {
            return;
        };
        if layout.covers_box(rect.width as f32, rect.height as f32) {
            match &background.source {
                TiledBackgroundSource::Image(image) => {
                    let save = canvas.save();
                    if corners_have_radius(radii) {
                        rounded::clip(canvas, rect, radii, CornerShapes::default());
                    }
                    self.draw_image_command(
                        canvas,
                        image,
                        rect,
                        PainterPaint::fill(Color {
                            a: background.alpha,
                            ..Color::WHITE
                        }),
                        clip,
                        diagnostics,
                    );
                    canvas.restore_to_count(save);
                }
                TiledBackgroundSource::Gradient(gradient) => {
                    self.draw_gradient_command(canvas, gradient.clone(), rect, radii, clip);
                }
            }
            return;
        }

        let tile = Rect::from_wh(layout.x.size, layout.y.size);
        let cell = Rect::from_wh(layout.x.step, layout.y.step);
        let mut recorder = skia_safe::PictureRecorder::new();
        let tile_canvas = recorder.begin_recording(cell, false);
        match (&background.source, raster) {
            (TiledBackgroundSource::Gradient(gradient), _) => {
                let Some(shader) = build_gradient_shader(gradient, tile) else {
                    return;
                };
                let mut paint = skia_safe::Paint::default();
                paint.set_anti_alias(true);
                paint.set_shader(shader);
                tile_canvas.draw_rect(tile, &paint);
            }
            (TiledBackgroundSource::Image(_), Some((path, raster))) => {
                let downscaled = tile.width() < raster.width() as f32 - 0.5
                    || tile.height() < raster.height() as f32 - 0.5;
                let (raster, sampling) = if downscaled {
                    (
                        icon::with_image_mipmaps(std::path::Path::new(path), raster),
                        SamplingOptions::new(
                            skia_safe::FilterMode::Linear,
                            skia_safe::MipmapMode::Linear,
                        ),
                    )
                } else {
                    (
                        raster,
                        SamplingOptions::new(skia_safe::FilterMode::Linear, skia_safe::MipmapMode::None),
                    )
                };
                crate::prepared_scene::retain_image(&raster);
                tile_canvas.draw_image_rect_with_sampling_options(
                    raster,
                    None,
                    tile,
                    sampling,
                    &skia_safe::Paint::default(),
                );
            }
            (TiledBackgroundSource::Image(_), None) => return,
        }
        let Some(picture) = recorder.finish_recording_as_picture(None) else {
            return;
        };
        let tile_mode = |repeats: bool| if repeats { TileMode::Repeat } else { TileMode::Decal };
        let shader = picture.to_shader(
            (tile_mode(layout.x.repeats), tile_mode(layout.y.repeats)),
            skia_safe::FilterMode::Linear,
            &Matrix::translate((rect.x as f32, rect.y as f32)),
            &cell,
        );
        let save = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        if corners_have_radius(radii) {
            rounded::clip(canvas, rect, radii, CornerShapes::default());
        }
        let mut paint = skia_safe::Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        paint.set_alpha(background.alpha);
        canvas.draw_rect(
            Rect::from_xywh(
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ),
            &paint,
        );
        canvas.restore_to_count(save);
    }

    fn draw_image_command(
        &self,
        canvas: &Canvas,
        image: &PainterImage,
        rect: ClipRect,
        paint: PainterPaint,
        clip: ClipRect,
        diagnostics: &mut Vec<PainterDiagnostic>,
    ) {
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let PainterImageSource::Path(path) = &image.source;
        let Some(raster) = icon::load_raster_image(std::path::Path::new(path)) else {
            diagnostics.push(PainterDiagnostic {
                backend_id: self.id(),
                feature: UnsupportedPainterFeature::Image,
                message: format!("missing image asset '{path}'"),
                source: None,
            });
            return;
        };
        let dst = Rect::from_xywh(
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
        );
        // A scaled or rotated image is resampled: nearest-neighbour sampling
        // jags its edges and detail, and a source shown smaller than its
        // size aliases without mipmaps.
        let matrix = canvas.local_to_device_as_3x3();
        let source_size = (raster.width() as f32, raster.height() as f32);
        let resampled = !matrix.is_translate()
            || rect.width != raster.width()
            || rect.height != raster.height();
        let downscaled = if matrix.is_scale_translate() {
            dst.width() * matrix.scale_x().abs() < source_size.0 - 0.5
                || dst.height() * matrix.scale_y().abs() < source_size.1 - 0.5
        } else {
            // The smallest singular value includes compression along a skewed axis.
            let mut texel_to_device = matrix;
            texel_to_device.pre_scale(
                (dst.width() / source_size.0, dst.height() / source_size.1),
                None,
            );
            let scale = texel_to_device.min_scale();
            scale >= 0.0 && scale < 1.0 - 0.5 / source_size.0.max(source_size.1)
        };
        let skia_image = if downscaled {
            icon::with_image_mipmaps(std::path::Path::new(path), raster)
        } else {
            raster
        };
        let save_count = canvas.save();
        // An axis-aligned clip sits on whole device pixels; a rotated one
        // needs coverage or its edges stair-step.
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            !matrix.rect_stays_rect(),
        );
        let mut skia_paint = skia_paint(paint.color, true);
        skia_paint.set_alpha(paint.color.a);
        // A paged image is a sub-rect of a shared atlas, where mipmaps would
        // blend its neighbours in. A downscaled image needs them, and
        // switching it between standalone and paged once the page publishes
        // would change its filtering mid-session, so it is never paged.
        let (skia_image, source) = if downscaled {
            (skia_image, None)
        } else {
            crate::surface::image_pages::resolve(&skia_image)
        };
        crate::prepared_scene::retain_image(&skia_image);
        let sampling = match (resampled, downscaled) {
            (false, _) => SamplingOptions::default(),
            (true, true) => SamplingOptions::new(
                skia_safe::FilterMode::Linear,
                skia_safe::MipmapMode::Linear,
            ),
            (true, false) => {
                SamplingOptions::new(skia_safe::FilterMode::Linear, skia_safe::MipmapMode::None)
            }
        };
        canvas.draw_image_rect_with_sampling_options(
            skia_image,
            source
                .as_ref()
                .map(|rect| (rect, skia_safe::canvas::SrcRectConstraint::Strict)),
            dst,
            sampling,
            &skia_paint,
        );
        canvas.restore_to_count(save_count);
    }

    fn stroke_rect_impl(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        stroke_width: i32,
        color: Color,
        clip: ClipRect,
    ) {
        if stroke_width <= 0 {
            return;
        }
        let clipped = intersect_clip(rect, clip);
        if clipped.width <= 0 || clipped.height <= 0 {
            return;
        }
        let stroke_width = stroke_width.min(rect.width.max(0)).min(rect.height.max(0)) as f32;
        let inset = stroke_width * 0.5;
        let save_count = canvas.save();
        canvas.clip_rect(
            Rect::from_xywh(
                clipped.x as f32,
                clipped.y as f32,
                clipped.width as f32,
                clipped.height as f32,
            ),
            None,
            false,
        );
        let rect = Rect::from_xywh(
            rect.x as f32 + inset,
            rect.y as f32 + inset,
            (rect.width as f32 - stroke_width).max(0.0),
            (rect.height as f32 - stroke_width).max(0.0),
        );
        let mut paint = skia_paint(color, false);
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(stroke_width);
        canvas.draw_rect(rect, &paint);
        canvas.restore_to_count(save_count);
    }

    fn fill_shape(
        &self,
        canvas: &Canvas,
        rect: ClipRect,
        radii: Corners,
        color: Color,
        clip: ClipRect,
    ) {
        if corners_have_radius(radii) {
            self.fill_rounded_rect_impl(canvas, rect, radii, color, clip);
        } else {
            self.fill_rect_impl(canvas, rect, color, clip);
        }
    }
}

/// The rounded border ring of `rect`, with the inner radii the direct border
/// draw uses; a ring with no hollow is the filled outer shape.
pub(super) fn ring_shape(
    rect: ClipRect,
    radii: Corners,
    widths: Edges,
) -> Option<rounded::RoundedShape> {
    if rect.width <= 0 || rect.height <= 0 {
        return None;
    }
    let (width, height) = (rect.width as f32, rect.height as f32);
    let inner_width = width - widths.left - widths.right;
    let inner_height = height - widths.top - widths.bottom;
    let ring = (inner_width > 0.0 && inner_height > 0.0).then(|| rounded::Ring {
        widths,
        inner: normalize_corners(
            inner_width,
            inner_height,
            Corners {
                top_left: (radii.top_left - widths.top.max(widths.left)).max(0.0),
                top_right: (radii.top_right - widths.top.max(widths.right)).max(0.0),
                bottom_right: (radii.bottom_right - widths.bottom.max(widths.right)).max(0.0),
                bottom_left: (radii.bottom_left - widths.bottom.max(widths.left)).max(0.0),
            },
        ),
    });
    Some(rounded::RoundedShape {
        rect,
        outer: normalize_corners(width, height, radii),
        ring,
    })
}

fn corners_have_radius(corners: Corners) -> bool {
    corners.top_left > 0.5
        || corners.top_right > 0.5
        || corners.bottom_right > 0.5
        || corners.bottom_left > 0.5
}

fn draw_inset_mask(
    canvas: &Canvas,
    bounds: Rect,
    radii: Corners,
    shadow: BoxShadow,
    paint: &skia_safe::Paint,
) {
    // Blur the exterior of the displaced hole before clipping to the padding
    // box. The finite exterior must extend past the blur kernel on every side.
    let pad = (3.0 * blur_radius_to_sigma(shadow.blur_radius)).ceil() + 1.0;
    let spread = shadow.spread_radius;
    let hole = bounds
        .with_inset((spread, spread))
        .with_offset((shadow.offset_x, shadow.offset_y));
    let mut path = PathBuilder::new();
    path.set_fill_type(skia_safe::PathFillType::EvenOdd);
    path.add_rect(bounds.with_outset((pad, pad)), None, None);
    if !hole.is_empty() {
        path.add_rrect(
            rrect_from_corners(hole, inset_corners(radii, spread)),
            None,
            None,
        );
    }
    canvas.save();
    canvas.clip_rrect(rrect_from_corners(bounds, radii), None, true);
    canvas.draw_path(&path.detach(), paint);
    canvas.restore();
}

fn add_corner_radius(corners: Corners, amount: f32) -> Corners {
    Corners {
        top_left: (corners.top_left + amount).max(0.0),
        top_right: (corners.top_right + amount).max(0.0),
        bottom_right: (corners.bottom_right + amount).max(0.0),
        bottom_left: (corners.bottom_left + amount).max(0.0),
    }
}

fn inset_corners(corners: Corners, inset: f32) -> Corners {
    Corners {
        top_left: (corners.top_left - inset).max(0.0),
        top_right: (corners.top_right - inset).max(0.0),
        bottom_right: (corners.bottom_right - inset).max(0.0),
        bottom_left: (corners.bottom_left - inset).max(0.0),
    }
}

fn rrect_from_corners(rect: Rect, corners: Corners) -> RRect {
    let corners = normalize_corners(rect.width(), rect.height(), corners);
    RRect::new_rect_radii(
        rect,
        &[
            Vector::new(corners.top_left, corners.top_left),
            Vector::new(corners.top_right, corners.top_right),
            Vector::new(corners.bottom_right, corners.bottom_right),
            Vector::new(corners.bottom_left, corners.bottom_left),
        ],
    )
}

fn effective_clip(clip: ClipRect, clip_stack: &[ClipRect]) -> ClipRect {
    clip_stack
        .last()
        .copied()
        .map(|current| intersect_clip(clip, current))
        .unwrap_or(clip)
}

fn affine_clip_path(clip: &AffineClip, scale: f32) -> SkiaPath {
    let transform = AffineTransform::scale(scale, scale).then(clip.transform);
    let left = clip.rect.x;
    let top = clip.rect.y;
    let right = left + clip.rect.width;
    let bottom = top + clip.rect.height;
    let points = [
        transform.transform_point(left, top),
        transform.transform_point(right, top),
        transform.transform_point(right, bottom),
        transform.transform_point(left, bottom),
    ];
    let mut builder = PathBuilder::new();
    builder.move_to(points[0]);
    for point in points.into_iter().skip(1) {
        builder.line_to(point);
    }
    builder.close();
    builder.detach()
}

/// Multiplies the open layer's pixels by the mask's alpha (`DstIn`).
///
/// Axis-aligned masks (every `scroll-fade`, and `mask-image` at 0, 90, 180 or
/// 270 degrees) draw as a one-pixel ramp of per-device-row (or column) alphas
/// sampled at pixel centres. A gradient shader would evaluate in the layer's
/// coordinates, whose origin follows the damage clip, so a band repainted
/// alone could round a pixel differently from a full paint; the ramp gives
/// every repaint, and an in-place scroll shift, the same bytes.
fn apply_layer_mask(canvas: &Canvas, mask: &PainterMask) {
    if mask.width <= 0.0 || mask.height <= 0.0 {
        canvas.clear(skia_safe::Color::TRANSPARENT);
        return;
    }
    let save = canvas.save();
    canvas.concat(&skia_matrix(mask.transform, 1.0));
    let rect = Rect::from_wh(mask.width, mask.height);
    canvas.save();
    canvas.clip_rect(rect, skia_safe::ClipOp::Difference, true);
    canvas.clear(skia_safe::Color::TRANSPARENT);
    canvas.restore();
    let mut paint = skia_safe::Paint::default();
    paint.set_blend_mode(skia_safe::BlendMode::DstIn);
    let axis_image = mask.image.as_deref().and_then(|image| {
        let GradientGeometry::Linear { angle_degrees } = image.geometry else {
            return None;
        };
        let angle = angle_degrees.rem_euclid(360.0);
        [0.0, 90.0, 180.0, 270.0]
            .contains(&angle)
            .then_some((image, angle))
    });
    if let Some(image) = &mask.image
        && axis_image.is_none()
        && let Some(shader) = mask_image_shader(image, mask.width, mask.height, mask.scale)
    {
        let mut paint = paint.clone();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        canvas.draw_rect(rect, &paint);
    }
    let [top, right, bottom, left] = mask.fade;
    for vertical in [true, false] {
        let extent = if vertical { mask.height } else { mask.width };
        let fade = if vertical { (top, bottom) } else { (left, right) };
        let stops = axis_image.and_then(|(image, angle)| {
            let along = if vertical {
                angle == 0.0 || angle == 180.0
            } else {
                angle == 90.0 || angle == 270.0
            };
            along.then(|| {
                (
                    image.resolved_stops(extent / mask.scale.max(f32::EPSILON)),
                    angle == 0.0 || angle == 270.0,
                )
            })
        });
        if fade.0 <= 0.0 && fade.1 <= 0.0 && stops.is_none() {
            continue;
        }
        let Some(ramp) = mask_ramp_image(extent, fade, stops.as_ref(), vertical) else {
            continue;
        };
        crate::prepared_scene::retain_image(&ramp);
        canvas.draw_image_rect_with_sampling_options(
            &ramp,
            None,
            rect,
            SamplingOptions::new(skia_safe::FilterMode::Nearest, skia_safe::MipmapMode::None),
            &paint,
        );
    }
    canvas.restore_to_count(save);
}

/// Longest mask ramp, in device pixels; a longer box samples it stretched.
const MAX_MASK_RAMP: usize = 1 << 14;

/// A one-pixel-wide (`vertical`) or -tall premultiplied black image whose
/// alpha at each device pixel centre is the edge fade (`(start, end)` device
/// lengths, each at most half the extent) times the gradient `stops`
/// (`(alpha, position)` along the line, reversed when the line runs from the
/// far edge).
fn mask_ramp_image(
    extent: f32,
    fade: (f32, f32),
    stops: Option<&(Vec<(f32, f32)>, bool)>,
    vertical: bool,
) -> Option<skia_safe::Image> {
    let count = (extent.ceil() as usize).clamp(1, MAX_MASK_RAMP);
    let step = extent / count as f32;
    let start = fade.0.clamp(0.0, extent / 2.0);
    let end = fade.1.clamp(0.0, extent / 2.0);
    let mut pixels = Vec::with_capacity(count * 4);
    for index in 0..count {
        let center = (index as f32 + 0.5) * step;
        let mut alpha = 1.0f32;
        if start > 0.0 && center < start {
            alpha = center / start;
        }
        if end > 0.0 && center > extent - end {
            alpha = alpha.min((extent - center) / end);
        }
        if let Some((stops, reversed)) = stops
            && !stops.is_empty()
        {
            let t = center / extent;
            alpha *= mask_stop_alpha(stops, if *reversed { 1.0 - t } else { t });
        }
        let byte = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        pixels.extend_from_slice(&[0, 0, 0, byte]);
    }
    let (width, height) = if vertical { (1, count) } else { (count, 1) };
    let info = ImageInfo::new(
        (width as i32, height as i32),
        skia_safe::ColorType::RGBA8888,
        skia_safe::AlphaType::Premul,
        None,
    );
    let row_bytes = width * 4;
    skia_safe::images::raster_from_data(&info, skia_safe::Data::new_copy(&pixels), row_bytes)
}

/// The alpha of piecewise-linear `(alpha, position)` stops at `t`, holding
/// the end alphas beyond the first and last stops.
fn mask_stop_alpha(stops: &[(f32, f32)], t: f32) -> f32 {
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    if t < first.1 {
        return first.0;
    }
    if t >= last.1 {
        return last.0;
    }
    for pair in stops.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if t >= from.1 && t < to.1 {
            return from.0 + (to.0 - from.0) * (t - from.1) / (to.1 - from.1);
        }
    }
    last.0
}

fn mask_image_shader(
    image: &mesh_core_elements::style::MaskImage,
    width: f32,
    height: f32,
    scale: f32,
) -> Option<skia_safe::Shader> {
    let angle_degrees = match image.geometry {
        GradientGeometry::Linear { angle_degrees } => angle_degrees,
        GradientGeometry::Radial { shape, extent, center } => {
            let mut radial = RadialProjection::new(shape, extent, center, Rect::from_wh(width, height));
            let mut stops = image.resolved_stops(radial.radius_x / scale.max(f32::EPSILON));
            if stops.len() < 2 {
                return None;
            }
            if radial.radius_x <= 0.0 || radial.radius_y <= 0.0 {
                let alpha = (stops.last()?.0 * 255.0).round() as u8;
                return Some(skia_safe::shaders::color(skia_safe::Color::from_argb(alpha, 0, 0, 0)));
            }
            // Radii have no negative half-axis. Sample the gradient at the origin
            // before dropping stops behind it, and extend both axes for overrun.
            if stops[0].1 < 0.0 {
                let alpha = mask_stop_alpha(&stops, 0.0);
                stops.retain(|(_, position)| *position > 0.0);
                stops.insert(0, (alpha, 0.0));
                if stops.len() == 1 {
                    stops.push((alpha, 1.0));
                }
            }
            let end = stops.last()?.1.max(1.0);
            radial.radius_x *= end;
            radial.radius_y *= end;
            let (colors, positions): (Vec<_>, Vec<_>) = stops.into_iter()
                .map(|(alpha, pos)| (Color4f::new(0.0, 0.0, 0.0, alpha), pos / end))
                .unzip();
            let gradient_colors = skia_gradient::Colors::new(&colors, Some(&positions), TileMode::Clamp, None);
            let gradient = skia_gradient::Gradient::new(gradient_colors, skia_gradient::Interpolation::default());
            return radial.shader(&gradient);
        }
    };
    let theta = angle_degrees.to_radians();
    let (sin, cos) = (theta.sin(), theta.cos());
    let length = (width * sin).abs() + (height * cos).abs();
    let direction = (sin, -cos);
    let (center_x, center_y) = (width / 2.0, height / 2.0);
    let stops = image.resolved_stops(length / scale.max(f32::EPSILON));
    if stops.len() < 2 {
        return None;
    }
    let colors = stops
        .iter()
        .map(|(alpha, _)| Color4f::new(0.0, 0.0, 0.0, *alpha))
        .collect::<Vec<_>>();
    // Skia needs positions in [0, 1]; stops outside the line are re-expressed
    // by extending the line to cover them.
    let first = stops.first().map_or(0.0, |(_, p)| *p).min(0.0);
    let last = stops.last().map_or(1.0, |(_, p)| *p).max(1.0);
    let span = (last - first).max(f32::EPSILON);
    let positions = stops
        .iter()
        .map(|(_, position)| (position - first) / span)
        .collect::<Vec<_>>();
    let start = Point::new(
        center_x - direction.0 * length / 2.0,
        center_y - direction.1 * length / 2.0,
    );
    let along = Point::new(direction.0 * length, direction.1 * length);
    Some(mask_linear_shader(
        &colors,
        &positions,
        (
            Point::new(start.x + along.x * first, start.y + along.y * first),
            Point::new(start.x + along.x * last, start.y + along.y * last),
        ),
    ))
}

fn mask_linear_shader(
    colors: &[Color4f],
    positions: &[f32],
    points: (Point, Point),
) -> skia_safe::Shader {
    let gradient_colors =
        skia_gradient::Colors::new(colors, Some(positions), TileMode::Clamp, None);
    let gradient =
        skia_gradient::Gradient::new(gradient_colors, skia_gradient::Interpolation::default());
    skia_gradient::shaders::linear_gradient(points, &gradient, None)
        .unwrap_or_else(|| skia_safe::shaders::color(skia_safe::Color::BLACK))
}

fn apply_vector_mask(canvas: &Canvas, clip: &AffineClip, scale: f32) {
    match &clip.mask {
        Some(AffineClipMask::Shape(shape)) => {
            let matrix = canvas.local_to_device();
            canvas.concat(&skia_matrix(clip.transform, scale));
            if let Some(path) = skia_path(&PainterPath {
                elements: super::tree::shape_path_elements(shape.outline(), 0, 0, 1.0),
                fill_rule: shape.fill_rule(),
                ..PainterPath::default()
            }) {
                canvas.clip_path(&path, None, true);
            }
            canvas.set_matrix(&matrix);
        }
        Some(AffineClipMask::Empty) => {
            canvas.clip_irect(skia_safe::IRect::default(), None);
        }
        None => {}
    }
}

pub(super) fn skia_path(path: &PainterPath) -> Option<SkiaPath> {
    let mut builder = PathBuilder::new();
    if path.fill_rule == ShapeFillRule::EvenOdd {
        builder.set_fill_type(skia_safe::PathFillType::EvenOdd);
    }
    for element in &path.elements {
        match *element {
            PainterPathElement::MoveTo(x, y) => {
                builder.move_to((x, y));
            }
            PainterPathElement::LineTo(x, y) => {
                builder.line_to((x, y));
            }
            PainterPathElement::QuadTo(x1, y1, x2, y2) => {
                builder.quad_to((x1, y1), (x2, y2));
            }
            PainterPathElement::CubicTo(x1, y1, x2, y2, x3, y3) => {
                builder.cubic_to((x1, y1), (x2, y2), (x3, y3));
            }
            PainterPathElement::Close => {
                builder.close();
            }
        }
    }
    (!path.elements.is_empty()).then(|| builder.detach())
}

fn blend_mode_to_skia(blend: PainterBlendMode) -> skia_safe::BlendMode {
    match blend {
        PainterBlendMode::SrcOver => skia_safe::BlendMode::SrcOver,
        PainterBlendMode::Multiply => skia_safe::BlendMode::Multiply,
        PainterBlendMode::Screen => skia_safe::BlendMode::Screen,
    }
}

pub(super) fn blur_radius_to_sigma(radius: f32) -> f32 {
    (radius.max(0.0) * 0.57735 + 0.5).max(0.01)
}

/// Builds the image filter that realizes `radius` under `quality`.
///
/// `passes` blurs of `sigma / sqrt(passes)` compose to one blur of `sigma`,
/// which is what keeps a quality change from also changing how blurred the
/// result looks.
fn blur_image_filter(radius: f32, quality: BlurQuality) -> Option<skia_safe::ImageFilter> {
    if radius <= 0.0 {
        return None;
    }
    let passes = quality.resolved_passes();
    let sigma = blur_radius_to_sigma(radius) / f32::from(passes).sqrt();
    let mut filter = None;
    for _ in 0..passes {
        filter = image_filters::blur((sigma, sigma), Some(TileMode::Decal), filter, None);
        filter.as_ref()?;
    }
    filter
}

fn skia_paint(color: Color, anti_alias: bool) -> skia_safe::Paint {
    let mut paint = skia_safe::Paint::default();
    paint.set_anti_alias(anti_alias);
    paint.set_color(crate::surface::buffer::skia_color(color));
    paint.set_blend_mode(skia_safe::BlendMode::SrcOver);
    paint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painter_clip_and_layer_stacks_stay_inline_for_common_depths() {
        let mut clip_stack: SmallVec<[ClipRect; 8]> = SmallVec::new();
        let mut layer_stack: SmallVec<[ActivePainterLayer; 4]> = SmallVec::new();

        for index in 0..8 {
            clip_stack.push(ClipRect {
                x: index,
                y: index,
                width: 100,
                height: 50,
            });
        }
        for save_count in 0..4 {
            layer_stack.push(ActivePainterLayer {
                save_count: Some(save_count),
                device_backdrop_root: None,
                mask: None,
            });
        }

        assert!(!clip_stack.spilled());
        assert!(!layer_stack.spilled());
    }

    #[test]
    fn idle_release_drops_only_effect_rasters_nothing_else_holds() {
        let rect = |width| ClipRect { x: 0, y: 0, width, height: 40 };
        let shadow = BoxShadow {
            blur_radius: 6.0,
            color: Color::BLACK,
            ..BoxShadow::NONE
        };
        let _ = release_unreferenced_effect_rasters();
        let held = SkiaPaintBackend
            .cached_shadow_image(rect(60), Corners::all(8.0), shadow, rect(60), 18)
            .unwrap();
        drop(SkiaPaintBackend.cached_shadow_image(rect(80), Corners::all(8.0), shadow, rect(80), 18));
        let released = release_unreferenced_effect_rasters();
        assert_eq!(released, (80 + 36) * (40 + 36) * 4);
        // The held raster stays cached: the next paint gets the same image.
        let again = SkiaPaintBackend
            .cached_shadow_image(rect(60), Corners::all(8.0), shadow, rect(60), 18)
            .unwrap();
        assert_eq!(again.unique_id(), held.unique_id());
    }
}

pub(crate) mod backdrop;
mod blur_cache;
mod buffer;
mod canvas;
mod crossfade;
mod debug_overlay;
mod glyph;
mod glyph_pages;
pub(crate) mod icon;
pub(crate) mod image_pages;
mod painter;
pub(crate) use painter::scrollbar_edge_extent;
mod profiling;
mod resource_broker;
#[cfg(test)]
pub(crate) use resource_broker::PendingResourceConsumers;
pub(crate) use resource_broker::{ResourceCompletionSnapshot, completion_snapshot};
mod text;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};

use crate::display_list::BackdropBlurPolicy;
use crate::display_list::{DisplayPaintCommand, SelectedDisplayListPaint};
use mesh_core_elements::NodeId;

pub use backdrop::{
    BackdropFrame, PreparedBackdropImage, backdrop_pixel_bytes, has_backdrop_image,
    install_backdrop_image, prepare_backdrop_image, release_backdrop_source_pixels,
    set_backdrop_image,
};
pub use blur_cache::BackdropCacheMetrics;
pub use icon::{rasterize_semantic_icon, release_unreferenced_images};

/// Release this thread's effect rasters (box shadows, rounded gradients,
/// glass lens tiles and rims) that no recording or scene still draws; the
/// next paint that needs one rasterizes it again. Call on the thread that
/// paints. Returns the bytes released.
pub fn release_unreferenced_effect_rasters() -> usize {
    painter::release_unreferenced_effect_rasters() + backdrop::release_unreferenced_glass_rasters()
}

/// Release this thread's loaded font faces when a glyph fallback scan left
/// far more of them loaded than its text uses; faces still drawn load again
/// on their next use. Call on the thread that paints. Returns the number of
/// faces released.
pub fn release_unused_fonts() -> usize {
    SharedTextMeasurer.release_unused_fonts()
}
pub use buffer::{PixelBuffer, PixelCanvasSession};
pub use canvas::{RasterCanvas, RasterReplay, SurfaceCanvas};
pub use crossfade::CrossfadeSnapshot;
pub use debug_overlay::{DebugOverlay, DebugOverlayRestore, DebugPerfHudSnapshot};
pub use glyph::GlyphAxes;
pub use painter::{
    BlurQuality, FrontendRenderEngine, KeyHint, KeyHintCorner, MAX_BLUR_PASSES,
    PainterBackendSnapshot, PainterCapabilitySnapshot, PainterDiagnosticSnapshot,
    TooltipPaintStyle,
};
pub use profiling::RasterMetrics;
pub use skia_safe::graphics::resource_cache_total_bytes_used as skia_resource_cache_bytes;
pub use resource_broker::{
    ResourcePaintConsumer, ResourcePaintScope, resource_completion_waker_installed,
    set_resource_completion_waker,
};
pub use text::{SharedTextMeasurer, TextCacheMetrics, TextRenderer, install_font_metrics};

/// Return whether work prepared against `generation` still belongs to the
/// active resource snapshot. Render workers use this as a cooperative
/// cancellation gate before publishing derived assets.
pub(crate) fn resource_generation_is_current(generation: u64) -> bool {
    generation == mesh_core_resources::resource_revision()
}

pub(crate) fn checked_pixel_bytes(
    width: u32,
    height: u32,
    bytes_per_pixel: usize,
) -> Option<usize> {
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)
        .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
}

pub(crate) fn rgba_residency_bytes(image: &skia_safe::Image) -> usize {
    let (mut width, mut height) = (image.width() as usize, image.height() as usize);
    let mut bytes = width * height * 4;
    if image.has_mipmaps() {
        while width > 1 || height > 1 {
            width = (width / 2).max(1);
            height = (height / 2).max(1);
            bytes += width * height * 4;
        }
    }
    bytes
}

/// Drain completed file-icon raster jobs and report whether any cache entries
/// became available for the next paint.
pub fn poll_icon_raster_jobs() -> bool {
    icon::poll_icon_raster_jobs()
}

/// Drain completed semantic icon-resolution jobs and report whether a target
/// became available for the next paint.
pub fn poll_icon_resolution_jobs() -> bool {
    icon::poll_icon_resolution_jobs()
}

/// Report whether semantic icon lookup is still in flight.
pub fn icon_resolution_jobs_pending() -> bool {
    icon::icon_resolution_jobs_pending()
}

/// Report whether a file-icon raster job is still in flight. The shell uses
/// this to keep its scheduler polling without blocking the paint thread.
pub fn icon_raster_jobs_pending() -> bool {
    icon::icon_raster_jobs_pending()
}

/// Drain completed font-glyph raster jobs and report whether any cache entries
/// became available for the next paint.
pub fn poll_glyph_raster_jobs() -> bool {
    glyph::poll_glyph_raster_jobs()
}

/// Report whether a font-glyph raster job is still in flight.
pub fn glyph_raster_jobs_pending() -> bool {
    glyph::glyph_raster_jobs_pending()
}

/// Drain completed source-image decode jobs and report whether an image became
/// available for the next paint.
pub fn poll_image_decode_jobs() -> bool {
    icon::poll_image_decode_jobs()
}

/// Report whether a source-image decode is still in flight.
pub fn image_decode_jobs_pending() -> bool {
    icon::image_decode_jobs_pending()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PaintCommandClass {
    Primitive,
    Text,
    Icon,
    Control,
    Scrollbar,
}

impl PaintCommandClass {
    pub const ALL: [Self; 5] = [
        Self::Primitive,
        Self::Text,
        Self::Icon,
        Self::Control,
        Self::Scrollbar,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Primitive => "primitive",
            Self::Text => "text",
            Self::Icon => "icon",
            Self::Control => "control",
            Self::Scrollbar => "scrollbar",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaintCommandClassMetrics {
    pub command_count: u64,
    pub elapsed_micros: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaintCommandAttribution {
    classes: [PaintCommandClassMetrics; 5],
}

impl PaintCommandAttribution {
    pub fn get(&self, class: PaintCommandClass) -> PaintCommandClassMetrics {
        self.classes[class as usize]
    }

    pub(crate) fn record(
        &mut self,
        class: PaintCommandClass,
        command_count: u64,
        elapsed: std::time::Duration,
    ) {
        let metrics = &mut self.classes[class as usize];
        metrics.command_count = metrics.command_count.saturating_add(command_count);
        metrics.elapsed_micros = metrics
            .elapsed_micros
            .saturating_add(elapsed.as_micros().min(u128::from(u64::MAX)) as u64);
    }

    pub fn merge(&mut self, other: Self) {
        for class in PaintCommandClass::ALL {
            let current = &mut self.classes[class as usize];
            let next = other.classes[class as usize];
            current.command_count = current.command_count.saturating_add(next.command_count);
            current.elapsed_micros = current.elapsed_micros.saturating_add(next.elapsed_micros);
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaintProfilingMetrics {
    pub backdrop_cache: BackdropCacheMetrics,
    pub text: TextCacheMetrics,
    pub command_attribution: PaintCommandAttribution,
    pub traversal_micros: u64,
    pub icon_image_raster_micros: u64,
    pub glyph_cache_hits: u64,
    pub glyph_cache_misses: u64,
    pub glyph_cache_entries: u64,
    pub glyph_cache_capacity: u64,
    pub font_bytes_cache_hits: u64,
    pub font_bytes_cache_misses: u64,
    pub font_bytes_cache_entries: u64,
    pub font_bytes_cache_capacity: u64,
    pub skia_glyph_cache_hits: u64,
    pub skia_glyph_cache_misses: u64,
    pub skia_glyph_cache_entries: u64,
    pub skia_glyph_cache_capacity: u64,
    pub raster_cache_hits: u64,
    pub raster_cache_misses: u64,
    pub raster_cache_bypasses: u64,
    pub raster_cache_opaque_hits: u64,
    pub raster_cache_translucent_hits: u64,
}

thread_local! {
    static CONTEXT_RENDERER: RefCell<FrontendRenderEngine> = RefCell::new(FrontendRenderEngine::new());
    static FRONTEND_RENDERER: RefCell<FrontendRenderEngine> = RefCell::new(FrontendRenderEngine::new());
    static BACKDROP_BLUR_POLICY: Cell<BackdropBlurPolicy> = const { Cell::new(BackdropBlurPolicy::CompositorRegion) };
}

/// Set how the painter spends its blur budget on this thread's renderer.
/// The shell calls this when settings load or change, so `filter: blur()`
/// layers and blurred shadows follow the user's quality choice.
pub fn set_blur_quality(quality: BlurQuality) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_blur_quality(quality);
    });
}

/// The blur quality the next paint on this thread will use.
pub fn blur_quality() -> BlurQuality {
    FRONTEND_RENDERER.with(|engine| engine.borrow().blur_quality())
}

/// Select the presentation policy used when retained display lists are built
/// and painted on this thread. The shell updates it from negotiated backend
/// capabilities before component rendering begins.
pub fn set_backdrop_blur_policy(policy: BackdropBlurPolicy) {
    BACKDROP_BLUR_POLICY.with(|current| current.set(policy));
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_backdrop_blur_policy(policy);
    });
}

pub fn backdrop_blur_policy() -> BackdropBlurPolicy {
    BACKDROP_BLUR_POLICY.with(Cell::get)
}

/// Place the next surface paint on its output for `backdrop-filter:
/// refract()`. The shell sets this per surface before painting it.
pub fn set_backdrop_frame(frame: BackdropFrame) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_backdrop_frame(frame);
    });
}

/// Whether the active paint backend can realize the in-surface backdrop
/// fallback selected when the presentation compositor has no blur region.
pub fn paint_backend_supports_backdrop_blur() -> bool {
    FRONTEND_RENDERER.with(|engine| engine.borrow().paint_backend_supports_backdrop_blur())
}

/// Install the prepared host and bundled font database on this thread's text
/// renderer. Resource preparation owns font file reads; painting only gets a
/// parsed database and never reopens module assets.
pub fn set_font_database(database: fontdb::Database) {
    SharedTextMeasurer.set_font_database(database);
}

/// Set the aliases for the frontend currently being painted. The renderer
/// keeps the aliases thread-local because each component may declare a
/// different font-pack chain and override policy.
pub fn set_font_aliases(aliases: BTreeMap<String, String>) {
    SharedTextMeasurer.set_font_aliases(aliases.into_iter().collect());
}

/// [`set_font_aliases`] for a map the caller retains across frames.
pub fn set_shared_font_aliases(aliases: &std::collections::HashMap<String, String>) {
    SharedTextMeasurer.set_shared_font_aliases(aliases);
}

/// Set the chrome used by the next tooltip paint on this thread's renderer.
/// The shell calls this from its paint path so tooltips follow the active
/// theme's `tooltip {}` rule.
pub fn set_tooltip_paint_style(style: TooltipPaintStyle) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_tooltip_style(style);
    });
}

/// Set the opacity used by the next tooltip paint on this thread's renderer.
/// The shell calls this to animate tooltip fade-in.
pub fn set_tooltip_paint_opacity(opacity: f32) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_tooltip_opacity(opacity);
    });
}

/// Set the font family used by the next tooltip paint on this thread's
/// renderer. Tooltip text is an overlay rather than a display-list node, so
/// the shell passes the active typography token through this render setting.
pub fn set_tooltip_paint_font_family(family: impl Into<String>) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_tooltip_font_family(family);
    });
}

/// When `centered` is true the next tooltip paint treats its X coordinate as
/// the horizontal center of the tooltip box rather than the left edge.
/// The shell sets this for element-anchored placements (bottom/top) so the
/// tooltip is centered under or over the hovered element.
pub fn set_tooltip_center_x(centered: bool) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_tooltip_center_x(centered);
    });
}

/// Set the tooltip box scale for the next tooltip paint (1.0 = resting
/// size). The shell samples the theme-CSS tooltip enter animation and pushes
/// the current frame's scale here; the box is drawn centered inside its final
/// rect so it expands outward from the middle.
pub fn set_tooltip_paint_scale(scale: f32) {
    FRONTEND_RENDERER.with(|engine| {
        engine.borrow().set_tooltip_scale(scale);
    });
}

pub fn paint_frontend_tree(
    tree: &mesh_core_elements::WidgetNode,
    buffer: &mut PixelBuffer,
    scale: f32,
    tooltip: Option<(&str, f32, f32)>,
) {
    paint_frontend_tree_at(tree, buffer, scale, 0.0, 0.0, tooltip);
}

pub fn paint_frontend_tree_at(
    tree: &mesh_core_elements::WidgetNode,
    buffer: &mut PixelBuffer,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    tooltip: Option<(&str, f32, f32)>,
) {
    paint_frontend_tree_at_for_module(tree, buffer, scale, offset_x, offset_y, tooltip, None);
}

/// Paint a frontend tree, telling the icon resolver which module owns the
/// tree. Lets the painter consult per-module icon bindings (preferred pack,
/// declared mappings, user overrides) before falling back to shell-wide
/// defaults. Pass `None` for `module_id` to use the legacy shell-wide
/// resolution path.
pub fn paint_frontend_tree_at_for_module(
    tree: &mesh_core_elements::WidgetNode,
    buffer: &mut PixelBuffer,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
) {
    let _ = paint_frontend_tree_at_for_module_with_text_metrics(
        tree, buffer, scale, offset_x, offset_y, tooltip, module_id,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_frontend_tree_at_for_module_with_text_metrics(
    tree: &mesh_core_elements::WidgetNode,
    buffer: &mut PixelBuffer,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
) -> TextCacheMetrics {
    FRONTEND_RENDERER.with(|engine| {
        let engine = engine.borrow();
        profiling::reset_raster_metrics();
        engine.reset_text_cache_metrics();
        engine.render_tree_at_for_module(tree, buffer, scale, offset_x, offset_y, module_id);
        if let Some((tooltip_text, x, y)) = tooltip {
            engine.render_tooltip(tooltip_text, x + offset_x, y + offset_y, buffer, scale);
        }
        engine.text_cache_metrics()
    })
}

#[allow(clippy::too_many_arguments)]
pub fn paint_frontend_tree_at_for_module_with_text_metrics_clipped(
    tree: &mesh_core_elements::WidgetNode,
    buffer: &mut PixelBuffer,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    clip: (u32, u32, u32, u32),
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
) -> TextCacheMetrics {
    FRONTEND_RENDERER.with(|engine| {
        let engine = engine.borrow();
        profiling::reset_raster_metrics();
        engine.reset_text_cache_metrics();
        engine.render_tree_at_for_module_clipped(
            tree, buffer, scale, offset_x, offset_y, clip, module_id,
        );
        if let Some((tooltip_text, x, y)) = tooltip {
            engine.render_tooltip_clipped(
                tooltip_text,
                x + offset_x,
                y + offset_y,
                buffer,
                scale,
                Some(clip),
            );
        }
        engine.text_cache_metrics()
    })
}

#[allow(clippy::too_many_arguments)]
pub fn paint_frontend_tree_at_for_module_with_text_metrics_clipped_filtered(
    tree: &mesh_core_elements::WidgetNode,
    buffer: &mut PixelBuffer,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
    clip: (u32, u32, u32, u32),
    paint_nodes: &HashSet<NodeId>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
) -> TextCacheMetrics {
    FRONTEND_RENDERER.with(|engine| {
        let engine = engine.borrow();
        profiling::reset_raster_metrics();
        engine.reset_text_cache_metrics();
        engine.render_tree_at_for_module_clipped_filtered(
            tree,
            buffer,
            scale,
            offset_x,
            offset_y,
            clip,
            paint_nodes,
            module_id,
        );
        if let Some((tooltip_text, x, y)) = tooltip {
            engine.render_tooltip_clipped(
                tooltip_text,
                x + offset_x,
                y + offset_y,
                buffer,
                scale,
                Some(clip),
            );
        }
        engine.text_cache_metrics()
    })
}

pub fn paint_display_list_for_module_with_profiling_metrics(
    commands: &[DisplayPaintCommand],
    buffer: &mut PixelBuffer,
    scale: f32,
    clip: Option<(u32, u32, u32, u32)>,
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
) -> PaintProfilingMetrics {
    FRONTEND_RENDERER.with(|engine| {
        let engine = engine.borrow();
        let previous_backdrop = buffer.backdrop_cache_metrics();
        profiling::reset_raster_metrics();
        engine.reset_text_cache_metrics();
        let traversal_started = std::time::Instant::now();
        engine.render_display_list_for_module(
            commands,
            buffer,
            scale,
            clip,
            paint_nodes,
            module_id,
        );
        let traversal_micros = traversal_started
            .elapsed()
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        if let Some((tooltip_text, x, y)) = tooltip {
            engine.render_tooltip_clipped(tooltip_text, x, y, buffer, scale, clip);
        }
        let raster = profiling::raster_metrics();
        PaintProfilingMetrics {
            backdrop_cache: buffer.backdrop_cache_metrics().since(previous_backdrop),
            text: engine.text_cache_metrics(),
            command_attribution: PaintCommandAttribution::default(),
            traversal_micros,
            icon_image_raster_micros: raster.icon_image_raster_micros,
            glyph_cache_hits: raster.glyph_cache_hits,
            glyph_cache_misses: raster.glyph_cache_misses,
            glyph_cache_entries: raster.glyph_cache_entries,
            glyph_cache_capacity: raster.glyph_cache_capacity,
            font_bytes_cache_hits: raster.font_bytes_cache_hits,
            font_bytes_cache_misses: raster.font_bytes_cache_misses,
            font_bytes_cache_entries: raster.font_bytes_cache_entries,
            font_bytes_cache_capacity: raster.font_bytes_cache_capacity,
            skia_glyph_cache_hits: raster.skia_glyph_cache_hits,
            skia_glyph_cache_misses: raster.skia_glyph_cache_misses,
            skia_glyph_cache_entries: raster.skia_glyph_cache_entries,
            skia_glyph_cache_capacity: raster.skia_glyph_cache_capacity,
            raster_cache_hits: raster.raster_cache_hits,
            raster_cache_misses: raster.raster_cache_misses,
            raster_cache_bypasses: raster.raster_cache_bypasses,
            raster_cache_opaque_hits: raster.raster_cache_opaque_hits,
            raster_cache_translucent_hits: raster.raster_cache_translucent_hits,
        }
    })
}

pub fn paint_selected_display_list_for_module_with_profiling_metrics(
    commands: &SelectedDisplayListPaint<'_>,
    buffer: &mut PixelBuffer,
    scale: f32,
    clip: Option<(u32, u32, u32, u32)>,
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
) -> PaintProfilingMetrics {
    paint_selected_display_list_for_module_with_profiling_metrics_and_attribution(
        commands,
        buffer,
        scale,
        clip,
        paint_nodes,
        tooltip,
        module_id,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn paint_selected_display_list_for_module_with_profiling_metrics_and_attribution(
    commands: &SelectedDisplayListPaint<'_>,
    buffer: &mut PixelBuffer,
    scale: f32,
    clip: Option<(u32, u32, u32, u32)>,
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
    collect_command_attribution: bool,
) -> PaintProfilingMetrics {
    paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session(
        commands,
        &mut PixelCanvasSession::new(buffer),
        scale,
        clip,
        paint_nodes,
        tooltip,
        module_id,
        collect_command_attribution,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session(
    commands: &SelectedDisplayListPaint<'_>,
    session: &mut PixelCanvasSession<'_>,
    scale: f32,
    clip: Option<(u32, u32, u32, u32)>,
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
    collect_command_attribution: bool,
) -> PaintProfilingMetrics {
    paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session_with_context(commands, session, scale, clip, paint_nodes, tooltip, module_id, collect_command_attribution, None)
}

pub fn paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session_with_context(
    commands: &SelectedDisplayListPaint<'_>,
    session: &mut PixelCanvasSession<'_>,
    scale: f32,
    clip: Option<(u32, u32, u32, u32)>,
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
    collect_command_attribution: bool,
    context: Option<&crate::PaintContext>,
) -> PaintProfilingMetrics {
    with_paint_engine(context, |engine| {
        let previous_backdrop = session.backdrop_cache_metrics();
        profiling::reset_raster_metrics();
        engine.reset_text_cache_metrics();
        let traversal_started = std::time::Instant::now();
        let command_attribution = if collect_command_attribution {
            engine.render_selected_display_list_for_module_with_attribution_in_session(
                commands,
                session,
                scale,
                clip,
                paint_nodes,
                module_id,
            )
        } else {
            engine.render_selected_display_list_for_module_in_session(
                commands,
                session,
                scale,
                clip,
                paint_nodes,
                module_id,
            );
            PaintCommandAttribution::default()
        };
        let traversal_micros = traversal_started
            .elapsed()
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        if let Some((tooltip_text, x, y)) = tooltip {
            engine.render_tooltip_clipped_in_session(tooltip_text, x, y, session, scale, clip);
        }
        let raster = profiling::raster_metrics();
        PaintProfilingMetrics {
            backdrop_cache: session.backdrop_cache_metrics().since(previous_backdrop),
            text: engine.text_cache_metrics(),
            command_attribution,
            traversal_micros,
            icon_image_raster_micros: raster.icon_image_raster_micros,
            glyph_cache_hits: raster.glyph_cache_hits,
            glyph_cache_misses: raster.glyph_cache_misses,
            glyph_cache_entries: raster.glyph_cache_entries,
            glyph_cache_capacity: raster.glyph_cache_capacity,
            font_bytes_cache_hits: raster.font_bytes_cache_hits,
            font_bytes_cache_misses: raster.font_bytes_cache_misses,
            font_bytes_cache_entries: raster.font_bytes_cache_entries,
            font_bytes_cache_capacity: raster.font_bytes_cache_capacity,
            skia_glyph_cache_hits: raster.skia_glyph_cache_hits,
            skia_glyph_cache_misses: raster.skia_glyph_cache_misses,
            skia_glyph_cache_entries: raster.skia_glyph_cache_entries,
            skia_glyph_cache_capacity: raster.skia_glyph_cache_capacity,
            raster_cache_hits: raster.raster_cache_hits,
            raster_cache_misses: raster.raster_cache_misses,
            raster_cache_bypasses: raster.raster_cache_bypasses,
            raster_cache_opaque_hits: raster.raster_cache_opaque_hits,
            raster_cache_translucent_hits: raster.raster_cache_translucent_hits,
        }
    })
}

/// [`paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session`]
/// on a CPU buffer.
#[allow(clippy::too_many_arguments)]
pub fn paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution(
    commands: &SelectedDisplayListPaint<'_>,
    buffer: &mut PixelBuffer,
    scale: f32,
    clips: &[(u32, u32, u32, u32)],
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
    collect_command_attribution: bool,
) -> PaintProfilingMetrics {
    paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session(
        commands,
        &mut PixelCanvasSession::new(buffer),
        scale,
        clips,
        paint_nodes,
        tooltip,
        module_id,
        collect_command_attribution,
    )
}

/// Paint a selected display list through several damage clips while sharing
/// one profiling reset and canvas session, on a raster or GPU target.
///
/// The one-clip case deliberately uses the established single-region path.
/// Disjoint clips use the command-major fast path. Overlapping clips preserve
/// the established region-major replay order while still sharing the session.
#[allow(clippy::too_many_arguments)]
pub fn paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session(
    commands: &SelectedDisplayListPaint<'_>,
    session: &mut PixelCanvasSession<'_>,
    scale: f32,
    clips: &[(u32, u32, u32, u32)],
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
    collect_command_attribution: bool,
) -> PaintProfilingMetrics {
    paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session_with_context(commands, session, scale, clips, paint_nodes, tooltip, module_id, collect_command_attribution, None)
}

pub fn paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session_with_context(
    commands: &SelectedDisplayListPaint<'_>,
    session: &mut PixelCanvasSession<'_>,
    scale: f32,
    clips: &[(u32, u32, u32, u32)],
    paint_nodes: Option<&HashSet<NodeId>>,
    tooltip: Option<(&str, f32, f32)>,
    module_id: Option<&str>,
    collect_command_attribution: bool,
    context: Option<&crate::PaintContext>,
) -> PaintProfilingMetrics {
    if clips.len() == 1 {
        return paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session_with_context(
            commands,
            session,
            scale,
            clips.first().copied(),
            paint_nodes,
            tooltip,
            module_id,
            collect_command_attribution,
            context,
        );
    }
    if clips.is_empty() {
        return PaintProfilingMetrics::default();
    }

    with_paint_engine(context, |engine| {
        let previous_backdrop = session.backdrop_cache_metrics();
        profiling::reset_raster_metrics();
        engine.reset_text_cache_metrics();
        let traversal_started = std::time::Instant::now();
        let command_attribution = if collect_command_attribution {
            engine.render_selected_display_list_regions_for_module_with_attribution_in_session(
                commands,
                session,
                scale,
                clips,
                paint_nodes,
                module_id,
            )
        } else {
            engine.render_selected_display_list_regions_for_module_in_session(
                commands,
                session,
                scale,
                clips,
                paint_nodes,
                module_id,
            );
            PaintCommandAttribution::default()
        };
        let traversal_micros = traversal_started
            .elapsed()
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        if let Some((tooltip_text, x, y)) = tooltip {
            for &clip in clips {
                engine.render_tooltip_clipped_in_session(
                    tooltip_text,
                    x,
                    y,
                    session,
                    scale,
                    Some(clip),
                );
            }
        }
        let raster = profiling::raster_metrics();
        PaintProfilingMetrics {
            backdrop_cache: session.backdrop_cache_metrics().since(previous_backdrop),
            text: engine.text_cache_metrics(),
            command_attribution,
            traversal_micros,
            icon_image_raster_micros: raster.icon_image_raster_micros,
            glyph_cache_hits: raster.glyph_cache_hits,
            glyph_cache_misses: raster.glyph_cache_misses,
            glyph_cache_entries: raster.glyph_cache_entries,
            glyph_cache_capacity: raster.glyph_cache_capacity,
            font_bytes_cache_hits: raster.font_bytes_cache_hits,
            font_bytes_cache_misses: raster.font_bytes_cache_misses,
            font_bytes_cache_entries: raster.font_bytes_cache_entries,
            font_bytes_cache_capacity: raster.font_bytes_cache_capacity,
            skia_glyph_cache_hits: raster.skia_glyph_cache_hits,
            skia_glyph_cache_misses: raster.skia_glyph_cache_misses,
            skia_glyph_cache_entries: raster.skia_glyph_cache_entries,
            skia_glyph_cache_capacity: raster.skia_glyph_cache_capacity,
            raster_cache_hits: raster.raster_cache_hits,
            raster_cache_misses: raster.raster_cache_misses,
            raster_cache_bypasses: raster.raster_cache_bypasses,
            raster_cache_opaque_hits: raster.raster_cache_opaque_hits,
            raster_cache_translucent_hits: raster.raster_cache_translucent_hits,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_generation_gate_accepts_current_and_rejects_future_work() {
        let current = mesh_core_resources::resource_revision();
        assert!(resource_generation_is_current(current));
        assert!(!resource_generation_is_current(current.saturating_add(1)));
    }

    #[test]
    fn tooltip_overlay_does_not_dominate_paint_traversal_metric() {
        let mut without_tooltip_buffer = PixelBuffer::new(1024, 160);
        let without_tooltip = paint_display_list_for_module_with_profiling_metrics(
            &[],
            &mut without_tooltip_buffer,
            1.0,
            None,
            None,
            None,
            None,
        );

        let tooltip = "phase26 retained traversal proof ".repeat(256);
        let mut with_tooltip_buffer = PixelBuffer::new(1024, 160);
        let with_tooltip = paint_display_list_for_module_with_profiling_metrics(
            &[],
            &mut with_tooltip_buffer,
            1.0,
            None,
            None,
            Some((&tooltip, 12.0, 18.0)),
            None,
        );

        assert!(
            with_tooltip.text.shaping_micros > 0,
            "tooltip render should exercise text shaping on a cache miss"
        );

        let baseline = without_tooltip.traversal_micros.max(1);
        let allowed_growth = baseline.saturating_mul(10).saturating_add(100);
        assert!(
            with_tooltip.traversal_micros <= allowed_growth,
            "tooltip overlay work should not be counted inside paint_traversal: baseline={}us with_tooltip={}us",
            without_tooltip.traversal_micros,
            with_tooltip.traversal_micros
        );
    }
}

/// Paints key caps for `hints` after the display list, into the same session
/// and clip as the frame, so it works on CPU and GPU canvases alike.
pub fn paint_key_hints_in_session(
    hints: &[KeyHint],
    corner: KeyHintCorner,
    session: &mut PixelCanvasSession<'_>,
    scale: f32,
    clip: Option<(u32, u32, u32, u32)>,
    context: Option<&crate::PaintContext>,
) {
    with_paint_engine(context, |engine| {
        engine.render_key_hints_in_session(hints, corner, session, scale, clip);
    });
}

fn with_paint_engine<R>(
    context: Option<&crate::PaintContext>,
    paint: impl FnOnce(&FrontendRenderEngine) -> R,
) -> R {
    if let Some(context) = context {
        CONTEXT_RENDERER.with(|engine| {
            let engine = engine.borrow();
            engine.apply_context(context);
            paint(&engine)
        })
    } else {
        FRONTEND_RENDERER.with(|engine| paint(&engine.borrow()))
    }
}

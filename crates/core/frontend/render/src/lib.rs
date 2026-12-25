#![allow(clippy::too_many_arguments)]

mod device_damage;
pub mod display_list;
mod fractional_scale;
#[cfg(feature = "renderer-gpu")]
pub mod gpu;
pub mod library_adapters;
mod paint_context;
mod paint_input;
pub use paint_context::PaintContext;
pub mod prepared_scene;
pub mod scene_thread;
mod shape_geometry;

#[cfg(feature = "renderer-parley")]
mod parley_adapter;

#[cfg(feature = "renderer-anyrender")]
mod anyrender_adapter;

mod accesskit_adapter;

pub mod proof;
pub mod render_object;
pub mod surface;

pub use accesskit::{Action as AccessKitAction, TreeUpdate as AccessKitTreeUpdate};
pub use accesskit_adapter::{
    ACCESSIBILITY_WINDOW_NODE, AccessKitTreePublisher, PromotedSubtree, SemanticSource,
};
pub use device_damage::{DeviceDamage, MAX_DEVICE_DAMAGE_RECTS};
pub use display_list::{
    BackdropBlurPolicy, DamageRect, DisplayBatchBarrierCounts, DisplayListClip, DisplayListMetrics,
    DisplayListRepaintPolicy, DisplayPaintCommand, DisplayPaintCommandKind, FramePaintDamage,
    FramePaintEffects, FramePaintInputs, FramePaintPlan, FramePaintReplay, FramePaintReplaySpan,
    FramePaintTopology, FramePaintTransform, PaintSpanSequence, RetainedDisplayList,
    SelectedDisplayListPaint, backdrop_read_extent, backdrop_source_covers,
};
pub use fractional_scale::{DeviceRect, FractionalScale};
pub use shape_geometry::rounded_rect_region_bands;
pub use library_adapters::{
    CURRENT_RENDERER_AUTHORITY, RendererLibraryStatus, renderer_library_rollback_authority,
    renderer_library_statuses,
};
pub use paint_input::paint_variables_fingerprint;
pub use proof::{
    FocusedAccessKitUpdate, FocusedAccessibilityEvidence, FocusedDirtyEvidence,
    FocusedProofDiagnostic, FocusedProofNode, FocusedProofSnapshot, build_accesskit_update,
    build_focused_proof_snapshot,
};
pub use render_object::{RenderObjectDirtySummary, RenderObjectFingerprint, RenderObjectTree};
pub use surface::{
    BackdropFrame, BlurQuality, CrossfadeSnapshot, DebugOverlay, DebugOverlayRestore, DebugPerfHudSnapshot,
    FrontendRenderEngine, GlyphAxes, KeyHint, KeyHintCorner, paint_key_hints_in_session, MAX_BLUR_PASSES, PaintCommandAttribution, PaintCommandClass,
    PaintCommandClassMetrics, PaintProfilingMetrics, PainterBackendSnapshot,
    PainterCapabilitySnapshot, PainterDiagnosticSnapshot, PixelBuffer, PixelCanvasSession,
    RasterCanvas, RasterMetrics, RasterReplay, ResourcePaintConsumer, ResourcePaintScope,
    SharedTextMeasurer, SurfaceCanvas, TextCacheMetrics, TextRenderer, TooltipPaintStyle,
    backdrop_blur_policy, blur_quality, glyph_raster_jobs_pending, has_backdrop_image,
    icon_raster_jobs_pending, icon_resolution_jobs_pending, image_decode_jobs_pending,
    paint_backend_supports_backdrop_blur, paint_display_list_for_module_with_profiling_metrics,
    paint_frontend_tree, paint_frontend_tree_at, paint_frontend_tree_at_for_module,
    paint_frontend_tree_at_for_module_with_text_metrics,
    paint_frontend_tree_at_for_module_with_text_metrics_clipped,
    paint_frontend_tree_at_for_module_with_text_metrics_clipped_filtered,
    paint_selected_display_list_for_module_with_profiling_metrics,
    paint_selected_display_list_for_module_with_profiling_metrics_and_attribution,
    paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session,
    paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution,
    paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session,
    poll_glyph_raster_jobs, poll_icon_raster_jobs, poll_icon_resolution_jobs,
    poll_image_decode_jobs, resource_completion_waker_installed, set_backdrop_blur_policy,
    release_backdrop_source_pixels, release_unreferenced_effect_rasters, release_unreferenced_images, release_unused_fonts, set_backdrop_frame, set_backdrop_image, prepare_backdrop_image, install_backdrop_image, install_font_metrics, PreparedBackdropImage, set_blur_quality, set_font_aliases, set_font_database, set_shared_font_aliases,
    set_resource_completion_waker, set_tooltip_center_x, set_tooltip_paint_font_family,
    set_tooltip_paint_opacity, set_tooltip_paint_scale, set_tooltip_paint_style,
};

/// Serializes tests that touch process-wide resource state: the global
/// resource revision and the icon/image worker queues and caches. A revision
/// bump from a parallel test makes an in-flight worker result stale, so the
/// worker test sees nothing published.
#[cfg(test)]
pub(crate) fn resource_state_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) fn isolate_resource_state_test(test_name: &str) -> bool {
    const CHILD_TEST: &str = "MESH_RESOURCE_STATE_TEST_CHILD";
    if std::env::var(CHILD_TEST).as_deref() == Ok(test_name) {
        return false;
    }

    // Parallel painters share resource revisions, queues and admission budgets
    // without taking the test lock, so state-sensitive tests need a process boundary.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(CHILD_TEST, test_name)
        .status()
        .expect("run resource state test in a child process");
    assert!(
        status.success(),
        "isolated test {test_name} failed: {status}"
    );
    true
}

pub use surface::{
    paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session_with_context,
    paint_selected_display_list_regions_for_module_with_profiling_metrics_and_attribution_in_session_with_context,
};

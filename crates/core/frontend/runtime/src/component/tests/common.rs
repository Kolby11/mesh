pub(super) use crate::component::testing::*;

/// Turn on reduced motion, so layout changes land at once. Parity tests that
/// compare a retained frame with a fresh build use it to compare final states.
pub(super) fn reduce_motion(component: &mut crate::component::FrontendSurfaceComponent) {
    std::sync::Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion": {"reduced": true}}));
    component.motion_policy.reduced_motion = true;
}

/// Repeat `paint` until every icon, glyph and image it asked for has been
/// published and painted, so later frames differ only by what the test does.
/// `paint` must repaint even when the component has nothing dirty.
pub(super) fn paint_until_resources_settle(mut paint: impl FnMut()) {
    let resources = mesh_core_render::ResourcePaintConsumer::with_pending_tracking();
    let _scope = resources.enter();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        paint();
        mesh_core_render::poll_icon_resolution_jobs();
        mesh_core_render::poll_icon_raster_jobs();
        mesh_core_render::poll_glyph_raster_jobs();
        mesh_core_render::poll_image_decode_jobs();
        if resources.pending_requests() == Some(0) && !resources.take_ready() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "painted resources never settled"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

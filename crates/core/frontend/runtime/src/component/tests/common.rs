pub(super) use crate::component::testing::*;

/// Turn on reduced motion, so layout changes land at once. Parity tests that
/// compare a retained frame with a fresh build use it to compare final states.
pub(super) fn reduce_motion(component: &mut crate::component::FrontendSurfaceComponent) {
    std::sync::Arc::make_mut(&mut component.settings)
        .set_namespace("shell", serde_json::json!({"motion": {"reduced": true}}));
    component.motion_policy.reduced_motion = true;
}

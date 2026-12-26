use super::backend::{SurfaceEntry, WaylandRole};
use super::*;
use crate::SessionLockStatus;

wayland_client::delegate_noop!(State: ZwpIdleInhibitManagerV1);
wayland_client::delegate_noop!(State: ZwpIdleInhibitorV1);

impl SurfaceEntry {
    pub(super) fn inhibit_idle(
        &mut self,
        manager: Option<&ZwpIdleInhibitManagerV1>,
        qh: &QueueHandle<State>,
    ) {
        // A compositor can ignore hidden or occluded surfaces. Give each
        // mapped root its own inhibitor so crossing outputs or hiding a bar
        // never strands the request on an invisible surface.
        if self.idle_inhibitor.is_none()
            && self.surface_generation().buffer != 0
            && matches!(self.role, WaylandRole::Layer(_) | WaylandRole::Window(_))
            && let Some(manager) = manager
        {
            self.idle_inhibitor = Some(manager.create_inhibitor(self.wl_surface(), qh, ()));
        }
    }
}

impl WaylandSurfaceBackend {
    pub(crate) fn idle_inhibition_supported(&self) -> bool {
        self.state.idle_inhibit_manager.is_some()
    }

    pub(crate) fn set_idle_inhibited(&mut self, enabled: bool) {
        let enabled = enabled
            && self.idle_inhibition_supported()
            && self.session_lock_status() == SessionLockStatus::Unlocked;
        if self.state.idle_inhibition_enabled == enabled {
            return;
        }
        self.state.idle_inhibition_enabled = enabled;
        for entry in self.state.surfaces.values_mut() {
            if enabled {
                entry.inhibit_idle(self.state.idle_inhibit_manager.as_ref(), &self.state.qh);
            } else if let Some(inhibitor) = entry.idle_inhibitor.take() {
                inhibitor.destroy();
            }
        }
    }
}

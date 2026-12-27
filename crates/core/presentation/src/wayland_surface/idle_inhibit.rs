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

    pub(super) fn renew_idle_inhibitor(
        &mut self,
        manager: Option<&ZwpIdleInhibitManagerV1>,
        qh: &QueueHandle<State>,
    ) {
        if let (Some(manager), Some(previous)) = (manager, self.idle_inhibitor.as_ref()) {
            // Overlap requests so renewal cannot expose a pending timeout.
            let replacement = manager.create_inhibitor(self.wl_surface(), qh, ());
            previous.destroy();
            self.idle_inhibitor = Some(replacement);
        } else {
            self.inhibit_idle(manager, qh);
        }
    }
}

struct InhibitionCheck(state::SeatId);

impl State {
    pub(super) fn ensure_inhibition_check(&mut self, seat: &wl_seat::WlSeat) {
        if self.idle_inhibition_enabled
            && let Some(notifier) = self.idle_notifier.as_ref()
            && !self.inhibition_checks.contains_key(&seat.id())
        {
            // Unlike the animation-idle signal, this one must respect
            // inhibitors. A working request produces no events or wakeups.
            let check =
                notifier.get_idle_notification(1000, seat, &self.qh, InhibitionCheck(seat.id()));
            self.inhibition_checks.insert(seat.id(), check);
        }
    }

    pub(super) fn recover_idle_inhibition(
        &mut self,
        seat: &state::SeatId,
        check: &ExtIdleNotificationV1,
    ) {
        if !self.idle_inhibition_enabled
            || self.session_lock.status != SessionLockStatus::Unlocked
            || self.inhibition_checks.get(seat) != Some(check)
        {
            return;
        }
        // Hyprland resets obeying timers even when a hidden layer is
        // ineligible. Repeated retries could otherwise keep resetting idle.
        if self
            .last_inhibition_retry
            .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
        {
            return;
        }
        self.last_inhibition_retry = Some(Instant::now());
        tracing::debug!("renewing idle inhibitors after an unexpected compositor idle event");
        for entry in self.surfaces.values_mut() {
            entry.renew_idle_inhibitor(self.idle_inhibit_manager.as_ref(), &self.qh);
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, InhibitionCheck> for State {
    fn event(
        state: &mut Self,
        check: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        seat: &InhibitionCheck,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, ext_idle_notification_v1::Event::Idled) {
            state.recover_idle_inhibition(&seat.0, check);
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
        self.state.last_inhibition_retry = None;
        if enabled {
            for seat in self.state.seat_state.seats().collect::<Vec<_>>() {
                self.state.ensure_inhibition_check(&seat);
            }
        } else {
            for (_, check) in self.state.inhibition_checks.drain() {
                check.destroy();
            }
        }
        for entry in self.state.surfaces.values_mut() {
            if enabled {
                entry.inhibit_idle(self.state.idle_inhibit_manager.as_ref(), &self.state.qh);
            } else if let Some(inhibitor) = entry.idle_inhibitor.take() {
                inhibitor.destroy();
            }
        }
    }
}

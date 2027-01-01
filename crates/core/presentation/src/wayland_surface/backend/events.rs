use super::*;

impl WaylandSurfaceBackend {
    pub fn pump(&mut self) -> Result<(), PresentationError> {
        self.flush_ready_popup_repositions()?;
        self.dispatch_available()?;
        self.flush_acknowledged_configures()?;
        self.release_expired_surface_focus_grab()
    }

    /// Flush all requests staged by this shell frame, then dispatch already
    /// available events once. Per-surface presentation intentionally does not
    /// progress the shared Wayland connection so independent surfaces can be
    /// prepared and painted before one outbound flush.
    pub fn finish_frame(&mut self) -> Result<(), PresentationError> {
        self.flush_ready_popup_repositions()?;
        self.state.sync_outside_dismissal_grab();
        self.flush_requests()?;
        self.dispatch_queued_events()?;
        self.flush_acknowledged_configures()?;
        self.release_expired_surface_focus_grab()
    }

    fn flush_ready_popup_repositions(&mut self) -> Result<(), PresentationError> {
        let ready_ids: Vec<String> = self
            .state
            .surfaces
            .iter()
            .filter_map(|(id, entry)| {
                let WaylandRole::Popup(role) = &entry.role else {
                    return None;
                };
                role.pending_reposition.as_ref()?;
                #[cfg(feature = "gpu")]
                if self.scene_in_flight(id) {
                    return None;
                }
                Some(id.clone())
            })
            .collect();
        for id in ready_ids {
            let config = self
                .state
                .surfaces
                .get_mut(&id)
                .and_then(|entry| match &mut entry.role {
                    WaylandRole::Popup(role) => role.pending_reposition.take(),
                    _ => None,
                });
            if let Some(config) = config {
                self.reposition_popup(&id, &config)?;
            }
        }
        Ok(())
    }

    fn flush_acknowledged_configures(&mut self) -> Result<(), PresentationError> {
        let ready_ids: Vec<String> = self
            .state
            .surfaces
            .iter()
            .filter_map(|(id, entry)| {
                if !entry.configured || !entry.pending_ack_commit {
                    return None;
                }
                #[cfg(feature = "gpu")]
                if self.scene_in_flight(id) {
                    return None;
                }
                Some(id.clone())
            })
            .collect();
        if ready_ids.is_empty() {
            return Ok(());
        }
        for id in ready_ids {
            if let Some(entry) = self.state.surfaces.get_mut(&id) {
                entry.wl_surface().commit();
                entry.pending_ack_commit = false;
            }
        }
        self.flush_requests()?;
        Ok(())
    }

    /// The next instant a held key is due to repeat, so the shell loop can
    /// sleep until then instead of waiting for an unrelated wakeup.
    pub fn next_keyboard_repeat_at(&self) -> Option<Instant> {
        self.state.next_keyboard_repeat_at()
    }

    pub fn next_focus_grab_deadline(&self) -> Option<Instant> {
        self.state.next_focus_grab_deadline()
    }

    pub fn poll_events(&mut self) -> Result<Vec<DevWindowEvent>, PresentationError> {
        self.dispatch_available()?;
        self.flush_acknowledged_configures()?;
        self.dispatched_since_input_poll = false;
        self.release_expired_surface_focus_grab()?;
        self.state.push_due_keyboard_repeats();
        self.state.queue_keyboard_left_dismissal();
        let events = std::mem::take(&mut self.state.events)
            .into_iter()
            .map(|queued| queued.event)
            .collect::<Vec<_>>();
        if !events.is_empty() {
            tracing::trace!(
                "[hover] layer_shell: draining {} input event(s)",
                events.len()
            );
        }
        Ok(events)
    }

    fn release_expired_surface_focus_grab(&mut self) -> Result<(), PresentationError> {
        let focused = self.state.settle_held_press();
        if self.state.release_expired_surface_focus_grab() || focused {
            self.flush_requests()?;
        }
        Ok(())
    }

    fn dispatch_queued_events(&mut self) -> Result<(), PresentationError> {
        match self.event_queue.dispatch_pending(&mut self.state) {
            Ok(count) => self.dispatched_since_input_poll |= count != 0,
            Err(error) => return Err(self.map_dispatch_error("dispatch", error)),
        }
        self.state.refresh_buffer_backpressure();
        Ok(())
    }

    pub(super) fn dispatch_available(&mut self) -> Result<(), PresentationError> {
        self.flush_requests()?;

        for _ in 0..32 {
            self.dispatch_queued_events()?;

            let Some(read_guard) = self.event_queue.prepare_read() else {
                continue;
            };

            let poll_result = {
                let fd = read_guard.connection_fd();
                let mut fds = [PollFd::new(
                    &fd,
                    PollFlags::IN | PollFlags::ERR | PollFlags::HUP,
                )];
                poll(&mut fds, 0).map(|ready| {
                    if ready == 0 {
                        None
                    } else {
                        Some(fds[0].revents())
                    }
                })
            };

            match poll_result {
                Ok(None) => {
                    drop(read_guard);
                    break;
                }
                Ok(Some(revents)) => {
                    if !revents.intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP) {
                        drop(read_guard);
                        break;
                    }

                    match read_guard.read() {
                        Ok(read_count) => {
                            tracing::trace!("read {read_count} Wayland event(s)");
                            if read_count == 0 {
                                return Err(self.connection_lost("read: Wayland connection closed"));
                            }
                        }
                        Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => break,
                        Err(err) => {
                            return Err(self.map_wayland_error("read", err));
                        }
                    }
                }
                Err(rustix::io::Errno::INTR) => {
                    drop(read_guard);
                    break;
                }
                Err(err) => {
                    drop(read_guard);
                    return Err(self.connection_lost(format!("poll: {err}")));
                }
            }
        }

        self.dispatch_queued_events()?;
        self.release_expired_surface_focus_grab()?;
        Ok(())
    }

    /// Block on the Wayland connection fd until `timeout` elapses or a wakeup occurs.
    ///
    /// Return immediately when dispatch has already queued work for the shell.
    /// Otherwise poll the connection alongside IPC and scene-worker wakeups.
    pub fn wait_for_events(
        &mut self,
        timeout: std::time::Duration,
        eventfd_fd: std::os::unix::io::BorrowedFd<'_>,
    ) -> Result<crate::WaitResult, crate::PresentationError> {
        use crate::{WaitReason, WaitResult};
        use rustix::io::read as eventfd_read;

        let flush_blocked = self.flush_requests()?;
        self.dispatch_queued_events()?;
        #[cfg(feature = "gpu")]
        self.poll_scene_completions();

        if std::mem::take(&mut self.dispatched_since_input_poll)
            || !self.state.events.is_empty()
            || !self.state.lifecycle_events.is_empty()
            || !self.state.close_requests.is_empty()
            || self.state.session_idle() != self.state.reported_session_idle
        {
            return Ok(WaitResult {
                reason: WaitReason::WaylandEvent,
            });
        }
        #[cfg(feature = "gpu")]
        if !self.scene_results.is_empty() {
            return Ok(WaitResult {
                reason: WaitReason::SceneComplete,
            });
        }

        // A `None` guard means events arrived between the dispatch above and
        // here; don't block, let the caller process them.
        let Some(read_guard) = self.event_queue.prepare_read() else {
            return Ok(WaitResult {
                reason: WaitReason::WaylandEvent,
            });
        };

        // Block on both Wayland and the shell eventfd. Backend/IPC work
        // must be able to interrupt long idle waits once the shell is no
        // longer clamped to a fixed 16ms loop cadence.
        let wayland_fd = read_guard.connection_fd();
        let ready_flags = PollFlags::IN | PollFlags::ERR | PollFlags::HUP;
        let wayland_flags = if flush_blocked {
            ready_flags | PollFlags::OUT
        } else {
            ready_flags
        };
        let mut fds = vec![
            PollFd::new(&wayland_fd, wayland_flags),
            PollFd::new(&eventfd_fd, ready_flags),
        ];
        #[cfg(feature = "gpu")]
        if let Some(scene_fd) = self.gpu.wake_fd() {
            fds.push(PollFd::new(scene_fd, ready_flags));
        }
        let scene_registered = fds.len() > 2;
        let timeout = match self.shortcuts.retry_deadline() {
            Some(deadline) => timeout.min(deadline.saturating_duration_since(Instant::now())),
            None => timeout,
        };
        let shortcut_read = self.shortcuts.prepare_read();
        let shortcut_index = shortcut_read.as_ref().map(|(guard, flags)| {
            fds.push(PollFd::from_borrowed_fd(guard.connection_fd(), *flags));
            fds.len() - 1
        });
        #[cfg(feature = "gpu")]
        let timeout = match self.scene_deadline() {
            Some(deadline) => timeout.min(deadline.saturating_duration_since(Instant::now())),
            None => timeout,
        };
        let drag_index = fds.len();
        let timeout = self.state.transfers.poll_fds(&mut fds, timeout);
        let timeout_ms = crate::poll_timeout_ms(timeout);

        let (wayland_ready, wayland_writable, ipc_ready, scene_ready) =
            match poll(&mut fds, timeout_ms) {
                Ok(0) => {
                    drop(read_guard);
                    #[cfg(feature = "gpu")]
                    self.poll_scene_completions();
                    return Ok(WaitResult::deadline_expired());
                }
                Err(rustix::io::Errno::INTR) => (false, false, false, false),
                Ok(_) => (
                    fds[0].revents().intersects(ready_flags),
                    fds[0].revents().contains(PollFlags::OUT),
                    fds[1].revents().intersects(ready_flags),
                    scene_registered && fds[2].revents().intersects(ready_flags),
                ),
                Err(err) => {
                    drop(read_guard);
                    return Err(self.connection_lost(format!("poll: {err}")));
                }
            };

        let shortcut_ready = shortcut_index.is_some_and(|i| !fds[i].revents().is_empty());

        let drag_ready = fds[drag_index..].iter().any(|fd| !fd.revents().is_empty());

        // Consume the eventfd counter so it doesn't keep firing.
        if ipc_ready {
            let mut counter = [0u8; 8];
            let _ = eventfd_read(&eventfd_fd, &mut counter);
        }

        let mut wake_reason = WaitReason::DeadlineExpired;
        if wayland_ready {
            match read_guard.read() {
                Ok(0) => {
                    return Err(self.connection_lost("read: Wayland connection closed"));
                }
                Ok(_) => {
                    wake_reason = WaitReason::WaylandEvent;
                }
                Err(WaylandError::Io(err)) if err.kind() == ErrorKind::WouldBlock => {
                    wake_reason = WaitReason::WaylandEvent;
                }
                Err(err) => {
                    return Err(self.map_wayland_error("read", err));
                }
            }
        } else {
            drop(read_guard);
        }

        if drag_ready {
            wake_reason = WaitReason::WaylandEvent;
        }
        if wayland_writable {
            self.flush_requests()?;
            wake_reason = WaitReason::WaylandEvent;
        }

        if shortcut_ready {
            wake_reason = WaitReason::WaylandEvent;
        }

        // If eventfd fired, that takes priority as the reported reason.
        if scene_ready {
            wake_reason = WaitReason::SceneComplete;
        }
        if ipc_ready {
            wake_reason = WaitReason::IpcEvent;
        }

        self.dispatch_queued_events()?;
        // Buffer releases dispatched above may free a slot a completed frame
        // is waiting for, so commit published frames after them.
        #[cfg(feature = "gpu")]
        self.poll_scene_completions();
        #[cfg(not(feature = "gpu"))]
        let _ = scene_ready;
        self.release_expired_surface_focus_grab()?;

        Ok(WaitResult {
            reason: wake_reason,
        })
    }

    pub(super) fn flush_requests(&mut self) -> Result<bool, PresentationError> {
        flush_status(self.event_queue.flush())
            .map_err(|error| self.map_wayland_error("flush", error))
    }

    fn connection_lost(&mut self, reason: impl Into<String>) -> PresentationError {
        let reason = reason.into();
        self.state.mark_connection_lost(reason.clone());
        PresentationError::ConnectionLost(reason)
    }

    fn map_wayland_error(&mut self, context: &str, error: WaylandError) -> PresentationError {
        let message = format!("{context}: {error}");
        match error {
            WaylandError::Io(error) if error.kind() != ErrorKind::WouldBlock => {
                self.connection_lost(message)
            }
            _ => PresentationError::SurfaceCreate(message),
        }
    }

    fn map_dispatch_error(&mut self, context: &str, error: DispatchError) -> PresentationError {
        match error {
            DispatchError::Backend(error) => self.map_wayland_error(context, error),
            error => PresentationError::SurfaceCreate(format!("{context}: {error}")),
        }
    }
}

fn flush_status(result: Result<(), WaylandError>) -> Result<bool, WaylandError> {
    match result {
        Ok(()) => Ok(false),
        Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => Ok(true),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod flush_tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use wayland_client::{protocol::wl_callback, Dispatch, QueueHandle};

    struct Client;

    impl Dispatch<wl_callback::WlCallback, ()> for Client {
        fn event(
            _: &mut Self,
            _: &wl_callback::WlCallback,
            _: wl_callback::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    #[test]
    fn queued_wayland_input_wakes_the_shell_before_polling() {
        use crate::WaitReason;
        use crate::wayland_surface::state::QueuedInputEvent;
        use rustix::event::{EventfdFlags, eventfd};
        use std::os::fd::AsFd;

        if !super::super::live_compositor_tests_requested() {
            return;
        }
        let mut backend = WaylandSurfaceBackend::new().expect("Wayland layer-shell is required");
        backend.poll_events().unwrap();
        backend.state.events.push(QueuedInputEvent {
            seat_id: None,
            event: DevWindowEvent::PointerMove {
                surface_id: "queued-input".into(),
                x: 2.0,
                y: 3.0,
            },
        });
        let wake = eventfd(1, EventfdFlags::NONBLOCK).unwrap();
        let result = backend
            .wait_for_events(std::time::Duration::from_secs(1), wake.as_fd())
            .unwrap();
        assert!(matches!(result.reason, WaitReason::WaylandEvent));
        assert!(backend.poll_events().unwrap().iter().any(|event| matches!(
            event,
            DevWindowEvent::PointerMove { surface_id, .. } if surface_id.as_ref() == "queued-input"
        )));
    }

    #[test]
    fn full_wayland_socket_retries_after_peer_drains() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let queue = connection.new_event_queue::<Client>();
        let handle = queue.handle();
        let display = connection.display();
        let mut blocked = false;
        for _ in 0..256 {
            for _ in 0..1024 {
                display.sync(&handle, ());
            }
            if flush_status(queue.flush()).unwrap() {
                blocked = true;
                break;
            }
        }
        assert!(blocked, "the peer must apply socket backpressure");
        let mut bytes = [0; 65536];
        while server.read(&mut bytes).is_ok() {}
        assert!(!flush_status(queue.flush()).unwrap());
    }
}

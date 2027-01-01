use super::*;
use super::super::keyboard_hold::{KeyboardHold, compositor_is_sway};
use crate::NegotiatedCapabilities;
use crate::{TextInputState, validate_text_input_state};
use std::sync::Arc;

struct UnmapReceipt {
    surface_id: String,
    ticket: u64,
}

impl Dispatch<wl_callback::WlCallback, UnmapReceipt> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        receipt: &UnmapReceipt,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state
            .lifecycle_events
            .push(SurfaceLifecycleEvent::Unmapped {
                surface_id: receipt.surface_id.clone(),
                ticket: receipt.ticket,
            });
    }
}

impl WaylandSurfaceBackend {
    pub(crate) fn confirm_unmap(&self, surface_id: &str) -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        self._conn.display().sync(
            &self.state.qh,
            UnmapReceipt {
                surface_id: surface_id.to_owned(),
                ticket,
            },
        );
        ticket
    }

    pub fn new() -> Result<Self, PresentationError> {
        // An inherited socket may belong to a nested compositor different
        // from WAYLAND_DISPLAY and can be consumed only once.
        let reconnectable = std::env::var_os("WAYLAND_SOCKET").is_none();
        let conn = Connection::connect_to_env()
            .map_err(|e| PresentationError::WaylandConnect(format!("connect_to_env: {e}")))?;
        let (globals, event_queue) = registry_queue_init::<State>(&conn)
            .map_err(|e| PresentationError::WaylandConnect(format!("registry_queue_init: {e}")))?;
        let qh = event_queue.handle();

        let registry_state = RegistryState::new(&globals);
        let output_state = OutputState::new(&globals, &qh);
        let compositor_state = CompositorState::bind(&globals, &qh)
            .map_err(|e| PresentationError::ProtocolUnsupported(format!("wl_compositor: {e}")))?;
        let shm = Shm::bind(&globals, &qh)
            .map_err(|e| PresentationError::ProtocolUnsupported(format!("wl_shm: {e}")))?;
        let negotiated_capabilities = negotiated_capabilities(&globals);
        let layer_shell = LayerShell::bind(&globals, &qh).map_err(|e| {
            PresentationError::ProtocolUnsupported(format!("zwlr_layer_shell_v1: {e}"))
        })?;
        // xdg_wm_base backs the popup positioner primitive. It is optional: a
        // compositor without it simply cannot promote `<popover>`s (the shell
        // falls back to keeping them inline / clipped), so a missing global is
        // not a hard failure for the rest of the shell.
        let xdg_shell = XdgShell::bind(&globals, &qh).ok();
        if xdg_shell.is_none() {
            tracing::warn!(
                "layer_shell: xdg_wm_base unavailable; <popover> surface promotion disabled"
            );
        }
        let activation_state = ActivationState::bind(&globals, &qh).ok();
        let focus_grab_manager = globals.bind(&qh, 1..=1, GlobalData).ok();
        let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, GlobalData).ok();
        let presentation: Option<WpPresentation> = globals.bind(&qh, 1..=1, GlobalData).ok();
        let idle_notifier: Option<ExtIdleNotifierV1> = globals.bind(&qh, 1..=2, GlobalData).ok();
        let fractional_scale_manager: Option<WpFractionalScaleManagerV1> =
            globals.bind(&qh, 1..=1, GlobalData).ok();
        // The ext manager's `blur` capability arrives as an event; until it
        // does, `blur_protocols` prefers KDE's blur (or none).
        let blur_protocols = BlurProtocols {
            background_effect: globals.bind(&qh, 1..=1, GlobalData).ok(),
            background_effect_blur: false,
            kde: globals.bind(&qh, 1..=1, GlobalData).ok(),
        };
        // Trackpad gesture support (two-finger scroll is plain wl_pointer axis
        // events, already handled elsewhere; this covers swipe/pinch/hold).
        // Optional: compositors without it just never emit gesture events.
        let pointer_gestures: Option<ZwpPointerGesturesV1> =
            globals.bind(&qh, 1..=3, GlobalData).ok();
        let text_input_manager: Option<ZwpTextInputManagerV3> =
            globals.bind(&qh, 1..=1, GlobalData).ok();
        let seat_state = SeatState::new(&globals, &qh);

        let pool = SlotPool::new(INITIAL_SHM_POOL_BYTES, &shm).ok();
        let is_sway = compositor_is_sway(&conn);
        let keyboard_hold = KeyboardHold::new(is_sway);
        let session_lock = super::session_lock::SessionLockRuntime::bind(&globals, &qh);
        #[cfg(feature = "gpu")]
        let dmabuf = DmabufProtocol::bind(&globals, &qh);

        let state = State {
            transfers: transfer::Transfers::bind(&globals, &qh),
            registry_state,
            output_state,
            output_sizes: Default::default(),
            outputs_revision: 0,
            input_output: None,
            compositor_state,
            shm,
            layer_shell,
            negotiated_capabilities,
            activation_state,
            focus_grab_manager,
            viewporter,
            presentation,
            presentation_clock: None,
            presentation_samples: std::collections::VecDeque::new(),
            idle_notifier,
            idle_inhibit_manager: globals.bind(&qh, 1..=1, ()).ok(),
            idle_inhibition_enabled: false,
            inhibition_checks: HashMap::new(),
            last_inhibition_retry: None,
            idle_notifications: HashMap::new(),
            reported_session_idle: false,
            fractional_scale_manager,
            blur_protocols,
            pointer_gestures,
            text_input_manager,
            text_input_seats: HashMap::new(),
            text_input_state: None,
            seat_state,
            activation_seat: None,
            qh,
            pool,
            #[cfg(feature = "gpu")]
            dmabuf,
            surfaces: HashMap::new(),
            surface_ids_by_wl_id: HashMap::new(),
            session_lock,
            next_object_generation: 1,
            pointer_cursor: CursorIcon::Default,
            input_seats: HashMap::new(),
            input_seat_order: Vec::new(),
            pointer_seats: HashMap::new(),
            keyboard_seats: HashMap::new(),
            touch_seats: HashMap::new(),
            swipe_seats: HashMap::new(),
            pinch_seats: HashMap::new(),
            hold_seats: HashMap::new(),
            focus_grab_seats: HashMap::new(),
            keyboard_hold,
            outside_dismissal: Default::default(),
            held_press: None,
            outside_dismissal_grab: None,
            pending_keyboard_focus: std::collections::HashSet::new(),
            events: Vec::new(),
            xdg_shell,
            lifecycle_events: Vec::new(),
            close_requests: Vec::new(),
            connection_lost: None,
        };

        #[allow(unused_mut)]
        let mut backend = Self {
            _conn: conn,
            is_sway,
            event_queue,
            state,
            shortcuts: crate::global_shortcuts::GlobalShortcuts::new(&globals, reconnectable),
            dispatched_since_input_poll: false,
            namespace_suffix: String::new(),
            #[cfg(feature = "gpu")]
            gpu: GpuPresenter::new(),
            #[cfg(feature = "gpu")]
            scene_pending: Vec::new(),
            #[cfg(feature = "gpu")]
            scene_results: Vec::new(),
        };
        // Output names and logical geometry place the first surfaces, and
        // dmabuf feedback names the device to render on; both must have
        // arrived before the first surface or canvas is created.
        if let Err(error) = backend.event_queue.roundtrip(&mut backend.state) {
            tracing::warn!("initial output and dmabuf feedback roundtrip failed: {error}");
        }
        #[cfg(feature = "gpu")]
        backend.gpu.prestart(&backend.state.dmabuf);
        Ok(backend)
    }

    pub fn set_namespace_suffix(&mut self, suffix: &str) {
        self.namespace_suffix = suffix.to_owned();
    }

    /// Show the CSS cursor `name` over MESH surfaces; unknown names show the
    /// default arrow. SCTK sends it through `wp_cursor_shape_v1` when the
    /// compositor offers it, and draws it from the cursor theme otherwise.
    pub fn set_pointer_cursor(&mut self, name: &str) {
        let icon = name.parse().unwrap_or(CursorIcon::Default);
        if self.state.pointer_cursor == icon {
            return;
        }
        self.state.pointer_cursor = icon;
        for seat in self.state.input_seats.values() {
            if let Some(pointer) = seat.pointer.as_ref()
                && let Err(error) = pointer.set_cursor(&self._conn, icon)
            {
                tracing::debug!("layer_shell: failed to update cursor icon: {error}");
            }
        }
    }

    /// Ask the compositor to focus `surface_id` now or as soon as it exists.
    /// Exclusive surfaces are focused by the compositor as they map, and an
    /// `on_demand` one is focused through the same temporary focus grab a
    /// pointer press uses; `none` surfaces never take the keyboard.
    pub fn request_keyboard_focus(&mut self, surface_id: &str) {
        self.state.request_keyboard_focus(surface_id);
    }

    /// See [`crate::PresentationEngine::set_outside_dismissal_surfaces`].
    pub fn set_outside_dismissal_surfaces(&mut self, surfaces: &[&str]) {
        self.state.set_outside_dismissal_surfaces(surfaces);
    }

    /// Publish the shell's current editable-text state to every seat's
    /// text-input-v3 object. The object only accepts requests after its enter
    /// event, so the state is retained and replayed by that event handler.
    pub fn set_text_input_state(
        &mut self,
        surface_id: Option<&str>,
        state: Option<TextInputState>,
    ) -> Result<(), PresentationError> {
        validate_text_input_state(surface_id, state.as_ref())?;
        self.state.text_input_state = match (surface_id.filter(|id| !id.is_empty()), state) {
            (Some(surface_id), Some(state)) => Some((Arc::from(surface_id), state)),
            (None, None) => None,
            _ => unreachable!("text-input state was validated before storage"),
        };
        let seat_ids = self.state.input_seat_order.clone();
        for seat_id in seat_ids {
            self.state.apply_text_input_state(&seat_id);
        }
        Ok(())
    }

    /// Apply a surface's desired config. Creates the compositor object — a
    /// layer surface or an `xdg_toplevel`, per [`SurfaceConfig::role`] — lazily
    /// on first call.
    ///
    /// A role change on a live surface tears the old compositor object down and
    /// recreates it under the same `surface_id`. Everything above the
    /// presentation layer (component VM, retained tree, Lua state, service
    /// subscriptions) is untouched: only the Wayland object is swapped, which is
    /// what makes promoting a widget into a window non-destructive.
    pub fn configure(
        &mut self,
        surface_id: &str,
        cfg: SurfaceConfig,
    ) -> Result<(), PresentationError> {
        if let Some(error) = self.state.connection_lost_error() {
            return Err(error);
        }
        let cfg = self.clamp_surface_config(surface_id, cfg);
        let qh = self.state.qh.clone();
        let effective_keyboard_mode = self
            .state
            .effective_keyboard_mode_for(surface_id, cfg.keyboard_mode);

        let must_recreate = self.state.surfaces.get(surface_id).is_some_and(|entry| {
            entry
                .config_change(&cfg, effective_keyboard_mode)
                .requires_recreation()
        });
        if must_recreate {
            tracing::info!(
                surface_id,
                role = ?cfg.role,
                "surface creation identity changed; recreating the compositor surface"
            );
            // Create the replacement while the last-known-good role is still
            // installed. A missing protocol global or compositor allocation
            // failure must leave the existing surface usable for the next
            // retry, rather than turning a failed configure into a teardown.
            let object_generation = self.state.reserve_object_generation()?;
            let role = self.create_surface_role(&cfg, &qh)?;
            if cfg.keyboard_mode != KeyboardMode::OnDemand {
                self.state.release_surface_focus_grab(surface_id);
            }
            let held = self.state.keyboard_hold.holds(surface_id);
            self.destroy_surface(surface_id);
            if held && cfg.keyboard_mode == KeyboardMode::OnDemand {
                self.state.pending_keyboard_focus.insert(surface_id.to_string());
            }
            self.install_surface_role(
                surface_id,
                role,
                cfg,
                effective_keyboard_mode,
                object_generation,
            );
            return Ok(());
        }

        if cfg.keyboard_mode != KeyboardMode::OnDemand {
            self.state.release_surface_focus_grab(surface_id);
            self.state.keyboard_hold.forget(surface_id);
        }

        match self.state.surfaces.get_mut(surface_id) {
            Some(entry) => {
                if entry.needs_reconfigure(&cfg, effective_keyboard_mode) {
                    // Re-commit to re-map the surface and prompt the compositor to
                    // send a fresh configure event before we attach a buffer.
                    entry.apply_config(cfg, effective_keyboard_mode);
                } else {
                    // Identical config: the reserve is identical too, but assign
                    // it anyway so the entry's padding can never drift from the
                    // last config the shell sent.
                    entry.padding = cfg.padding();
                }
            }
            None => {
                let object_generation = self.state.reserve_object_generation()?;
                let role = self.create_surface_role(&cfg, &qh)?;
                self.install_surface_role(
                    surface_id,
                    role,
                    cfg,
                    effective_keyboard_mode,
                    object_generation,
                );
            }
        }
        Ok(())
    }

    fn install_surface_role(
        &mut self,
        surface_id: &str,
        role: WaylandRole,
        cfg: SurfaceConfig,
        effective_keyboard_mode: KeyboardMode,
        object_generation: u64,
    ) {
        let namespace = matches!(&role, WaylandRole::Layer(_))
            .then(|| cfg.wayland_namespace(&self.namespace_suffix));
        let mut entry = SurfaceEntry::new(role, cfg, effective_keyboard_mode, object_generation);
        entry.layer_namespace = namespace;
        self.state.insert_surface(surface_id.to_string(), entry);
        // Inserting runs a focus request made before the surface existed.
        let effective_keyboard_mode = if self.state.keyboard_hold.holds(surface_id) {
            KeyboardMode::Exclusive
        } else {
            effective_keyboard_mode
        };
        if let Some(entry) = self.state.surfaces.get_mut(surface_id) {
            let cfg = entry.cfg.clone();
            entry.apply_config(cfg, effective_keyboard_mode);
        }
        let wl_surface = self
            .state
            .surfaces
            .get(surface_id)
            .map(|entry| entry.wl_surface().clone());
        let qh = self.state.qh.clone();
        if let Some(wl_surface) = wl_surface
            && let Some(fs) =
                self.state
                    .bind_fractional_scale(&wl_surface, &qh, surface_id.to_string())
            && let Some(entry) = self.state.surfaces.get_mut(surface_id)
        {
            entry.fractional_scale = Some(fs);
        }
        if let Some(ref viewporter) = self.state.viewporter {
            if let Some(entry) = self.state.surfaces.get_mut(surface_id) {
                let wl_surface = entry.wl_surface().clone();
                let qh = self.state.qh.clone();
                entry.viewport = Some(viewporter.get_viewport(&wl_surface, &qh, ()));
            }
        }
        // The blur object is created lazily when the first non-empty blur
        // region is staged (`stage_blur_region`). Creating a KDE one eagerly
        // would blur every surface, including ones with no `backdrop-filter`,
        // because an org_kde_kwin_blur object with no region blurs the entire
        // surface.
    }

    /// Create the compositor object backing a new surface.
    ///
    /// A layer surface can always be created — `zwlr_layer_shell_v1` is a hard
    /// requirement of the backend. A window needs `xdg_wm_base`, which is
    /// optional here (see [`WaylandSurfaceBackend::new`]), so a window request
    /// on a compositor without it is a surface-creation error rather than a
    /// silent downgrade to shell chrome: a settings window quietly reappearing
    /// as a panel across the top of the screen is worse than a diagnostic.
    fn create_surface_role(
        &mut self,
        cfg: &SurfaceConfig,
        qh: &QueueHandle<State>,
    ) -> Result<WaylandRole, PresentationError> {
        if cfg.role == SurfaceRole::Lock {
            return self.create_lock_role(cfg.output.as_deref(), qh);
        }
        if cfg.role == SurfaceRole::Window {
            let xdg_shell = self.state.xdg_shell.as_ref().ok_or_else(|| {
                PresentationError::ProtocolUnsupported(
                    "xdg_wm_base unavailable; cannot create a window surface".into(),
                )
            })?;
            let surface = Surface::new(&self.state.compositor_state, qh)
                .map_err(|e| PresentationError::SurfaceCreate(format!("window surface: {e}")))?;
            let window = xdg_shell.create_window(
                surface,
                map_window_decorations(cfg.window.decorations),
                qh,
            );
            // The initial commit with no buffer maps the toplevel role and
            // prompts the compositor's first configure. Until that arrives the
            // present gate holds every frame back, exactly as for a layer
            // surface.
            window.commit();
            return Ok(WaylandRole::Window(WindowRole {
                window,
                compositor_size: None,
                applied_size_hints: None,
                applied_geometry: None,
                states: WindowStates::default(),
            }));
        }

        let output = cfg
            .output
            .as_deref()
            .and_then(|name| self.state.output_named(name));
        if output.is_none()
            && let Some(name) = &cfg.output
        {
            tracing::debug!(
                output = name.as_str(),
                "assigned output is not connected; the compositor chooses one"
            );
        }
        let wl_surface = self.state.compositor_state.create_surface(qh);
        Ok(WaylandRole::Layer(
            self.state.layer_shell.create_layer_surface(
                qh,
                wl_surface,
                map_layer(cfg.layer),
                Some(cfg.wayland_namespace(&self.namespace_suffix)),
                output.as_ref(),
            ),
        ))
    }

    /// The size the compositor last configured for a window or lock surface,
    /// when it named one. `None` for layer surfaces and popups (whose sizes the
    /// client or the positioner decides), and before the first sized configure.
    pub fn window_configured_size(&self, surface_id: &str) -> Option<(u32, u32)> {
        match &self.state.surfaces.get(surface_id)?.role {
            WaylandRole::Window(role) => role.compositor_size,
            WaylandRole::Lock(role) => role.compositor_size,
            _ => None,
        }
    }

    /// Where a popup's content is on its parent surface. Until the first
    /// configure this is the unconstrained placement; `None` while the
    /// compositor has yet to answer a reposition.
    pub fn placed_popup(&self, surface_id: &str) -> Option<PlacedPopup> {
        let entry = self.state.surfaces.get(surface_id)?;
        let WaylandRole::Popup(role) = &entry.role else {
            return None;
        };
        if role.pending_reposition_token.is_some() {
            return None;
        }
        let config = PopupConfig {
            parent_surface_id: role.parent_id.clone(),
            placement: role.placement,
            padding: entry.padding,
            input_passthrough: entry.input_passthrough,
            grab: false,
            grab_identity: None,
        };
        let mut placed = config.placed(entry.configured.then_some(role.position));
        // `configure_popup` made the anchor relative to the window geometry.
        if let Some(parent) = self.state.surfaces.get(&role.parent_id)
            && let WaylandRole::Window(parent) = &parent.role
            && let Some(geometry) = parent.applied_geometry
        {
            placed.position.0 += geometry.x as i32;
            placed.position.1 += geometry.y as i32;
        }
        Some(placed)
    }

    /// The `xdg_toplevel` states from the window's last configure. Layer
    /// surfaces and popups have no such states and report the default (all
    /// false), which is also what a window reports before its first configure.
    pub fn window_states(&self, surface_id: &str) -> WindowStates {
        match self.state.surfaces.get(surface_id).map(|entry| &entry.role) {
            Some(WaylandRole::Window(role)) => role.states,
            _ => WindowStates::default(),
        }
    }

    /// Drain the ids of windows the user asked to close (title-bar button,
    /// compositor keybind). The shell decides what closing means — hiding the
    /// surface, running a teardown handler — so this only reports the request.
    /// Drains the compositor's presentation verdicts since the last call.
    /// Empty when `wp_presentation` is unavailable.
    pub fn take_presentation_samples(&mut self) -> Vec<crate::PresentationSample> {
        self.state.presentation_samples.drain(..).collect()
    }

    pub fn take_close_requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.state.close_requests)
    }

    pub fn take_session_idle_change(&mut self) -> Option<bool> {
        let idle = self.state.session_idle();
        (std::mem::replace(&mut self.state.reported_session_idle, idle) != idle).then_some(idle)
    }

    /// True when the compositor exposes `xdg_wm_base`, i.e. `<popover>` surface
    /// promotion is available.
    pub fn popup_supported(&self) -> bool {
        self.state.xdg_shell.is_some()
    }

    /// True when the compositor exposes `xdg_wm_base`, i.e. a surface can be
    /// realized as an `xdg_toplevel`. Same global as [`Self::popup_supported`];
    /// see `PresentationEngine::window_role_supported` for why it is asked
    /// separately.
    pub fn window_role_supported(&self) -> bool {
        self.state.xdg_shell.is_some()
    }

    /// Promote a component into an `xdg_popup` child of an existing layer
    /// surface, or reposition it if `surface_id` already names a live popup.
    ///
    /// The popup shares the entire SHM/present/scale/input path with layer
    /// surfaces — only creation and placement differ. Like a layer surface it
    /// must not be painted until the compositor sends its first configure, which
    /// flips `configured = true` via [`PopupHandler::configure`]; the existing
    /// `present_with_damage` gate handles that automatically.
    pub fn configure_popup(
        &mut self,
        surface_id: &str,
        mut config: PopupConfig,
    ) -> Result<(), PresentationError> {
        if let Some(error) = self.state.connection_lost_error() {
            return Err(error);
        }
        // Positioner anchors are relative to the parent's window geometry. A
        // window's buffer can carry a paint reserve before its content, while
        // the anchor arrives in buffer coordinates.
        if let Some(parent) = self.state.surfaces.get(&config.parent_surface_id)
            && let WaylandRole::Window(role) = &parent.role
            && let Some(geometry) = role.applied_geometry
        {
            config.placement.anchor_rect.0 -= geometry.x as i32;
            config.placement.anchor_rect.1 -= geometry.y as i32;
        }
        // An existing popup is repositioned in place rather than recreated, so
        // anchor moves (exclusive-zone/output changes) don't tear it down. Do
        // not treat an arbitrary existing surface id as a popup: doing so can
        // silently replace a parent or leave a logical popup reparented from
        // the compositor object that actually owns it.
        if self.state.surfaces.contains_key(surface_id) {
            let placement_changed = self.validate_existing_popup(surface_id, &config)?;
            if placement_changed {
                if !self
                    .state
                    .negotiated_capabilities
                    .supports_xdg_popup_reposition()
                {
                    return Err(PresentationError::ProtocolUnsupported(
                        "xdg_popup.reposition requires xdg-shell version 3".into(),
                    ));
                }
                if self.state.xdg_shell.is_none() {
                    return Err(PresentationError::ProtocolUnsupported(
                        "xdg_wm_base unavailable; cannot reposition popup".into(),
                    ));
                }
            }
            if let Some(entry) = self.state.surfaces.get_mut(surface_id)
                && let WaylandRole::Popup(role) = &mut entry.role
            {
                if placement_changed {
                    (entry.width, entry.height) = config.placement.size;
                    role.pending_reposition = Some(config.clone());
                } else {
                    // A reserve-only update receives no configure. Preserve the
                    // compositor's last geometry while resizing the paint envelope.
                    let geometry = role
                        .placement
                        .geometry_for_extent(entry.padding, (entry.width, entry.height));
                    (entry.width, entry.height) = config
                        .placement
                        .extent_for_geometry(config.padding, (geometry.width, geometry.height));
                }
                role.placement = config.placement;
                entry.padding = config.padding;
                entry.input_passthrough = config.input_passthrough;
            }
            return Ok(());
        }

        if self.state.xdg_shell.is_none() {
            return Err(PresentationError::ProtocolUnsupported(
                "xdg_wm_base unavailable; cannot promote popover".into(),
            ));
        }

        let object_generation = self.state.reserve_object_generation()?;

        // The popup's Wayland parent is either a layer surface or a window, and
        // the two are parented by different protocol calls: a layer surface
        // adopts the popup afterwards via `zwlr_layer_surface_v1.get_popup`,
        // while a toplevel is named as the parent up-front in
        // `xdg_surface.get_popup`. Nested popup-of-popup is not modeled yet.
        let parent = match self.state.surfaces.get(&config.parent_surface_id) {
            Some(entry) => match (
                entry.role.as_layer(),
                entry.role.as_popup_parent_xdg_surface(),
            ) {
                (Some(layer), _) => PopupParent::Layer(layer.clone()),
                (None, Some(xdg_surface)) => PopupParent::Window(xdg_surface.clone()),
                (None, None) => {
                    return Err(PresentationError::SurfaceCreate(
                        "popup parent must be a layer surface or a window".into(),
                    ));
                }
            },
            None => {
                return Err(PresentationError::SurfaceCreate(format!(
                    "popup parent surface '{}' not found",
                    config.parent_surface_id
                )));
            }
        };
        let (parent_object_generation, parent_wl_surface, parent_scale) = {
            let parent_entry = self
                .state
                .surfaces
                .get(&config.parent_surface_id)
                .expect("popup parent was validated above");
            (
                parent_entry.surface_generation().object,
                parent_entry.wl_surface().clone(),
                parent_entry.scale,
            )
        };

        let qh = self.state.qh.clone();
        // `XdgShell` is not `Clone`, so create the popup while holding an
        // immutable borrow of `state`, then release it before the mutable
        // `surfaces.insert` below.
        let popup = {
            let xdg_shell = self
                .state
                .xdg_shell
                .as_ref()
                .expect("xdg_shell presence checked above");
            let positioner = build_positioner(
                xdg_shell,
                config.positioner_placement(),
                self.state
                    .negotiated_capabilities
                    .supports_xdg_popup_reactive_positioner(),
            )?;
            let surface = Surface::new(&self.state.compositor_state, &qh)
                .map_err(|e| PresentationError::SurfaceCreate(format!("popup surface: {e}")))?;
            // For a layer parent the role is supplied below via `get_popup`, so
            // the xdg_popup is created with no xdg parent (None) per the
            // wlr-layer-shell contract. A window parent is named here instead.
            let xdg_parent = match &parent {
                PopupParent::Layer(_) => None,
                PopupParent::Window(xdg_surface) => Some(xdg_surface),
            };
            let popup = Popup::from_surface(xdg_parent, &positioner, &qh, surface, xdg_shell)
                .map_err(|e| PresentationError::SurfaceCreate(format!("xdg_popup: {e}")))?;
            if let PopupParent::Layer(layer) = &parent {
                layer.get_popup(popup.xdg_popup());
            }

            // A grab is only valid in response to a recent input serial from
            // the exact seat that delivered the triggering press. Hover-open
            // popovers pass `grab = false` and rely on the core hover-bridge.
            let focus_grab = if config.grab {
                self.state.focus_grab_manager.as_ref().map(|manager| {
                    let grab = manager.create_grab(
                        &qh,
                        PopupFocusGrab {
                            surface_id: Arc::from(surface_id),
                        },
                    );
                    grab.add_surface(popup.wl_surface());
                    grab.add_surface(&parent_wl_surface);
                    grab.commit();
                    grab
                })
            } else {
                None
            };
            if config.grab && focus_grab.is_none() {
                let grab = config.grab_identity.and_then(|identity| {
                    if identity.serial == 0 {
                        return None;
                    }
                    self.state
                        .input_seats
                        .iter()
                        .find(|(seat_id, _)| seat_id.protocol_id() == identity.seat_id)
                        .map(|(_, seat)| (seat.seat.clone(), identity.serial))
                });
                if let Some((seat, serial)) = grab {
                    popup.xdg_popup().grab(&seat, serial);
                } else {
                    tracing::warn!(
                        "[popover] layer_shell: grab requested for {surface_id} without a live triggering seat/serial; opening without grab"
                    );
                }
            }

            let geometry = config.window_geometry();
            popup.xdg_surface().set_window_geometry(
                geometry.x as i32,
                geometry.y as i32,
                geometry.width as i32,
                geometry.height as i32,
            );
            // Initial commit (no buffer) maps the popup role and prompts the
            // compositor's first configure.
            popup.wl_surface().commit();
            (popup, focus_grab)
        };
        let (popup, focus_grab) = popup;
        if focus_grab.is_some() {
            self.state.end_outside_dismissal_grab();
        }

        let surface = ContentExtent::from_size(config.placement.size)
            .and_then(|surface| SurfaceExtent::from_surface_and_padding(surface, config.padding))
            .map_err(|error| PresentationError::SurfaceCreate(error.to_string()))?;
        let cfg = SurfaceConfig {
            extent: surface,
            wire_size: LayerWireSize::fixed(config.placement.size.0, config.placement.size.1)
                .map_err(|error| PresentationError::SurfaceCreate(error.to_string()))?,
            // `placement.size` is the *padded* buffer: the popover content plus
            // the ring reserved for descendant shadow/filter overshoot. Carry
            // that reserve so the entry confines input to the visible content.
            ..SurfaceConfig::default()
        };
        let mut entry = SurfaceEntry::new(
            WaylandRole::Popup(PopupRole {
                popup,
                parent_id: config.parent_surface_id.clone(),
                parent_object_generation,
                placement: config.placement,
                applied_geometry: None,
                position: (0, 0),
                next_reposition_token: 0,
                pending_reposition_token: None,
                pending_reposition: None,
                focus_grab,
            }),
            cfg,
            KeyboardMode::None,
            object_generation,
        );
        // Some compositors report a popup's preferred scale only after
        // mapping its first buffer. Start at its parent's density.
        entry.scale = parent_scale;
        entry.input_passthrough = config.input_passthrough;
        let wl_surface = entry.wl_surface().clone();
        self.state.insert_surface(surface_id.to_string(), entry);

        // Bind HiDPI protocols for the popup surface, mirroring the layer path.
        if let Some(fs) = self
            .state
            .bind_fractional_scale(&wl_surface, &qh, surface_id.to_string())
            && let Some(entry) = self.state.surfaces.get_mut(surface_id)
        {
            entry.fractional_scale = Some(fs);
        }
        if let Some(ref viewporter) = self.state.viewporter {
            let viewport = viewporter.get_viewport(&wl_surface, &qh, ());
            if let Some(entry) = self.state.surfaces.get_mut(surface_id) {
                entry.viewport = Some(viewport);
            }
        }

        Ok(())
    }

    fn validate_existing_popup(
        &self,
        surface_id: &str,
        config: &PopupConfig,
    ) -> Result<bool, PresentationError> {
        let (parent_id, parent_object_generation, placement) =
            match self.state.surfaces.get(surface_id).map(|entry| &entry.role) {
                Some(WaylandRole::Popup(role)) => (
                    role.parent_id.as_str(),
                    role.parent_object_generation,
                    role.placement,
                ),
                Some(_) => {
                    return Err(PresentationError::SurfaceCreate(format!(
                        "surface '{surface_id}' is already a non-popup surface"
                    )));
                }
                None => unreachable!("surface existence checked before popup validation"),
            };
        if parent_id != config.parent_surface_id {
            return Err(PresentationError::SurfaceCreate(format!(
                "popup '{surface_id}' cannot be reparented from '{parent_id}' to '{}'",
                config.parent_surface_id
            )));
        }
        let Some(parent) = self.state.surfaces.get(&config.parent_surface_id) else {
            return Err(PresentationError::SurfaceCreate(format!(
                "popup parent surface '{}' no longer exists",
                config.parent_surface_id
            )));
        };
        if parent.role.is_popup() {
            return Err(PresentationError::SurfaceCreate(
                "popup parent cannot itself be a popup".into(),
            ));
        }
        let current_parent_generation = parent.surface_generation().object;
        if current_parent_generation != parent_object_generation {
            return Err(PresentationError::SurfaceCreate(format!(
                "popup parent '{}' was replaced; popup must be recreated",
                config.parent_surface_id
            )));
        }
        // Padding alone moves no content: each commit stages the window
        // geometry, so an animation growing the transparent envelope needs no
        // `xdg_popup.reposition` round trip.
        let entry = &self.state.surfaces[surface_id];
        let current = PopupConfig {
            placement,
            padding: entry.padding,
            ..config.clone()
        };
        Ok(current.positioner_placement() != config.positioner_placement())
    }

    pub(super) fn reposition_popup(
        &mut self,
        surface_id: &str,
        config: &PopupConfig,
    ) -> Result<(), PresentationError> {
        if !self
            .state
            .negotiated_capabilities
            .supports_xdg_popup_reposition()
        {
            return Err(PresentationError::ProtocolUnsupported(
                "xdg_popup.reposition requires xdg-shell version 3".into(),
            ));
        }
        let Some(xdg_shell) = self.state.xdg_shell.as_ref() else {
            return Err(PresentationError::ProtocolUnsupported(
                "xdg_wm_base unavailable; cannot reposition popup".into(),
            ));
        };
        let mut placement = config.positioner_placement();
        // Sway 1.11 applies constraints to layer popups at creation but
        // skips them on reposition. A spanning layer gives us a known
        // interval on that axis without guessing its global position or
        // recreating the popup and losing its grab.
        if self.is_sway
            && let Some(parent) = self.state.surfaces.get(&config.parent_surface_id)
            && parent.role.as_layer().is_some()
            && let Some((width, height)) = self.surface_size_if_known(&config.parent_surface_id)
        {
            let wire = layer_protocol_size(&parent.cfg);
            placement.constrain_spanning_axes(
                (wire.0 == 0).then_some(width),
                (wire.1 == 0).then_some(height),
            );
        }
        let positioner = build_positioner(xdg_shell, placement, false)?;
        let Some(entry) = self.state.surfaces.get_mut(surface_id) else {
            return Err(PresentationError::SurfaceCreate(format!(
                "popup surface '{surface_id}' no longer exists"
            )));
        };
        let WaylandRole::Popup(role) = &mut entry.role else {
            return Err(PresentationError::SurfaceCreate(format!(
                "surface '{surface_id}' is not a popup"
            )));
        };
        let token = next_popup_reposition_token(role.next_reposition_token).ok_or_else(|| {
            PresentationError::SurfaceCreate("popup reposition token exhausted".into())
        })?;
        role.next_reposition_token = token;
        role.pending_reposition_token = Some(token);
        let geometry = config.window_geometry();
        // Hyprland 0.56 offsets constraints by pending geometry during
        // reposition. Keep that pending origin neutral for the request, then
        // restore the actual geometry before any surface commit. Compositors
        // using committed geometry see no geometry change.
        role.popup.xdg_surface().set_window_geometry(
            0,
            0,
            geometry.width as i32,
            geometry.height as i32,
        );
        role.popup.reposition(&positioner, token);
        role.popup.xdg_surface().set_window_geometry(
            geometry.x as i32,
            geometry.y as i32,
            geometry.width as i32,
            geometry.height as i32,
        );
        Ok(())
    }

    /// Tear down a promoted popup. Dropping the [`SurfaceEntry`] drops the SCTK
    /// `Popup`, whose `Drop` destroys the `xdg_popup`/`xdg_surface`/`wl_surface`;
    /// the per-surface viewport/scale/blur objects are released explicitly since
    /// popups are created and destroyed repeatedly.
    pub fn destroy_popup(&mut self, surface_id: &str) {
        let is_popup = self
            .state
            .surfaces
            .get(surface_id)
            .map(|entry| entry.role.is_popup())
            .unwrap_or(false);
        if !is_popup {
            return;
        }
        self.state.teardown_surface(surface_id);
    }

    /// Tear down a top-level layer surface and any popup children it owns.
    pub fn destroy_surface(&mut self, surface_id: &str) {
        // Popups own a separate teardown path (`destroy_popup`) with its own
        // dismissal bookkeeping; parent surfaces — layer surfaces and windows —
        // are torn down here.
        let is_parent_surface = self
            .state
            .surfaces
            .get(surface_id)
            .is_some_and(|entry| !entry.role.is_popup());
        if !is_parent_surface {
            return;
        }
        let lock_output = self.state.surfaces.get(surface_id).and_then(|entry| match &entry.role {
            WaylandRole::Lock(role) => Some(role.output.clone()),
            _ => None,
        });
        self.state.teardown_surface_tree(surface_id);
        if let Some(output) = lock_output {
            self.restore_fallback_after_lock_surface(output);
        }
    }

    /// Destroy every popup parented to `parent_surface_id`. The compositor
    /// auto-dismisses popups when their parent surface is destroyed or hidden;
    /// this keeps the backend's own bookkeeping in step (e.g. when the shell
    /// hides the host bar) so stale popup entries are not presented or routed to.
    pub fn destroy_popups_for_parent(&mut self, parent_surface_id: &str) {
        let children: Vec<String> = self
            .state
            .surfaces
            .iter()
            .filter_map(|(id, entry)| match &entry.role {
                WaylandRole::Popup(role) if role.parent_id == parent_surface_id => Some(id.clone()),
                _ => None,
            })
            .collect();
        for id in children {
            self.state.teardown_surface(&id);
        }
    }

    pub fn take_surface_lifecycle_events(&mut self) -> Vec<SurfaceLifecycleEvent> {
        self.state.take_surface_lifecycle_events()
    }

    fn clamp_surface_config(&self, surface_id: &str, cfg: SurfaceConfig) -> SurfaceConfig {
        // A surface bound to an output is created there, so its size is known
        // before `wl_surface.enter`, and a surface moving to another output
        // is clamped to the new one rather than the one it is leaving.
        let output_size = cfg
            .output
            .as_deref()
            .and_then(|name| self.state.output_named(name))
            .and_then(|output| self.cached_output_size(&output))
            .or_else(|| self.output_logical_size_for_surface(surface_id));
        clamp_surface_config_to_output(cfg, output_size)
    }

    fn cached_output_size(&self, output: &wl_output::WlOutput) -> Option<(u32, u32)> {
        let mut sizes = self.state.output_sizes.lock().ok()?;
        *sizes
            .entry(output.id())
            .or_insert_with(|| Self::logical_size_of(&self.state.output_state, output))
    }

    /// Every output with a connector name and logical geometry, in
    /// compositor order, and the revision output events advance.
    pub fn outputs(&self) -> (u64, Vec<mesh_core_surface_policy::outputs::OutputGeometry>) {
        let outputs = self
            .state
            .output_state
            .outputs()
            .filter_map(|output| {
                let info = self.state.output_state.info(&output)?;
                let name = info.name.clone()?;
                let (x, y) = info.logical_position?;
                let (width, height) = self
                    .cached_output_size(&output)
                    .or_else(|| {
                        let (width, height) = info.logical_size?;
                        Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
                    })?;
                Some(mesh_core_surface_policy::outputs::OutputGeometry::new(
                    name, x, y, width, height,
                ))
            })
            .collect();
        (self.state.outputs_revision, outputs)
    }

    pub fn outputs_revision(&self) -> u64 {
        self.state.outputs_revision
    }

    pub fn input_output(&self) -> Option<String> {
        self.state.input_output.clone()
    }

    pub(crate) fn with_layer_placement_identity<T>(
        &self,
        surface_id: &str,
        lookup: impl FnOnce(&str, &str) -> Option<T>,
    ) -> Option<T> {
        let entry = self.state.surfaces.get(surface_id)?;
        let namespace = entry.layer_namespace.as_deref()?;
        let data = entry
            .active_output()?
            .data::<smithay_client_toolkit::output::OutputData>()?;
        let connector = data.with_output_info(|info| info.name.clone())?;
        lookup(&connector, namespace)
    }

    pub(crate) fn active_output_id(&self, surface_id: &str) -> Option<u32> {
        Some(
            self.state
                .surfaces
                .get(surface_id)?
                .active_output()?
                .id()
                .protocol_id(),
        )
    }

    /// Logical size of the output a specific surface is actually displayed
    /// on. Layer surfaces are created with `output: None` (the compositor
    /// picks one), so the output membership populated from
    /// `wl_surface::enter` is the only reliable way to know which output(s)
    /// they overlap. The most recent member supplies the single logical extent
    /// used by layer-shell geometry.
    ///
    /// Deliberately returns `None`, not a guess, when `enter` hasn't fired
    /// yet: on multi-monitor setups `wl_surface::enter` for a freshly-mapped
    /// layer surface arrives *after* the compositor's own `configure` (and
    /// so after the resulting re-configure this module sends back — verified
    /// by tracing both events' timestamps), so at clamp time there is no
    /// window where "first output in the registry" is a safe stand-in for
    /// "this surface's output": on a laptop+external setup that guess is
    /// often the *wrong*, smaller monitor, and clamping a compositor-verified
    /// size down to it produces a centered, too-narrow bar with dead space on
    /// both sides. Every value clamped here already came from this surface's
    /// own compositor `configure` ack, so skipping the clamp when the real
    /// output isn't known yet is safe — there is nothing to protect against.
    ///
    /// A surface created on an assigned output (`SurfaceConfig::output`)
    /// knows its output from the start, so that output stands in until
    /// `enter` arrives.
    pub(super) fn output_logical_size_for_surface(&self, surface_id: &str) -> Option<(u32, u32)> {
        let entry = self.state.surfaces.get(surface_id)?;
        let output = match entry.active_output() {
            Some(output) => output.clone(),
            None => entry
                .cfg
                .output
                .as_deref()
                .and_then(|name| self.state.output_named(name))?,
        };
        self.cached_output_size(&output)
    }

    pub(crate) fn initial_style_container_size(&self, surface_id: &str) -> Option<(u32, u32)> {
        self.output_logical_size_for_surface(surface_id)
            .or_else(|| {
                common_output_size(
                    self.state
                        .output_state
                        .outputs()
                        .map(|output| Self::logical_size_of(&self.state.output_state, &output)),
                )
            })
    }

    fn logical_size_of(
        output_state: &OutputState,
        output: &wl_output::WlOutput,
    ) -> Option<(u32, u32)> {
        output_state.info(output).and_then(|info| {
            if let Some((width, height)) = info.logical_size {
                return Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?));
            }
            let mode = info.modes.iter().find(|mode| mode.current)?;
            logical_size_from_mode(mode.dimensions, info.scale_factor, info.transform)
        })
    }
}

/// Logical extent of an output that reports only its current mode: mode
/// dimensions are physical pixels before the output transform, so a rotated
/// output swaps axes and the integer scale divides them, truncating as wlroots
/// does for its effective resolution.
fn logical_size_from_mode(
    (width, height): (i32, i32),
    scale: i32,
    transform: wl_output::Transform,
) -> Option<(u32, u32)> {
    use wl_output::Transform;

    let width = u32::try_from(width).ok().filter(|width| *width > 0)?;
    let height = u32::try_from(height).ok().filter(|height| *height > 0)?;
    let (width, height) = match transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => {
            (height, width)
        }
        _ => (width, height),
    };
    let scale = u32::try_from(scale).unwrap_or(1).max(1);
    Some(((width / scale).max(1), (height / scale).max(1)))
}

#[cfg(test)]
mod logical_size_tests {
    use super::logical_size_from_mode;
    use super::wl_output::Transform;

    #[test]
    fn mode_fallback_applies_scale_and_rotation() {
        assert_eq!(
            logical_size_from_mode((3840, 2160), 1, Transform::Normal),
            Some((3840, 2160))
        );
        assert_eq!(
            logical_size_from_mode((3840, 2160), 2, Transform::Normal),
            Some((1920, 1080))
        );
        assert_eq!(
            logical_size_from_mode((3840, 2160), 2, Transform::_90),
            Some((1080, 1920))
        );
        assert_eq!(
            logical_size_from_mode((2560, 1600), 2, Transform::Flipped270),
            Some((800, 1280))
        );
        assert_eq!(
            logical_size_from_mode((1920, 1080), 1, Transform::Flipped180),
            Some((1920, 1080))
        );
        assert_eq!(
            logical_size_from_mode((1920, 1080), 0, Transform::Normal),
            Some((1920, 1080))
        );
        assert_eq!(logical_size_from_mode((0, 1080), 1, Transform::Normal), None);
        assert_eq!(logical_size_from_mode((-1, 1080), 1, Transform::Normal), None);
    }
}

/// Read the compositor's advertised global versions once, clamping them to
/// the protocol versions this build can safely use. Binding code below still
/// decides availability; popup creation and repositioning consume the xdg-shell
/// version gates from this snapshot.
fn negotiated_capabilities(
    globals: &wayland_client::globals::GlobalList,
) -> NegotiatedCapabilities {
    let version = |interface: &str| {
        globals.contents().with_list(|globals| {
            globals
                .iter()
                .find(|global| global.interface == interface)
                .map_or(0, |global| global.version)
        })
    };

    NegotiatedCapabilities::from_versions(
        1,
        version("zwlr_layer_shell_v1"),
        version("xdg_wm_base"),
        version("wp_viewporter"),
        version("wp_fractional_scale_manager_v1"),
        version("org_kde_kwin_blur_manager"),
        version("ext_background_effect_manager_v1"),
        version("xdg_activation_v1"),
        version("hyprland_focus_grab_manager_v1"),
        version("zwp_pointer_gestures_v1"),
        version("zwp_text_input_manager_v3"),
    )
}

fn common_output_size(sizes: impl IntoIterator<Item = Option<(u32, u32)>>) -> Option<(u32, u32)> {
    let mut sizes = sizes.into_iter();
    let first = sizes.next()??;
    if first.0 == 0 || first.1 == 0 {
        return None;
    }
    sizes.all(|size| size == Some(first)).then_some(first)
}

#[cfg(test)]
mod initial_style_tests {
    use super::common_output_size;

    #[test]
    fn initial_style_size_requires_unambiguous_output_geometry() {
        assert_eq!(common_output_size([]), None);
        assert_eq!(common_output_size([None]), None);
        assert_eq!(common_output_size([Some((0, 1080))]), None);
        assert_eq!(common_output_size([Some((1920, 1080))]), Some((1920, 1080)));
        assert_eq!(
            common_output_size([Some((1920, 1080)); 2]),
            Some((1920, 1080))
        );
        assert_eq!(common_output_size([Some((1920, 1080)), None]), None);
        assert_eq!(
            common_output_size([Some((1920, 1080)), Some((2880, 1800))]),
            None
        );
    }
}

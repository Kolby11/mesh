use super::*;
use mesh_core_elements::PopoverPlacement;

impl Shell {
    pub(super) fn reconcile_child_surface_requests(
        &mut self,
        index: usize,
        component_id: &str,
        parent_surface_id: &str,
        parent_scale: f32,
        origins: &mesh_core_presentation::PresentationOrigins,
    ) -> Result<bool, ShellRunError> {
        let mut requests = self.components[index].component.child_surface_requests();
        if requests
            .iter()
            .any(|request| request.kind == ChildSurfaceKind::Overflow)
            && self.popup_open_elsewhere(index)
        {
            self.components[index].overflow_yielded = true;
            requests.retain(|request| {
                let keep = request.kind != ChildSurfaceKind::Overflow;
                if !keep {
                    self.components[index]
                        .component
                        .discard_child_surface_paint(&request.node_key);
                }
                keep
            });
        }
        if requests.is_empty() && self.components[index].children.is_empty() {
            // Common no-popup frame: avoid allocating key sets and running
            // reconciliation bookkeeping. A dismissed popover only suppresses
            // recreation until its authored request disappears for one frame.
            // A compositor dismissal can destroy a popover mid-exit; with no
            // child left, its closing key would otherwise keep the subtree
            // animating every frame.
            self.components[index].dismissed_child_surfaces.clear();
            self.components[index].entering_child_node_keys.clear();
            self.components[index]
                .component
                .set_entering_child_keys_from_slice(&[]);
            self.components[index]
                .component
                .set_closing_child_keys_from_slice(&[]);
            return Ok(false);
        }
        self.use_component_font_aliases(index);
        let requested_keys: SmallVec<[(ChildSurfaceKind, &str); 4]> = requests
            .iter()
            .map(|request| (request.kind, request.node_key.as_str()))
            .collect();
        let requested_node_keys: SmallVec<[&str; 4]> = requests
            .iter()
            .map(|request| request.node_key.as_str())
            .collect();
        self.components[index]
            .entering_child_node_keys
            .retain(|node_key| requested_node_keys.contains(&node_key.as_str()));
        self.components[index]
            .dismissed_child_surfaces
            .retain(|(kind, node_key)| requested_keys.contains(&(*kind, node_key.as_str())));
        let popup_supported = self.presentation_engine.popup_supported();
        let window_supported = self.presentation_engine.window_role_supported();

        let now = std::time::Instant::now();
        let mut child_index = 0;
        while child_index < self.components[index].children.len() {
            let child = &self.components[index].children[child_index];
            let still_requested = requests.iter().any(|request| {
                request.node_key == child.node_key
                    && request.kind == child.kind
                    && child_kind_supported(request.kind, popup_supported, window_supported)
            });
            if still_requested {
                self.components[index].children[child_index].closing_until = None;
                child_index += 1;
                continue;
            }
            let closing_until = self.components[index].children[child_index].closing_until;
            match closing_until {
                Some(until) if until > now => {
                    // The window is the longest opacity transition the popover
                    // declares, which may be inherited without any exit rule
                    // changing a property, or outlast the exit itself.
                    let child = &self.components[index].children[child_index];
                    let settled = child.last_paint_exiting == Some(true)
                        && !self.components[index]
                            .component
                            .closing_child_animating(&child.node_key);
                    if settled {
                        self.destroy_child_surface_at(index, child_index);
                    } else {
                        child_index += 1;
                    }
                }
                Some(_) => {
                    // Grace period elapsed.
                    self.destroy_child_surface_at(index, child_index);
                }
                None => {
                    let duration = match self.components[index].children[child_index].kind {
                        // A popover has an authored open/close lifecycle and
                        // may keep its last pixels alive for the CSS exit.
                        ChildSurfaceKind::Popover => {
                            let node_key = self.components[index].children[child_index]
                                .node_key
                                .as_str();
                            self.components[index]
                                .component
                                .child_hide_transition_ms(node_key)
                        }
                        // Overflow is a geometry projection. Once the node no
                        // longer escapes the parent, keeping a detached copy
                        // alive would make stale content receive input.
                        ChildSurfaceKind::Overflow
                        | ChildSurfaceKind::Window
                        | ChildSurfaceKind::Tooltip => 0,
                    };
                    if duration == 0 {
                        self.destroy_child_surface_at(index, child_index);
                    } else {
                        self.components[index].children[child_index].closing_until =
                            Some(now + std::time::Duration::from_millis(duration));
                        child_index += 1;
                    }
                }
            }
        }

        {
            let runtime = &mut self.components[index];
            let closing_keys: SmallVec<[&str; 4]> = runtime
                .children
                .iter()
                .filter(|child| child.closing_until.is_some())
                .map(|child| child.node_key.as_str())
                .collect();
            runtime
                .component
                .set_closing_child_keys_from_slice(&closing_keys);
        }

        let mut any_presented = false;
        for request in &requests {
            if !child_kind_supported(request.kind, popup_supported, window_supported) {
                self.components[index]
                    .component
                    .discard_child_surface_paint(&request.node_key);
                continue;
            }
            if self.components[index]
                .dismissed_child_surfaces
                .contains(&(request.kind, request.node_key.clone()))
            {
                self.components[index]
                    .component
                    .discard_child_surface_paint(&request.node_key);
                continue;
            }
            let existing_child = self.components[index]
                .children
                .iter()
                .position(|child| child.node_key == request.node_key);
            if let Some(existing) = existing_child
                && self.components[index].children[existing].kind != request.kind
            {
                self.destroy_child_surface_at(index, existing);
            }
            let existing_child = self.components[index]
                .children
                .iter()
                .position(|child| child.node_key == request.node_key);
            if existing_child.is_none()
                && request.kind != ChildSurfaceKind::Tooltip
                && !self.components[index]
                    .entering_child_node_keys
                    .contains(&request.node_key)
            {
                if request.kind == ChildSurfaceKind::Popover {
                    self.components[index]
                        .component
                        .open_child_from_trigger(&request.node_key, trigger_in_popover(request));
                }
                self.components[index]
                    .entering_child_node_keys
                    .insert(request.node_key.clone());
                let entering = self.components[index].entering_child_node_keys.clone();
                self.components[index]
                    .component
                    .set_entering_child_keys(entering);
                // Defer mapping until the component has rebuilt this subtree
                // with mesh-surface-entering applied. Otherwise the compositor
                // exposes one resting frame and there is nothing to animate.
                continue;
            }
            let child_surface_id = existing_child
                .map(|existing| {
                    self.components[index].children[existing]
                        .target
                        .surface_id
                        .clone()
                })
                .unwrap_or_else(|| child_surface_id(parent_surface_id, &request.node_key));
            let child_ref = if let Some(existing) = existing_child {
                TargetRef::Child(existing)
            } else {
                let mut target =
                    SurfaceTarget::new(child_surface_id.clone(), LayerSurfaceSizePolicy::Flexible);
                target.pending_origins = origins.clone();
                if request.kind != ChildSurfaceKind::Window {
                    target.popup_parent_surface = Some(parent_surface_id.to_string());
                }
                let popover_relationship = (request.kind == ChildSurfaceKind::Popover)
                    .then(|| {
                        request
                            .popover_trigger
                            .as_ref()
                            .map(|trigger| PopoverSurfaceRelationship {
                                trigger_surface_id: parent_surface_id.to_string(),
                                trigger_reference: trigger.clone(),
                                popup_surface_id: child_surface_id.clone(),
                                popup_node_key: request.node_key.clone(),
                            })
                    })
                    .flatten();
                target.popover_relationship = popover_relationship.clone();
                target.force_full_present = true;
                self.components[index].children.push(ChildSurface {
                    target,
                    kind: request.kind,
                    node_key: request.node_key.clone(),
                    popover_relationship,
                    anchor_rect: request.anchor_rect,
                    content_padding: request.content_padding,
                    closing_until: None,
                    last_paint_generation: None,
                    last_paint_exiting: None,
                    last_paint_scale_bits: None,
                    last_paint_content_offset: None,
                    pending_present_damage: Vec::new(),
                    present_deferred: false,
                    paint_deferred: false,
                });
                self.invalidate_debug_snapshot_cache();
                self.rebuild_component_surface_index();
                TargetRef::Child(self.components[index].children.len() - 1)
            };

            let TargetRef::Child(child_index) = child_ref else {
                unreachable!("child reconcile only creates child targets");
            };
            self.components[index].children[child_index].anchor_rect = request.anchor_rect;
            self.components[index].children[child_index].content_padding = request.content_padding;
            let popover_relationship = (request.kind == ChildSurfaceKind::Popover)
                .then(|| {
                    request
                        .popover_trigger
                        .as_ref()
                        .map(|trigger| PopoverSurfaceRelationship {
                            trigger_surface_id: parent_surface_id.to_string(),
                            trigger_reference: trigger.clone(),
                            popup_surface_id: child_surface_id.clone(),
                            popup_node_key: request.node_key.clone(),
                        })
                })
                .flatten();
            self.components[index].children[child_index].popover_relationship =
                popover_relationship.clone();
            self.components[index].children[child_index]
                .target
                .popover_relationship = popover_relationship;
            if self
                .presentation_engine
                .surface_waiting_for_frame_callback(&child_surface_id)
                || self
                    .presentation_engine
                    .surface_waiting_for_buffer_release(&child_surface_id)
            {
                let generation = self.components[index]
                    .component
                    .child_surface_paint_generation(&request.node_key);
                let child = &mut self.components[index].children[child_index];
                child.paint_deferred = child.target.appearance_fade.is_some()
                    || generation.is_none()
                    || child.last_paint_generation != generation;
                continue;
            }
            self.components[index].children[child_index].paint_deferred = false;

            let is_window = request.kind == ChildSurfaceKind::Window;
            // Popovers and overflow surfaces reserve a shadow/filter ring. A
            // promoted widget is a real toplevel, so its buffer is exactly its
            // content and the compositor owns its placement.
            let (pad_left, pad_top, pad_right, pad_bottom) = if is_window {
                (0, 0, 0, 0)
            } else {
                request.content_padding
            };
            let padded_size = (
                request.content_size.0 + pad_left + pad_right,
                request.content_size.1 + pad_top + pad_bottom,
            );
            let surface_state_changed = self
                .core
                .surfaces
                .get(&child_surface_id)
                .is_none_or(|state| !state.visible || state.closing_until.is_some());
            self.core
                .surfaces
                .entry(child_surface_id.clone())
                .and_modify(|state| {
                    state.visible = true;
                    state.closing_until = None;
                })
                .or_insert(SurfaceState {
                    visible: true,
                    closing_until: None,
                });
            if surface_state_changed {
                self.invalidate_debug_snapshot_cache();
            }
            let parent_window = self
                .surfaces
                .get(parent_surface_id)
                .map(|parent| parent.window.clone())
                .unwrap_or_default();
            let surface = self.surfaces.entry(child_surface_id.clone()).or_default();
            surface.visible = true;
            surface.width = padded_size.0.max(1);
            surface.height = padded_size.1.max(1);

            let (width, height) = if is_window {
                surface.role = mesh_core_wayland::SurfaceRole::Window;
                surface.edge = None;
                surface.layer = Some(Layer::Top);
                surface.exclusive_zone = 0;
                surface.keyboard_mode = mesh_core_wayland::KeyboardMode::None;
                surface.window = parent_window;
                let content = ContentExtent::from_size((
                    request.content_size.0.max(1),
                    request.content_size.1.max(1),
                ))
                .map_err(|error| {
                    ShellRunError::Presentation(
                        mesh_core_presentation::PresentationError::SurfaceCreate(error.to_string()),
                    )
                })?;
                let extent = ConfiguredSurfaceExtent::from_content_and_padding(
                    content,
                    SurfacePadding::default(),
                )
                .map_err(|error| {
                    ShellRunError::Presentation(
                        mesh_core_presentation::PresentationError::SurfaceCreate(error.to_string()),
                    )
                })?;
                let config = SurfaceConfig {
                    role: mesh_core_wayland::SurfaceRole::Window,
                    window: surface.window.clone(),
                    edge: None,
                    layer: Layer::Top,
                    size_policy: LayerSurfaceSizePolicy::Flexible,
                    wire_size: LayerWireSize::fixed(
                        extent.surface_size().0,
                        extent.surface_size().1,
                    )
                    .map_err(|error| {
                        ShellRunError::Presentation(
                            mesh_core_presentation::PresentationError::SurfaceCreate(
                                error.to_string(),
                            ),
                        )
                    })?,
                    extent,
                    exclusive_zone: 0,
                    keyboard_mode: mesh_core_wayland::KeyboardMode::None,
                    namespace: child_surface_id.clone(),
                    margin_top: 0,
                    margin_right: 0,
                    margin_bottom: 0,
                    margin_left: 0,
                    blur: false,
                    center: false,
                    policy_revision: 0,
                    output: None,
                };
                let previous_config = self.components[index].children[child_index]
                    .target
                    .last_surface_config
                    .as_ref();
                let config = super::revisioned_surface_config(previous_config, config);
                let changed = previous_config.map_or(true, |previous| {
                    !previous
                        .semantic_diff(previous.keyboard_mode, &config, config.keyboard_mode)
                        .is_noop()
                });
                if changed {
                    self.presentation_engine
                        .configure(&child_surface_id, config.clone())
                        .map_err(ShellRunError::Presentation)?;
                    self.components[index].children[child_index]
                        .target
                        .last_surface_config = Some(config);
                    self.components[index].children[child_index]
                        .target
                        .known_surface_size = None;
                    self.components[index].children[child_index]
                        .target
                        .last_region_state = None;
                }
                self.presentation_engine
                    .window_configured_size(&child_surface_id)
                    .unwrap_or((padded_size.0.max(1), padded_size.1.max(1)))
            } else {
                // Explicit popovers use their authored placement. Overflow is
                // different: its anchor is the escaped node's own bounds, so
                // it must remain top-left anchored and cannot inherit a
                // popover offset or click grab from a generic request.
                let placement = child_popup_placement(request.kind, request.placement);
                let grab = placement.grab == PopoverGrab::Click;
                let grab_identity = if grab
                    && self.components[index].children[child_index]
                        .target
                        .popup_config
                        .is_none()
                {
                    self.take_pending_popup_grab(index)
                } else {
                    None
                };
                let popup_config = PopupConfig {
                    input_passthrough: request.kind == ChildSurfaceKind::Tooltip,
                    parent_surface_id: parent_surface_id.to_string(),
                    // The reserve travels with the padded size it produced, so
                    // the popup's input region is confined to the visible
                    // content and clicks over the shadow ring reach whatever
                    // is behind it.
                    padding: SurfacePadding {
                        left: pad_left,
                        top: pad_top,
                        right: pad_right,
                        bottom: pad_bottom,
                    },
                    placement: PopupPlacement {
                        anchor_rect: request.anchor_rect,
                        size: padded_size,
                        anchor: map_popover_anchor(placement.anchor),
                        gravity: map_popover_gravity(placement.gravity),
                        constraint: map_popover_constraint(placement.constraint_adjustment),
                        offset: (placement.offset_x, placement.offset_y),
                        constraint_margin: if request.kind == ChildSurfaceKind::Tooltip {
                            mesh_core_frontend_shell_adapter::TOOLTIP_CONSTRAINT_MARGIN
                        } else {
                            0
                        },
                    },
                    grab,
                    grab_identity,
                };
                // The triggering credential is valid only for this creation
                // transaction. Keep the accepted placement in the child
                // cache, but never compare or reuse the one-shot identity on
                // later size/reposition passes.
                let mut accepted_popup_config = popup_config.clone();
                accepted_popup_config.grab_identity = None;
                let (popup_config_changed, popup_needs_configure) = {
                    let child = &self.components[index].children[child_index];
                    let config_changed =
                        child.target.popup_config.as_ref() != Some(&accepted_popup_config);
                    let size_changed = child.target.last_popup_size != Some(padded_size);
                    (config_changed, config_changed || size_changed)
                };
                {
                    let child = &mut self.components[index].children[child_index];
                    child.target.known_surface_size = Some(padded_size);
                    if child.target.last_popup_size != Some(padded_size) {
                        child.target.last_popup_size = Some(padded_size);
                    }
                }
                if popup_needs_configure
                    && let Err(error) = self
                        .presentation_engine
                        .configure_popup(&child_surface_id, popup_config)
                {
                    tracing::warn!("configure_popup for child {child_surface_id} failed: {error}");
                    self.destroy_child_surface_at(index, child_index);
                    // A rejected reposition destroys the old popup so the
                    // next attempt can create it with the requested placement.
                    // Keep the component scheduled even when it has no other
                    // dirty work; otherwise a real component can lose the
                    // popup until an unrelated event causes another render.
                    self.components[index].component.request_paint();
                    continue;
                }
                if popup_config_changed {
                    self.components[index].children[child_index]
                        .target
                        .popup_config = Some(accepted_popup_config);
                }
                self.report_popup_placement(index, child_index);
                padded_size
            };
            let presented = self.paint_and_present_child_surface(
                index,
                child_index,
                component_id,
                width,
                height,
                parent_scale,
                false,
            )?;
            any_presented |= presented;

            if self.components[index]
                .entering_child_node_keys
                .remove(&request.node_key)
            {
                let entering = self.components[index].entering_child_node_keys.clone();
                self.components[index]
                    .component
                    .set_entering_child_keys(entering);
            }
        }

        // Popovers whose node dropped out of the open requests this frame but
        // still have exit-transition time left: keep painting/presenting them
        // with the exiting class applied so their CSS exit animation runs
        // before `destroy_child_surface_at` tears the popup down above.
        // Painting destroys a popup whose node or surface is gone, which shifts
        // the children after it, so each one is looked up by key.
        let closing_keys: Vec<String> = self.components[index]
            .children
            .iter()
            .filter(|child| {
                child.kind == ChildSurfaceKind::Popover
                    && child.closing_until.is_some()
                    && !requested_keys.contains(&(child.kind, child.node_key.as_str()))
            })
            .map(|child| child.node_key.clone())
            .collect();
        for node_key in closing_keys {
            let Some(child_index) = self.components[index].children.iter().position(|child| {
                child.kind == ChildSurfaceKind::Popover && child.node_key == node_key
            }) else {
                continue;
            };
            let (width, height) = self.components[index].children[child_index]
                .target
                .known_surface_size
                .unwrap_or((1, 1));
            let presented = self.paint_and_present_child_surface(
                index,
                child_index,
                component_id,
                width,
                height,
                parent_scale,
                true,
            )?;
            any_presented |= presented;
        }

        Ok(any_presented)
    }

    /// Tell the component where the compositor shows its popover. Returns
    /// whether the popup's painted pixels no longer fit the placement.
    fn report_popup_placement(&mut self, index: usize, child_index: usize) -> bool {
        let runtime = &mut self.components[index];
        let child = &runtime.children[child_index];
        if child.kind != ChildSurfaceKind::Popover {
            return false;
        }
        self.presentation_engine
            .placed_popup(&child.target.surface_id)
            .is_some_and(|placed| {
                runtime.component.set_child_popup_placement(
                    &child.node_key,
                    Some(mesh_core_elements::PlacedPopup {
                        position: placed.position,
                        displacement: placed.displacement,
                    }),
                )
            })
    }

    /// Pass on popup placements the compositor configured since the last
    /// frame. A frame painted for another placement and still waiting to be
    /// presented is dropped; the report made the component want the render
    /// that paints it again in this same pass.
    pub(super) fn observe_popup_placements(&mut self) {
        for index in 0..self.components.len() {
            for child_index in 0..self.components[index].children.len() {
                if self.report_popup_placement(index, child_index) {
                    let child = &mut self.components[index].children[child_index];
                    child.present_deferred = false;
                    child.last_paint_generation = None;
                    child.target.force_full_present = true;
                }
            }
        }
    }

    /// Take down the overflow copies of every component while another
    /// component shows a popup on the same output, and have them drawn again
    /// afterwards. Popups of different parents stack in an order the client
    /// cannot set, so a copy could cover an open menu.
    pub(in crate::shell) fn yield_overflow_copies(&mut self) {
        for index in 0..self.components.len() {
            let has_copies = self.components[index]
                .children
                .iter()
                .any(|child| child.kind == ChildSurfaceKind::Overflow);
            if !has_copies && !self.components[index].overflow_yielded {
                continue;
            }
            let yielding = self.popup_open_elsewhere(index);
            if yielding && has_copies {
                self.components[index].overflow_yielded = true;
                while let Some(child_index) = self.components[index]
                    .children
                    .iter()
                    .position(|child| child.kind == ChildSurfaceKind::Overflow)
                {
                    self.destroy_child_surface_at(index, child_index);
                }
            } else if !yielding && self.components[index].overflow_yielded {
                self.components[index].overflow_yielded = false;
                self.components[index].component.request_paint();
            }
        }
    }

    /// Whether a component other than `index` has a popover mapped from its own
    /// or a third surface, including one playing its exit, on an output `index` may share.
    fn popup_open_elsewhere(&self, index: usize) -> bool {
        let output = |surface_id: &str| self.presentation_engine.active_output_id(surface_id);
        let own_output = output(&self.components[index].surface_id);
        self.components
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .filter_map(|(_, runtime)| {
                let child = runtime
                    .children
                    .iter()
                    .any(|child| child.kind == ChildSurfaceKind::Popover);
                match runtime.parent.popup_parent_surface.as_deref() {
                    Some(parent) => {
                        let shown = child || self.surface_is_effectively_visible(&runtime.surface_id);
                        // A menu opened from the component's own surface, or
                        // from the copy itself, must not take the copy down.
                        let own = self.components[index].target_ref_for_surface(parent).is_some();
                        (shown && !own).then_some(parent)
                    }
                    None => child.then_some(runtime.surface_id.as_str()),
                }
            })
            .any(|parent| match (own_output, output(parent)) {
                (Some(own), Some(other)) => own == other,
                _ => true,
            })
    }

    /// Shared paint+present tail for a child popup surface, used both for
    /// actively open popovers and for ones playing their exit transition
    /// (`exiting = true` appends `mesh-surface-exiting` to the painted
    /// subtree so its CSS transition animates before teardown).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_and_present_child_surface(
        &mut self,
        index: usize,
        child_index: usize,
        component_id: &str,
        width: u32,
        height: u32,
        parent_scale: f32,
        exiting: bool,
    ) -> Result<bool, ShellRunError> {
        let render_started = self.profiling_enabled().then(std::time::Instant::now);
        let allocation_started = (self.profiling_enabled()
            && mesh_core_debug::allocation::profiling_available())
        .then(mesh_core_debug::allocation::snapshot);
        let child_surface_id = self.components[index].children[child_index]
            .target
            .surface_id
            .clone();
        let node_key = self.components[index].children[child_index]
            .node_key
            .clone();

        let scale = self.presentation_engine.surface_scale(&child_surface_id);
        let scale = if scale > 0.0 { scale } else { parent_scale };
        let scale_policy = mesh_core_render::FractionalScale::new(scale);
        let physical_w = scale_policy.physical_extent(width);
        let physical_h = scale_policy.physical_extent(height);

        const MAX_BUFFER_BYTES: u64 = PixelBuffer::MAX_BYTES as u64;
        let requested_bytes = (physical_w as u64) * (physical_h as u64) * 4;
        if requested_bytes > MAX_BUFFER_BYTES {
            return Err(ShellRunError::BufferAlloc {
                surface_id: child_surface_id,
                logical_w: width,
                logical_h: height,
                physical_w,
                physical_h,
                scale,
                requested_bytes,
                max_bytes: MAX_BUFFER_BYTES,
            });
        }

        let canvas_started = self.profiling_enabled().then(std::time::Instant::now);
        {
            let gpu = self.gpu_canvas_wanted();
            if !super::canvas_matches(
                self.components[index].children[child_index]
                    .target
                    .paint_buffer
                    .as_ref(),
                (physical_w, physical_h),
                gpu,
            ) {
                let buffer = self
                    .presentation_engine
                    .allocate_canvas(physical_w, physical_h, gpu)
                    .ok_or_else(|| ShellRunError::BufferAlloc {
                        surface_id: child_surface_id.clone(),
                        logical_w: width,
                        logical_h: height,
                        physical_w,
                        physical_h,
                        scale,
                        requested_bytes,
                        max_bytes: MAX_BUFFER_BYTES,
                    })?;
                let child = &mut self.components[index].children[child_index];
                child.target.paint_buffer = Some(buffer);
                child.last_paint_generation = None;
                child.last_paint_exiting = None;
                child.last_paint_scale_bits = None;
                child.last_paint_content_offset = None;
            }
        }

        if let Some(started) = canvas_started {
            self.record_surface_profiling_stage(
                &child_surface_id,
                Some(component_id),
                mesh_core_debug::ProfilingStage::Paint,
                started.elapsed(),
                Some("attribution:child_canvas_setup"),
            );
        }

        let (pad_left, pad_top, ..) = self.components[index].children[child_index].content_padding;
        // `paint_child_surface`'s offset is in the same logical layout units
        // as `-bounds.0`/`-bounds.1` (the renderer applies `scale` to layout
        // + offset together), so this is unscaled padding, not physical px.
        let content_offset = (pad_left, pad_top);
        let paint_generation = self.components[index]
            .component
            .child_surface_paint_generation(&node_key);
        let child_target = &self.components[index].children[child_index].target;
        let resource_revision = mesh_core_resources::resource_revision();
        let has_pending_present = !child_target.pending_present_damage.is_empty()
            || child_target.force_full_present
            || self.presentation_engine.surface_needs_full_redraw(&child_surface_id);
        if !has_pending_present
            && child_target.appearance_fade.is_none()
            && child_surface_paint_cache_matches(
                paint_generation,
                self.components[index].children[child_index].last_paint_generation,
                exiting,
                self.components[index].children[child_index].last_paint_exiting,
                resource_revision,
                child_target.last_paint_resource_revision,
                scale.to_bits(),
                self.components[index].children[child_index].last_paint_scale_bits,
                content_offset,
                self.components[index].children[child_index].last_paint_content_offset,
            )
        {
            return Ok(false);
        }
        let backdrop_started = self.profiling_enabled().then(std::time::Instant::now);
        let paint_context = mesh_core_render::PaintContext {
            blur_quality: blur_quality_from_settings(&self.settings.render.blur),
            backdrop_policy: mesh_core_render::backdrop_blur_policy(),
            backdrop: self.backdrop_frame(&child_surface_id),
            ..Default::default()
        };
        self.components[index]
            .component
            .set_paint_context(paint_context);
        if let Some(started) = backdrop_started {
            self.record_surface_profiling_stage(
                &child_surface_id,
                Some(component_id),
                mesh_core_debug::ProfilingStage::Paint,
                started.elapsed(),
                Some("attribution:child_backdrop_context"),
            );
        }
        let paint_started = self.profiling_enabled().then(std::time::Instant::now);
        let painted = {
            let runtime = &mut self.components[index];
            let target = &mut runtime.children[child_index].target;
            let _resource_scope = target.resource_paints.enter_child_of(&runtime.parent.resource_paints);
            let buffer = target.paint_buffer
                .as_mut()
                .expect("child paint buffer initialised");
            runtime
                .component
                .paint_child_surface(&node_key, buffer, scale, content_offset, exiting)
                .map_err(ShellRunError::Component)?
        };
        if let Some(started) = paint_started {
            self.record_surface_profiling_stage(
                &child_surface_id,
                Some(component_id),
                mesh_core_debug::ProfilingStage::Paint,
                started.elapsed(),
                Some("attribution:child_component_paint"),
            );
        }
        if !painted {
            self.destroy_child_surface_at(index, child_index);
            return Ok(false);
        }
        let damage_started = self.profiling_enabled().then(std::time::Instant::now);
        let child_damage = self.components[index]
            .component
            .child_surface_present_damage(&node_key);
        self.components[index].children[child_index].last_paint_generation = paint_generation;
        self.components[index].children[child_index]
            .target
            .last_paint_resource_revision = Some(resource_revision);
        self.components[index].children[child_index].last_paint_exiting = Some(exiting);
        self.components[index].children[child_index].last_paint_scale_bits = Some(scale.to_bits());
        self.components[index].children[child_index].last_paint_content_offset =
            Some(content_offset);
        let child = &mut self.components[index].children[child_index];
        child.target.bind_paint_origins();
        match child_damage {
            Some(damage) => child.pending_present_damage = damage,
            None => {
                child.pending_present_damage.clear();
                child.target.force_full_present = true;
            }
        }
        // Pointer input is confined to the true (unpadded) content rect by the
        // `SurfacePadding` this popup was configured with in
        // `reconcile_child_surface_requests` — the padding exists so
        // shadow/filter overshoot can paint, not to receive input.
        // Frosted popover content declares `backdrop-filter`; hand the regions
        // to the compositor blur protocol like the parent surface path does.
        let child_blur_regions = self.components[index]
            .component
            .child_surface_blur_regions(&node_key);
        self.presentation_engine.update_blur_regions(
            &self.components[index].children[child_index]
                .target
                .surface_id,
            child_blur_regions,
        );
        if let Some(started) = damage_started {
            self.record_surface_profiling_stage(
                &child_surface_id,
                Some(component_id),
                mesh_core_debug::ProfilingStage::Paint,
                started.elapsed(),
                Some("attribution:child_damage_and_blur"),
            );
        }
        match self.present_surface_target(
            index,
            TargetRef::Child(child_index),
            component_id,
            width,
            height,
            scale,
            render_started.map(|started| started.elapsed()),
            allocation_started,
        ) {
            Ok(presented) => Ok(presented),
            Err(ShellRunError::Presentation(error)) => {
                tracing::warn!(
                    "presenting child popup {child_surface_id} failed; destroying popup and keeping parent surface alive: {error}"
                );
                self.destroy_child_surface_at(index, child_index);
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

pub(super) fn child_surface_id(parent_surface_id: &str, node_key: &str) -> String {
    let mut encoded = String::with_capacity(node_key.len() * 2);
    for byte in node_key.as_bytes() {
        use std::fmt::Write;
        let _ = write!(&mut encoded, "{byte:02x}");
    }
    format!("{parent_surface_id}::child::{encoded}")
}

/// The root surface and node key a [`child_surface_id`] was built from,
/// including a child nested under another child.
pub(in crate::shell::runtime) fn retired_child_owner(surface_id: &str) -> Option<(&str, String)> {
    let (_, encoded) = surface_id.rsplit_once("::child::")?;
    let (root, _) = surface_id.split_once("::child::")?;
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(encoded.get(at..at + 2)?, 16).ok())
        .collect::<Option<Vec<_>>>()?;
    Some((root, String::from_utf8(bytes).ok()?))
}

fn child_kind_supported(
    kind: ChildSurfaceKind,
    popup_supported: bool,
    window_supported: bool,
) -> bool {
    match kind {
        ChildSurfaceKind::Popover | ChildSurfaceKind::Overflow | ChildSurfaceKind::Tooltip => {
            popup_supported
        }
        ChildSurfaceKind::Window => window_supported,
    }
}

fn child_popup_placement(kind: ChildSurfaceKind, authored: PopoverPlacement) -> PopoverPlacement {
    match kind {
        ChildSurfaceKind::Popover => authored,
        ChildSurfaceKind::Overflow => PopoverPlacement {
            // An overflow child is a second view of the node's escaped
            // geometry, not an authored anchored menu: it must cover the
            // node's own pixels in the parent exactly. Its request carries
            // the node bounds as the anchor rectangle, so the popup starts at
            // the rectangle's top-left corner and extends down and right
            // (xdg gravity names the direction the popup grows). Flipping or
            // sliding it on screen would draw a displaced duplicate of the
            // node, so the compositor gets no constraint adjustments.
            anchor: PopoverAnchor::TopLeft,
            gravity: PopoverGravity::BottomRight,
            offset_x: 0,
            offset_y: 0,
            constraint_adjustment: mesh_core_elements::PopoverConstraintAdjustment {
                flip_x: false,
                flip_y: false,
                slide_x: false,
                slide_y: false,
                resize_x: false,
                resize_y: false,
            },
            grab: PopoverGrab::Hover,
            open_on: authored.open_on,
        },
        ChildSurfaceKind::Window | ChildSurfaceKind::Tooltip => authored,
    }
}

#[inline]
pub(super) fn child_surface_paint_cache_matches(
    generation: Option<u64>,
    cached_generation: Option<u64>,
    exiting: bool,
    cached_exiting: Option<bool>,
    resource_revision: u64,
    cached_resource_revision: Option<u64>,
    scale_bits: u32,
    cached_scale_bits: Option<u32>,
    content_offset: (u32, u32),
    cached_content_offset: Option<(u32, u32)>,
) -> bool {
    generation.is_some()
        && cached_generation == generation
        && cached_exiting == Some(exiting)
        && cached_resource_revision == Some(resource_revision)
        && cached_scale_bits == Some(scale_bits)
        && cached_content_offset == Some(content_offset)
}

/// The anchor of a popover in the box its authored placement puts it in.
fn trigger_in_popover(
    request: &mesh_core_frontend_shell_adapter::ChildSurfaceRequest,
) -> mesh_core_elements::LayoutRect {
    let (x, y, width, height) = request.anchor_rect;
    let (left, top) = PopupPlacement {
        anchor_rect: request.anchor_rect,
        size: request.content_size,
        anchor: map_popover_anchor(request.placement.anchor),
        gravity: map_popover_gravity(request.placement.gravity),
        offset: (request.placement.offset_x, request.placement.offset_y),
        ..PopupPlacement::default()
    }
    .unconstrained_position((request.content_size.0 as i32, request.content_size.1 as i32));
    mesh_core_elements::LayoutRect {
        x: (x - left) as f32,
        y: (y - top) as f32,
        width: width as f32,
        height: height as f32,
    }
}

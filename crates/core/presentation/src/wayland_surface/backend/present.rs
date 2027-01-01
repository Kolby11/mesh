use super::*;
use crate::NegotiatedCapabilities;
use mesh_core_render::{DamageRect, SurfaceCanvas};
use smallvec::SmallVec;

#[derive(Debug, Clone, Copy, Default)]
struct PreparedSurfaceState {
    input_region: Option<DamageRect>,
    input_region_staged: bool,
    opaque_region_staged: bool,
    window_geometry: Option<DamageRect>,
    blur_staged: bool,
    layer_commit_staged: bool,
    popup_reposition_staged: bool,
}

impl PreparedSurfaceState {
    fn has_commit_work(self) -> bool {
        self.input_region_staged
            || self.opaque_region_staged
            || self.window_geometry.is_some()
            || self.blur_staged
            || self.layer_commit_staged
            || self.popup_reposition_staged
    }
}

impl WaylandSurfaceBackend {
    #[cfg(test)]
    pub fn present_with_damage(
        &mut self,
        surface_id: &str,
        _title: &str,
        visible: bool,
        canvas: &mut SurfaceCanvas,
        damage_rects: &[DamageRect],
    ) -> Result<PresentStatus, PresentationError> {
        self.present_with_origins(surface_id, _title, visible, canvas, damage_rects, Default::default())
    }

    pub fn present_with_origins(
        &mut self,
        surface_id: &str,
        _title: &str,
        visible: bool,
        canvas: &mut SurfaceCanvas,
        damage_rects: &[DamageRect],
        origins: crate::PresentationOrigins,
    ) -> Result<PresentStatus, PresentationError> {
        if let Some(error) = self.state.connection_lost_error() {
            return Err(error);
        }
        if !visible {
            #[cfg(feature = "gpu")]
            self.cancel_scene(surface_id);
            self.state.release_surface_focus_grab(surface_id);
            // A hidden layer surface or window is *destroyed*, not detached;
            // the next `configure()` recreates it, and nothing above the
            // presentation layer (component VM, retained tree, Lua state)
            // changes. Detaching fails on both roles:
            //
            // - An unmapped `xdg_toplevel` needs a fresh configure to remap,
            //   which the compositor need not send for a commit with no new
            //   state; on Hyprland 0.56 a re-shown window waited out the
            //   configure deadline every frame and never reappeared.
            // - A null-buffer commit makes wlroots discard a layer surface's
            //   pending configures, but one already in flight still reaches the
            //   client and sctk acks it; sway then kills the client with
            //   `wrong configure serial`. A destroyed role receives nothing.
            self.destroy_surface(surface_id);
            return Ok(PresentStatus::Presented);
        }

        if !self.state.surfaces.contains_key(surface_id) {
            // A visible frame for a surface that was closed or failed to be
            // created did not reach the compositor. Keep its damage alive so
            // the shell can recreate the role and retry the frame.
            return Ok(PresentStatus::SurfaceMissing);
        }
        if !self.surface_ready_to_present(surface_id) {
            return Ok(PresentStatus::NotReady);
        }
        let submitted_at = std::time::Instant::now();
        #[cfg(feature = "gpu")]
        if let SurfaceCanvas::Scene(scene) = canvas {
            return Ok(self.submit_scene(surface_id, scene, damage_rects, submitted_at, origins));
        }

        // A spanning layer surface may receive a zero configure dimension.
        // Resolve it against the output selected for this surface before any
        // buffer validation or protocol state is prepared. The same extent is
        // exposed by `surface_size_if_known`, so shell paint and presentation
        // cannot disagree about the logical destination.
        let output_size = self.output_logical_size_for_surface(surface_id);
        let (
            slot,
            copy_damage,
            logical_w,
            logical_h,
            physical_w,
            physical_h,
            scale,
            physical_damage,
        ) = {
            let state = &mut self.state;
            let shm_bytes_held_by_others = state
                .surfaces
                .iter()
                .filter(|(id, _)| id.as_str() != surface_id)
                .map(|(_, entry)| entry.shm_buffer_bytes())
                .sum();
            let Some(entry) = state.surfaces.get_mut(surface_id) else {
                return Ok(PresentStatus::SurfaceMissing);
            };
            if !entry.configured {
                return Ok(PresentStatus::NotReady);
            }

            let (logical_w, logical_h) = entry.resolved_extent(output_size);
            let scale = entry.scale;

            // The copy uses physical buffer dimensions.
            let physical_w = canvas.width().max(1);
            let physical_h = canvas.height().max(1);

            // Normalize logical damage to device-space edge coverage once. The
            // exact physical rectangles are reused for the buffer copy and
            // protocol damage, so neither boundary can choose a different
            // rounding rule. This is the shell's final damage stage
            // (`DeviceDamage`), so the copied and reported rects are the ones
            // the shell cleared and painted, disjoint.
            let mut device_damage: SmallVec<[DamageRect; MAX_PROTOCOL_DAMAGE_RECTS]> =
                mesh_core_render::DeviceDamage::from_logical(
                    damage_rects,
                    scale,
                    physical_w,
                    physical_h,
                )
                .rects()
                .iter()
                .copied()
                .collect();
            if device_damage.is_empty() {
                // If the slice is empty (shouldn't normally reach here due to
                // the skip gate in render.rs), upload the full buffer.
                device_damage.push(full_damage(physical_w, physical_h));
            }
            let prepared = match canvas {
                SurfaceCanvas::Raster(raster) => {
                    let buffer = raster.buffer_mut();
                    let pool = state.pool.as_mut().ok_or_else(|| {
                        PresentationError::BufferAlloc("shm pool not initialised".into())
                    })?;
                    entry
                        .copy_into_shm_buffer(
                            pool,
                            shm_bytes_held_by_others,
                            buffer.data(),
                            physical_w,
                            physical_h,
                            &device_damage,
                        )?
                        .map(|(index, copied)| (BufferSlot::Shm(index), copied))
                }
                #[cfg(feature = "gpu")]
                SurfaceCanvas::Scene(_) => unreachable!("scene canvases submit above"),
                #[cfg(not(feature = "gpu"))]
                SurfaceCanvas::Scene(_) => {
                    return Err(PresentationError::BufferAlloc(
                        "scene GPU support is disabled".into(),
                    ));
                }
            };
            let Some((slot, copy_damage)) = prepared else {
                return Ok(PresentStatus::NotReady);
            };
            (
                slot,
                copy_damage,
                logical_w,
                logical_h,
                physical_w,
                physical_h,
                scale,
                device_damage,
            )
        };
        self.commit_prepared(
            surface_id,
            slot,
            &copy_damage,
            (logical_w, logical_h),
            (physical_w, physical_h),
            scale,
            &physical_damage,
            submitted_at,
            origins,
        )
    }

    /// Attach and commit a buffer whose pixels and damage are ready.
    pub(super) fn commit_prepared(
        &mut self,
        surface_id: &str,
        slot: BufferSlot,
        copy_damage: &[DamageRect],
        (logical_w, logical_h): (u32, u32),
        (physical_w, physical_h): (u32, u32),
        scale: f32,
        physical_damage: &[DamageRect],
        submitted_at: std::time::Instant,
        origins: crate::PresentationOrigins,
    ) -> Result<PresentStatus, PresentationError> {
        let qh = self.state.qh.clone();
        // Stage compositor state only after a reusable buffer has been
        // prepared. A buffer backpressure/allocation failure must not consume
        // a region update that still needs a successful wl_surface commit.
        let prepared_state = self.prepare_surface_state(surface_id, Some((logical_w, logical_h)));
        // Window geometry rides the same commit as the buffer, so the
        // compositor never sees a frame whose declared window rect disagrees
        // with the pixels in it.
        let state = &mut self.state;
        let Some(entry) = state.surfaces.get_mut(surface_id) else {
            return Ok(PresentStatus::SurfaceMissing);
        };
        if let Err(error) = entry.attach_buffer(
            &qh,
            state.presentation.as_ref(),
            surface_id,
            slot,
            logical_w,
            logical_h,
            physical_w,
            physical_h,
            physical_damage,
            copy_damage,
            scale,
            submitted_at,
            origins,
        ) {
            // Preparing the buffer consumed the slot's accumulated damage
            // before copying it. Put it back when activation/attach fails,
            // otherwise a retry would publish a partially refreshed buffer
            // as if the frame had been delivered.
            entry.restore_copied_damage(slot, copy_damage, full_damage(physical_w, physical_h));
            return Err(error);
        }
        #[cfg(feature = "gpu")]
        let released_shm = if let BufferSlot::Dmabuf(index) = slot {
            entry.mark_dmabuf_attached(index, &mut state.dmabuf);
            state.dmabuf.busy.insert(entry.dmabuf_buffer_id(index));
            // The surface left the CPU path (the debug overlay closed, or the
            // GPU recovered); its SHM buffers would otherwise stay resident.
            entry.release_shm_buffers()
        } else {
            false
        };
        Self::mark_surface_state_committed(entry, prepared_state);
        if state.idle_inhibition_enabled {
            entry.inhibit_idle(state.idle_inhibit_manager.as_ref(), &qh);
        }
        #[cfg(feature = "gpu")]
        if released_shm {
            state.release_idle_shm_pool();
        }
        Ok(PresentStatus::Presented)
    }

    /// Commit staged surface state without attaching a new SHM buffer. This is
    /// the path used for region-only updates on otherwise idle frames.
    pub(crate) fn commit_surface_state(
        &mut self,
        surface_id: &str,
    ) -> Result<SurfaceStateStatus, PresentationError> {
        if let Some(error) = self.state.connection_lost_error() {
            return Err(error);
        }
        let Some(entry) = self.state.surfaces.get(surface_id) else {
            return Ok(SurfaceStateStatus::SurfaceMissing);
        };
        if !entry.configured {
            return Ok(SurfaceStateStatus::NotReady);
        }
        #[cfg(feature = "gpu")]
        if self.scene_in_flight(surface_id) {
            return Ok(SurfaceStateStatus::NotReady);
        }
        let prepared_state = self.prepare_surface_state(surface_id, None);
        if !prepared_state.has_commit_work() {
            return Ok(SurfaceStateStatus::Unchanged);
        }
        if let Some(entry) = self.state.surfaces.get(surface_id) {
            entry.wl_surface().commit();
        }
        if let Some(entry) = self.state.surfaces.get_mut(surface_id) {
            Self::mark_surface_state_committed(entry, prepared_state);
        }
        Ok(SurfaceStateStatus::Committed)
    }

    /// `frame_extent` is the logical size of the buffer this commit attaches.
    /// A toplevel committing a frame laid out before its latest configure
    /// declares that frame's geometry, not the newer size.
    fn prepare_surface_state(
        &mut self,
        surface_id: &str,
        frame_extent: Option<(u32, u32)>,
    ) -> PreparedSurfaceState {
        let pending_popup_reposition = self
            .state
            .surfaces
            .get_mut(surface_id)
            .and_then(|entry| match &mut entry.role {
                WaylandRole::Popup(role) => role.pending_reposition.take(),
                _ => None,
            });
        let popup_reposition_staged = if let Some(config) = pending_popup_reposition {
            if let Err(error) = self.reposition_popup(surface_id, &config) {
                tracing::warn!("layer_shell: deferred popup reposition for {surface_id} failed: {error}");
                false
            } else {
                true
            }
        } else {
            false
        };
        let qh = self.state.qh.clone();
        let output_size = self.output_logical_size_for_surface(surface_id);
        let state = &mut self.state;
        let Some(entry) = state.surfaces.get_mut(surface_id) else {
            return PreparedSurfaceState::default();
        };
        let layer_commit_staged = if let Some(cfg) = entry.pending_layer_config.take() {
            if let Some(layer_surface) = entry.role.as_layer() {
                apply_config(layer_surface, &cfg);
                true
            } else {
                false
            }
        } else {
            false
        };
        let extent = match frame_extent {
            Some(frame) if matches!(entry.role, WaylandRole::Window(_)) => frame,
            _ => entry.resolved_extent(output_size),
        };
        let content_region = entry.content_input_region_for_extent(extent);
        let input_region = entry.input_region_for_extent(extent);
        let input_region_staged = entry.input_region_needs_commit(input_region)
            && entry.stage_input_region(input_region, &state.compositor_state);
        let opaque_region_staged = entry.stage_opaque_region(&state.compositor_state);
        let blur_staged =
            stage_blur_region(&state.blur_protocols, &state.compositor_state, entry, &qh);
        let geometry = if let WaylandRole::Popup(role) = &entry.role {
            Some(role.placement.geometry_for_extent(entry.padding, extent))
        } else {
            content_region
        };
        let window_geometry = entry.stage_window_geometry(geometry.unwrap_or(DamageRect {
            x: 0,
            y: 0,
            width: extent.0,
            height: extent.1,
        }));
        PreparedSurfaceState {
            input_region,
            input_region_staged,
            opaque_region_staged,
            window_geometry,
            blur_staged,
            layer_commit_staged,
            popup_reposition_staged,
        }
    }

    fn mark_surface_state_committed(entry: &mut SurfaceEntry, prepared: PreparedSurfaceState) {
        entry.pending_ack_commit = false;
        if prepared.input_region_staged {
            entry.mark_input_region_committed(prepared.input_region);
        }
        if prepared.opaque_region_staged {
            entry.mark_opaque_region_committed();
        }
        if prepared.blur_staged {
            entry.blur_region_dirty = false;
        }
        if let Some(geometry) = prepared.window_geometry {
            entry.mark_window_geometry_committed(geometry);
        }
    }

    pub(crate) fn update_opaque_region(
        &mut self,
        surface_id: &str,
        opaque_rect: Option<DamageRect>,
    ) {
        let Some(entry) = self.state.surfaces.get_mut(surface_id) else {
            return;
        };
        let opaque_rect = opaque_rect.filter(|rect| rect.width > 0 && rect.height > 0);
        if entry.pending_opaque_region != opaque_rect {
            entry.pending_opaque_region = opaque_rect;
            entry.opaque_region_dirty = true;
        }
    }

    pub(crate) fn update_pointer_input_rect(
        &mut self,
        surface_id: &str,
        pointer_rect: Option<DamageRect>,
    ) {
        if let Some(entry) = self.state.surfaces.get_mut(surface_id) {
            entry.pointer_input_rect = pointer_rect;
        }
    }

    /// Logical size of the output `surface_id` is on, once the compositor has
    /// placed it there.
    pub(crate) fn output_logical_size(&self, surface_id: &str) -> Option<(u32, u32)> {
        self.output_logical_size_for_surface(surface_id)
    }

    /// The input region currently derived for a surface, for tests and
    /// diagnostics. `None` for an unknown surface or one whose whole area is
    /// content.
    pub(crate) fn input_region(&self, surface_id: &str) -> Option<DamageRect> {
        let output_size = self.output_logical_size_for_surface(surface_id);
        let entry = self.state.surfaces.get(surface_id)?;
        entry.input_region_for_extent(entry.resolved_extent(output_size))
    }

    /// Set the logical-coordinate blur regions for a surface. They are staged
    /// on the preferred blur protocol before the next wl_surface.commit(); an
    /// empty list removes any committed blur and otherwise sends nothing.
    pub(crate) fn update_blur_regions(&mut self, surface_id: &str, blur_regions: Vec<DamageRect>) {
        let Some(entry) = self.state.surfaces.get_mut(surface_id) else {
            return;
        };
        set_pending_blur_regions(
            &mut entry.blur_regions,
            &mut entry.blur_region_dirty,
            blur_regions,
        );
    }

    pub fn surface_size(
        &mut self,
        surface_id: &str,
    ) -> Result<Option<(u32, u32)>, PresentationError> {
        self.dispatch_available()?;

        Ok(self.surface_size_if_known(surface_id))
    }

    pub fn surface_ready_to_present(&self, surface_id: &str) -> bool {
        surface_is_configured_or_missing(&self.state, surface_id)
    }

    pub fn surface_size_if_known(&self, surface_id: &str) -> Option<(u32, u32)> {
        let output_size = self.output_logical_size_for_surface(surface_id);
        self.state
            .surfaces
            .get(surface_id)
            .filter(|entry| entry.configured)
            .map(|entry| resolved_surface_size(entry, output_size))
    }

    pub fn surface_frame_callback_deadline(&self, surface_id: &str) -> Option<Instant> {
        self.state
            .surfaces
            .get(surface_id)?
            .frame_callback_deadline()
    }

    pub fn surface_waiting_for_frame_callback(&self, surface_id: &str) -> bool {
        self.state
            .surfaces
            .get(surface_id)
            .is_some_and(SurfaceEntry::waiting_for_frame_callback)
    }

    pub fn surface_waiting_for_buffer_release(&self, surface_id: &str) -> bool {
        self.state
            .surfaces
            .get(surface_id)
            .is_some_and(SurfaceEntry::waiting_for_buffer_release)
            || self.scene_waiting(surface_id)
    }

    fn scene_waiting(&self, surface_id: &str) -> bool {
        #[cfg(feature = "gpu")]
        {
            self.scene_in_flight(surface_id)
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = surface_id;
            false
        }
    }

    /// Outcomes of frames submitted to the scene worker since the last call.
    /// A frame that did not present must be repainted by the caller.
    pub fn take_scene_completions(&mut self) -> Vec<crate::SceneCompletion> {
        #[cfg(feature = "gpu")]
        {
            self.poll_scene_completions();
            std::mem::take(&mut self.scene_results)
        }
        #[cfg(not(feature = "gpu"))]
        {
            Vec::new()
        }
    }

    pub fn surface_generation(&self, surface_id: &str) -> Option<SurfaceGeneration> {
        self.state
            .surfaces
            .get(surface_id)
            .map(SurfaceEntry::surface_generation)
    }

    pub fn negotiated_capabilities(&self) -> NegotiatedCapabilities {
        self.state.negotiated_capabilities
    }

    pub fn supports_compositor_backdrop_blur(&self) -> bool {
        self.state.blur_protocols.preferred().is_some()
    }

    pub fn surface_scale(&self, surface_id: &str) -> f32 {
        self.state
            .surfaces
            .get(surface_id)
            .map(|entry| {
                mesh_core_render::FractionalScale::new(entry.scale)
                    .render_factor(entry.viewport.is_some())
            })
            .unwrap_or(1.0)
    }

    pub fn surface_needs_full_redraw(&self, surface_id: &str) -> bool {
        self.state
            .surfaces
            .get(surface_id)
            .map(|entry| entry.needs_full_redraw)
            .unwrap_or(false)
    }

    pub fn clear_surface_needs_full_redraw(&mut self, surface_id: &str) {
        if let Some(entry) = self.state.surfaces.get_mut(surface_id) {
            entry.needs_full_redraw = false;
        }
    }
}

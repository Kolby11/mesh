use super::state::{FrameCallbackData, PresentationFeedbackData};
use super::*;
use mesh_core_render::DamageRect;
use mesh_core_surface_policy::SurfacePolicyDiff;
use smallvec::{SmallVec, smallvec};
use std::sync::Arc;

const MAX_FRAME_CALLBACK_WAIT: Duration = Duration::from_millis(50);
/// Doublings of the wait while the compositor keeps withholding callbacks.
const MAX_WITHHELD_FRAME_DOUBLINGS: u32 = 4;

/// How long a commit waits for its frame callback before painting anyway.
/// A compositor may leave a callback pending by mistake, so a frame is never
/// held for long; but it also withholds them on purpose from surfaces nobody
/// can see (covered, on a hidden workspace, output off). Each commit made
/// without the previous callback doubles the wait, so an invisible surface
/// settles to a little over one paint a second instead of twenty, and the
/// first callback the compositor sends restores the normal pace.
fn frame_callback_wait(withheld_frames: u32) -> Duration {
    MAX_FRAME_CALLBACK_WAIT * 2_u32.pow(withheld_frames.min(MAX_WITHHELD_FRAME_DOUBLINGS))
}

/// Generation state retained by one live compositor object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SurfaceGenerations {
    object: u64,
    configure: u64,
    frame: u64,
    allocated_buffer_generation: u64,
    committed_buffer_generation: u64,
    output_generation: u64,
    pending_frame: Option<u64>,
}

impl SurfaceGenerations {
    pub(super) fn new(object: u64) -> Self {
        Self {
            object,
            configure: 0,
            frame: 0,
            allocated_buffer_generation: 0,
            committed_buffer_generation: 0,
            output_generation: 0,
            pending_frame: None,
        }
    }

    pub(super) fn accept_configure(&mut self) -> bool {
        let Some(configure) = self.configure.checked_add(1) else {
            return false;
        };
        self.configure = configure;
        true
    }

    pub(super) fn allocate_buffer(&mut self) -> Result<u64, PresentationError> {
        let generation = self
            .allocated_buffer_generation
            .checked_add(1)
            .ok_or_else(|| PresentationError::BufferAlloc("buffer generation exhausted".into()))?;
        self.allocated_buffer_generation = generation;
        Ok(generation)
    }

    pub(super) fn commit_buffer(&mut self, generation: u64) {
        debug_assert!(
            generation != 0 && generation <= self.allocated_buffer_generation,
            "committed buffer generation must refer to an allocated slot"
        );
        self.committed_buffer_generation = generation;
    }

    pub(super) fn advance_output(&mut self) -> bool {
        let Some(generation) = self.output_generation.checked_add(1) else {
            return false;
        };
        self.output_generation = generation;
        true
    }

    pub(super) fn begin_frame(
        &mut self,
        surface_id: &str,
        buffer_generation: u64,
    ) -> Result<FrameCallbackData, PresentationError> {
        if buffer_generation == 0 || buffer_generation > self.allocated_buffer_generation {
            return Err(PresentationError::BufferAttach(
                "frame references an unknown buffer generation".into(),
            ));
        }
        let frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| PresentationError::BufferAttach("frame generation exhausted".into()))?;
        self.frame = frame;
        self.pending_frame = Some(self.frame);
        Ok(FrameCallbackData {
            surface_id: Arc::from(surface_id),
            object_generation: self.object,
            frame_generation: self.frame,
            buffer_generation,
        })
    }

    pub(super) fn complete_frame(&mut self, callback: &FrameCallbackData) -> bool {
        if callback.object_generation != self.object
            || self.pending_frame != Some(callback.frame_generation)
        {
            return false;
        }
        self.pending_frame = None;
        true
    }

    pub(super) fn has_pending_frame(&self) -> bool {
        self.pending_frame.is_some()
    }

    pub(super) fn snapshot(self) -> SurfaceGeneration {
        SurfaceGeneration {
            object: self.object,
            configure: self.configure,
            frame: self.frame,
            buffer: self.committed_buffer_generation,
            output: self.output_generation,
        }
    }
}

/// The compositor-side object backing a [`SurfaceEntry`]. Layer surfaces own
/// shell chrome (panels, launchers, overlays); windows are `xdg_toplevel`s the
/// compositor manages like any application window; popups are `xdg_popup`
/// children promoted from a `<popover>`. All three expose a `wl_surface`, so the
/// entire SHM buffer / present / scale / input path below is shared — only
/// creation, configuration, and teardown differ.
pub(in crate::wayland_surface) enum WaylandRole {
    Layer(LayerSurface),
    Window(WindowRole),
    Popup(PopupRole),
    Lock(LockRole),
}

/// An `ext_session_lock_surface_v1` covering one output while the session is
/// locked. The compositor configures it to the output size.
pub(in crate::wayland_surface) struct LockRole {
    pub(in crate::wayland_surface) surface:
        smithay_client_toolkit::session_lock::SessionLockSurface,
    pub(in crate::wayland_surface) output: wl_output::WlOutput,
    pub(in crate::wayland_surface) compositor_size: Option<(u32, u32)>,
}

pub(in crate::wayland_surface) struct WindowRole {
    pub(in crate::wayland_surface) window: Window,
    /// Size the compositor last configured, when it named one. `None` until the
    /// first sized configure arrives — a toplevel's initial configure usually
    /// carries no size, meaning "pick your own", which is when the CSS-measured
    /// content size is authoritative. After that the compositor's size wins;
    /// this is the inverse of the layer-shell direction.
    pub(in crate::wayland_surface) compositor_size: Option<(u32, u32)>,
    /// Last size hints handed to `xdg_toplevel`, so identical hints aren't
    /// re-sent on every frame.
    pub(in crate::wayland_surface) applied_size_hints: Option<WindowSizeHints>,
    /// Last window geometry committed via `xdg_surface.set_window_geometry`.
    pub(in crate::wayland_surface) applied_geometry: Option<DamageRect>,
    /// `xdg_toplevel` states from the last configure, projected by the shell
    /// onto the surface tree as CSS state.
    pub(in crate::wayland_surface) states: WindowStates,
}

/// The two kinds of surface a popup can be parented to, kept apart because
/// each is attached by a different protocol call.
pub(super) enum PopupParent {
    Layer(LayerSurface),
    Window(xdg_surface::XdgSurface),
}

/// The `xdg_toplevel` min/max size pair. `None` on either side means "no
/// constraint" — the compositor is free to pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::wayland_surface) struct WindowSizeHints {
    min: Option<(u32, u32)>,
    max: Option<(u32, u32)>,
}

pub(in crate::wayland_surface) struct PopupRole {
    pub(in crate::wayland_surface) popup: Popup,
    /// `surface_id` of the parent surface this popup is a child of. The parent
    /// may be either a layer surface or a window.
    pub(in crate::wayland_surface) parent_id: String,
    /// Object generation of the parent at popup creation. A logical surface
    /// id can survive role replacement, but the existing xdg parent cannot.
    pub(in crate::wayland_surface) parent_object_generation: u64,
    pub(in crate::wayland_surface) placement: PopupPlacement,
    pub(in crate::wayland_surface) applied_geometry: Option<DamageRect>,
    /// Last compositor-resolved popup position, relative to the parent's
    /// window geometry. Reactive configures may adjust this without a new
    /// shell placement request.
    pub(in crate::wayland_surface) position: (i32, i32),
    pub(in crate::wayland_surface) next_reposition_token: u32,
    pub(in crate::wayland_surface) pending_reposition_token: Option<u32>,
    pub(in crate::wayland_surface) pending_reposition: Option<PopupConfig>,
    /// Hyprland focus grab standing in for the `xdg_popup` grab of a
    /// click-opened popup; see [`PopupFocusGrab`].
    pub(in crate::wayland_surface) focus_grab: Option<HyprlandFocusGrabV1>,
}

/// User data of a popup's Hyprland focus grab. Hyprland moves pointer focus
/// to a popup holding an `xdg_popup` grab and sends no `wl_pointer.enter`
/// back to the parent when the popup is destroyed, so presses on the parent
/// reach no client until the pointer moves. A focus grab whitelisting the
/// popup and its parent leaves pointer focus where the pointer is and still
/// reports a press elsewhere as `cleared`, which dismisses the popup.
#[derive(Debug)]
pub(in crate::wayland_surface) struct PopupFocusGrab {
    pub(in crate::wayland_surface) surface_id: Arc<str>,
}

pub(super) fn next_popup_reposition_token(previous: u32) -> Option<u32> {
    previous.checked_add(1).filter(|token| *token != 0)
}

/// Derive the content input rect inside `extent`, clamping the leading origin
/// when the compositor or output clamp compressed the paint reserve so the
/// input region stays aligned with the shell's clamped `content_origin`.
pub(super) fn content_input_region(
    extent: (u32, u32),
    content_size: (u32, u32),
    padding: SurfacePadding,
    input_passthrough: bool,
) -> Option<DamageRect> {
    if input_passthrough {
        return Some(DamageRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        });
    }
    let width = extent.0.max(1);
    let height = extent.1.max(1);
    let mut rect = padding.content_rect(width, height)?;
    let (content_width, content_height) = content_size;
    rect.width = rect.width.max(content_width.min(width));
    rect.height = rect.height.max(content_height.min(height));
    rect.x = padding.left.min(width.saturating_sub(rect.width));
    rect.y = padding.top.min(height.saturating_sub(rect.height));
    if rect.x == 0 && rect.y == 0 && rect.width == width && rect.height == height {
        return None;
    }
    Some(rect)
}

/// Whether applying `next` over a layer surface should clear `configured` and
/// wait for a fresh compositor configure.
///
/// Only a request that can change the arranged size waits. A compositor owes no
/// configure for an anchor, margin, layer or exclusive-zone change that leaves
/// the size alone, and Hyprland sends none: waiting for one after a dock moved
/// to the opposite edge stopped every later present. When such a change does
/// resize a spanning axis, the compositor sends the new size on its own.
pub(super) fn layer_config_invalidates_configured(
    previous: &SurfaceConfig,
    previous_keyboard_mode: KeyboardMode,
    next: &SurfaceConfig,
    next_keyboard_mode: KeyboardMode,
    configured: bool,
    configured_size: (u32, u32),
    configured_axes: (bool, bool),
) -> bool {
    if !configured {
        return true;
    }
    let change = previous.semantic_diff(previous_keyboard_mode, next, next_keyboard_mode);
    if !change.requires_fresh_configure() {
        return false;
    }
    let old_geom = layer_protocol_geometry(previous);
    let new_geom = layer_protocol_geometry(next);
    if old_geom == new_geom {
        return false;
    }
    let axis_keeps_configured = |old: u32, new: u32, current: u32, axis_configured: bool| {
        new == old
            || (axis_configured
                && new != 0
                && (new == current || (old > current && new > current)))
    };
    !(axis_keeps_configured(
        old_geom.size.0,
        new_geom.size.0,
        configured_size.0,
        configured_axes.0,
    ) && axis_keeps_configured(
        old_geom.size.1,
        new_geom.size.1,
        configured_size.1,
        configured_axes.1,
    ))
}

impl WaylandRole {
    pub(in crate::wayland_surface) fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            WaylandRole::Layer(layer) => layer.wl_surface(),
            WaylandRole::Window(role) => role.window.wl_surface(),
            WaylandRole::Popup(role) => role.popup.wl_surface(),
            WaylandRole::Lock(role) => role.surface.wl_surface(),
        }
    }

    pub(in crate::wayland_surface) fn as_layer(&self) -> Option<&LayerSurface> {
        match self {
            WaylandRole::Layer(layer) => Some(layer),
            _ => None,
        }
    }

    pub(in crate::wayland_surface) fn as_window(&self) -> Option<&Window> {
        match self {
            WaylandRole::Window(role) => Some(&role.window),
            _ => None,
        }
    }

    /// The `xdg_surface` a child popup can be parented to. Layer surfaces have
    /// none (they use `zwlr_layer_surface_v1.get_popup` instead); a window
    /// parents its popups the ordinary xdg-shell way.
    pub(in crate::wayland_surface) fn as_popup_parent_xdg_surface(
        &self,
    ) -> Option<&xdg_surface::XdgSurface> {
        match self {
            WaylandRole::Window(role) => Some(role.window.xdg_surface()),
            _ => None,
        }
    }

    pub(super) fn is_popup(&self) -> bool {
        matches!(self, WaylandRole::Popup(_))
    }

    pub(super) fn is_window(&self) -> bool {
        matches!(self, WaylandRole::Window(_))
    }

    pub(super) fn is_lock(&self) -> bool {
        matches!(self, WaylandRole::Lock(_))
    }
}

/// A prepared presentation buffer of one surface.
#[derive(Debug, Clone, Copy)]
pub(super) enum BufferSlot {
    Shm(usize),
    #[cfg(feature = "gpu")]
    Dmabuf(usize),
}

pub(in crate::wayland_surface) struct SurfaceEntry {
    pub(in crate::wayland_surface) idle_inhibitor: Option<ZwpIdleInhibitorV1>,
    pub(in crate::wayland_surface) role: WaylandRole,
    pub(in crate::wayland_surface) cfg: SurfaceConfig,
    pub(super) layer_namespace: Option<String>,
    pub(in crate::wayland_surface) applied_keyboard_mode: KeyboardMode,
    pub(in crate::wayland_surface) width: u32,
    pub(in crate::wayland_surface) height: u32,
    /// Which axes the latest layer configure sized. A zero axis leaves the
    /// size to the client, so `width`/`height` keep the request there.
    pub(in crate::wayland_surface) configured_axes: (bool, bool),
    pub(in crate::wayland_surface) configured: bool,
    pub(in crate::wayland_surface) pending_layer_config: Option<SurfaceConfig>,
    pub(in crate::wayland_surface) pending_ack_commit: bool,
    /// Set until title/app_id have been pushed to the toplevel once. The first
    /// `apply_config` after creation sees a config equal to the one the entry
    /// was constructed with, so identity would otherwise never be sent.
    applied_window_identity_pending: bool,
    shm_buffers: Vec<SurfaceShmBuffer>,
    shm_buffer_bytes: usize,
    shm_pool_config: Option<ShmPoolConfig>,
    next_shm_buffer: usize,
    #[cfg(feature = "gpu")]
    dmabuf_ring: DmabufRing,
    buffer_backpressured: bool,
    pub(in crate::wayland_surface) frame_pending_since: Option<Instant>,
    /// Commits made in a row while the previous frame callback was pending.
    withheld_frames: u32,
    generations: SurfaceGenerations,
    pub(in crate::wayland_surface) scale: f32,
    pub(in crate::wayland_surface) needs_full_redraw: bool,
    pub(in crate::wayland_surface) fractional_scale: Option<WpFractionalScaleV1>,
    pub(in crate::wayland_surface) viewport: Option<WpViewport>,
    pub(in crate::wayland_surface) blur_object: Option<SurfaceBlurObject>,
    pub(in crate::wayland_surface) blur_regions: Vec<DamageRect>,
    pub(in crate::wayland_surface) blur_region_dirty: bool,
    /// Desired opaque region staged by the shell. It becomes committed only
    /// after the next successful wl_surface commit.
    pub(in crate::wayland_surface) pending_opaque_region: Option<DamageRect>,
    pub(in crate::wayland_surface) opaque_region_dirty: bool,
    /// Which part of this surface is paint-only reserve. Copied from the
    /// config/popup-config that sized the surface, and the *only* input the
    /// input region is derived from — see [`SurfacePadding`].
    pub(in crate::wayland_surface) padding: SurfacePadding,
    /// Accept no pointer input anywhere on the surface; see
    /// [`PopupConfig::input_passthrough`](crate::wayland_surface::PopupConfig).
    pub(in crate::wayland_surface) input_passthrough: bool,
    /// The part of the content that takes pointer input, in content
    /// coordinates, when the content restricts it (a pointer-transparent
    /// root). Pushed by the shell before every present and intersected with
    /// the content rect, so it cannot outlive the content that declared it.
    pub(in crate::wayland_surface) pointer_input_rect: Option<DamageRect>,
    /// The input region last committed to the compositor, in surface-local
    /// logical coordinates. `Some(None)` means "whole-surface input has been
    /// committed"; the outer `None` means nothing has been committed yet, which
    /// is what forces a freshly created (or recreated) surface to publish its
    /// region again instead of inheriting a stale "already applied" belief.
    pub(in crate::wayland_surface) applied_input_region: Option<Option<DamageRect>>,
    /// All outputs this surface's `wl_surface` currently overlaps, tracked via
    /// `wl_surface::enter`/`leave`. The most recent member is used when one
    /// logical output extent is required for geometry resolution.
    pub(in crate::wayland_surface) outputs: crate::OutputMembership<wl_output::WlOutput>,
}

impl SurfaceEntry {
    pub(super) fn new(
        role: WaylandRole,
        cfg: SurfaceConfig,
        applied_keyboard_mode: KeyboardMode,
        object_generation: u64,
    ) -> Self {
        Self {
            idle_inhibitor: None,
            role,
            width: cfg.surface_size().0,
            height: cfg.surface_size().1,
            configured_axes: (false, false),
            padding: cfg.padding(),
            input_passthrough: false,
            cfg,
            applied_keyboard_mode,
            configured: false,
            pending_layer_config: None,
            pending_ack_commit: false,
            applied_window_identity_pending: true,
            layer_namespace: None,
            shm_buffers: Vec::new(),
            shm_buffer_bytes: 0,
            shm_pool_config: None,
            next_shm_buffer: 0,
            #[cfg(feature = "gpu")]
            dmabuf_ring: DmabufRing::default(),
            buffer_backpressured: false,
            frame_pending_since: None,
            withheld_frames: 0,
            generations: SurfaceGenerations::new(object_generation),
            scale: 1.0,
            needs_full_redraw: false,
            fractional_scale: None,
            viewport: None,
            blur_object: None,
            blur_regions: Vec::new(),
            blur_region_dirty: false,
            pending_opaque_region: None,
            opaque_region_dirty: false,
            applied_input_region: None,
            pointer_input_rect: None,
            outputs: crate::OutputMembership::default(),
        }
    }

    pub(in crate::wayland_surface) fn wl_surface(&self) -> &wl_surface::WlSurface {
        self.role.wl_surface()
    }

    pub(in crate::wayland_surface) fn accept_configure(&mut self) {
        if self.generations.accept_configure() {
            self.configured = true;
        } else {
            tracing::error!(
                object_generation = self.generations.snapshot().object,
                "layer_shell: configure generation exhausted"
            );
            self.configured = false;
        }
    }

    pub(in crate::wayland_surface) fn surface_generation(&self) -> SurfaceGeneration {
        self.generations.snapshot()
    }

    /// Adopt a new output membership. The compositor can send enter/leave in
    /// either order while a surface moves between outputs, so all live
    /// associations are retained and only real membership/order changes
    /// advance the output generation. A changed association requires a full
    /// redraw because output-dependent size and scale inputs may have changed
    /// even when the retained tree did not.
    pub(in crate::wayland_surface) fn enter_output(&mut self, output: wl_output::WlOutput) -> bool {
        if !self.outputs.enter(output) {
            return false;
        }
        self.mark_output_revision_changed()
    }

    pub(in crate::wayland_surface) fn leave_output(
        &mut self,
        output: &wl_output::WlOutput,
    ) -> bool {
        if !self.outputs.leave(output) {
            return false;
        }
        self.mark_output_revision_changed()
    }

    pub(in crate::wayland_surface) fn is_on_output(&self, output: &wl_output::WlOutput) -> bool {
        self.outputs.contains(output)
    }

    pub(in crate::wayland_surface) fn active_output(&self) -> Option<&wl_output::WlOutput> {
        self.outputs.active()
    }

    /// Invalidate output-dependent presentation state after the compositor
    /// revises an output's mode, scale, or logical geometry.
    pub(in crate::wayland_surface) fn mark_output_revision_changed(&mut self) -> bool {
        if !self.generations.advance_output() {
            tracing::error!(
                object_generation = self.generations.snapshot().object,
                "layer_shell: output generation exhausted"
            );
        }
        self.needs_full_redraw = true;
        true
    }

    pub(in crate::wayland_surface) fn complete_frame_callback(
        &mut self,
        callback: &FrameCallbackData,
    ) -> bool {
        // Any callback, even for an older commit, shows the compositor is
        // presenting this surface again.
        self.withheld_frames = 0;
        if !self.generations.complete_frame(callback) {
            return false;
        }
        self.frame_pending_since = None;
        true
    }

    pub(in crate::wayland_surface) fn destroy_auxiliary_protocol_objects(&self) {
        if let Some(inhibitor) = self.idle_inhibitor.as_ref() {
            inhibitor.destroy();
        }
        if let Some(viewport) = self.viewport.as_ref() {
            viewport.destroy();
        }
        if let Some(fractional_scale) = self.fractional_scale.as_ref() {
            fractional_scale.destroy();
        }
        if let Some(blur) = self.blur_object.as_ref() {
            blur.destroy();
        }
        if let WaylandRole::Popup(PopupRole {
            focus_grab: Some(grab),
            ..
        }) = &self.role
        {
            grab.destroy();
        }
    }

    /// Resolve the one logical extent used by paint, protocol attach, and
    /// surface-state preparation. Layer-shell can report zero for a spanning
    /// axis, in which case the output size is part of the authoritative
    /// extent; windows and popups use their compositor-configured size.
    pub(super) fn resolved_extent(&self, output_size: Option<(u32, u32)>) -> (u32, u32) {
        resolved_surface_size(self, output_size)
    }

    /// The input region this surface should currently have: its resolved
    /// logical extent minus the reserve it declared. When the compositor
    /// configured less than content plus reserve, the reserve gives way
    /// first, as it does in the shell's paint extent, so the content keeps
    /// its input.
    ///
    /// Derived on every commit rather than pushed by the shell. A derived value
    /// cannot be missed by a caller, cannot be dropped because the surface did
    /// not exist yet, and is automatically re-established when the compositor
    /// object is torn down and recreated (role swap, window hide/show) — the
    /// three ways this has regressed before.
    pub(in crate::wayland_surface) fn content_input_region_for_extent(
        &self,
        extent: (u32, u32),
    ) -> Option<DamageRect> {
        content_input_region(
            extent,
            self.cfg.content_size(),
            self.padding,
            self.input_passthrough,
        )
    }

    /// The input region: the content region of `extent`, narrowed to the
    /// pointer rect when the content declared one.
    pub(in crate::wayland_surface) fn input_region_for_extent(
        &self,
        extent: (u32, u32),
    ) -> Option<DamageRect> {
        let content = self.content_input_region_for_extent(extent);
        let Some(pointer) = self.pointer_input_rect else {
            return content;
        };
        let content = content.unwrap_or(DamageRect {
            x: 0,
            y: 0,
            width: extent.0,
            height: extent.1,
        });
        Some(crate::restrict_to_pointer_rect(content, pointer))
    }

    pub(super) fn needs_reconfigure(
        &self,
        cfg: &SurfaceConfig,
        keyboard_mode: KeyboardMode,
    ) -> bool {
        !self.configured || !self.config_change(cfg, keyboard_mode).is_noop()
    }

    pub(super) fn config_change(
        &self,
        cfg: &SurfaceConfig,
        keyboard_mode: KeyboardMode,
    ) -> SurfacePolicyDiff {
        self.cfg.semantic_diff(self.applied_keyboard_mode, cfg, keyboard_mode)
    }

    pub(super) fn apply_config(&mut self, cfg: SurfaceConfig, keyboard_mode: KeyboardMode) {
        // Adopt the reserve before anything can return early: the padding is
        // client-side state with no protocol request of its own, and a config
        // that changed only the reserve must still reach `content_input_region`.
        self.padding = cfg.padding();
        // A toplevel takes title/app_id/size-hint requests instead of the
        // layer-shell placement requests, and never invalidates `configured`
        // for them: the compositor is not obliged to answer a title change with
        // a fresh configure, and blocking presents until it does would freeze
        // the window.
        if self.role.is_window() {
            self.apply_window_config(cfg, keyboard_mode);
            return;
        }
        // Layer-shell config (anchor/layer/size/margins) only applies to layer
        // surfaces. Popups are positioned by their `xdg_positioner`, never by
        // these requests, so there is nothing to apply for the popup role.
        let Some(layer_surface) = self.role.as_layer() else {
            return;
        };
        let change = self.cfg.semantic_diff(self.applied_keyboard_mode, &cfg, keyboard_mode);
        let old_protocol = layer_protocol_geometry(&self.cfg);
        let new_protocol = layer_protocol_geometry(&cfg);
        let requires_fresh_configure = layer_config_invalidates_configured(
            &self.cfg,
            self.applied_keyboard_mode,
            &cfg,
            keyboard_mode,
            self.configured,
            (self.width, self.height),
            self.configured_axes,
        );
        let protocol_unchanged =
            self.configured && old_protocol == new_protocol && self.applied_keyboard_mode == keyboard_mode;
        tracing::debug!(
            namespace = %cfg.namespace,
            change = ?change.change,
            requires_fresh_configure,
            protocol_unchanged,
            old_wire = ?self.cfg.wire_size,
            new_wire = ?cfg.wire_size,
            "layer_shell: applying layer config"
        );
        let atomic_fixed_resize =
            self.configured && new_protocol.size.0 > 0 && new_protocol.size.1 > 0;
        if !protocol_unchanged {
            let effective_cfg = cfg.with_keyboard_mode(keyboard_mode);
            if atomic_fixed_resize {
                self.width = new_protocol.size.0;
                self.height = new_protocol.size.1;
                self.configured_axes = (true, true);
                self.pending_layer_config = Some(effective_cfg);
            } else {
                self.pending_layer_config = None;
                apply_config(layer_surface, &effective_cfg);
                layer_surface.commit();
            }
        }
        self.cfg = cfg;
        self.applied_keyboard_mode = keyboard_mode;
        // Geometry/layout reconfiguration can require a fresh layer-shell
        // configure before another buffer attach. Keyboard interactivity-only
        // changes, identical wire geometry, and fixed sizes already clamped by
        // the compositor do not: compositors like sway skip sending another
        // configure when the arranged box does not change, so clearing
        // `configured` would stall every subsequent present and input update.
        // An already-mapped fixed-size layer stages `set_size` so it commits
        // atomically alongside the resized buffer instead of moving the
        // container one frame ahead of its pixels.
        if requires_fresh_configure && !atomic_fixed_resize {
            self.configured = false;
        }
    }

    /// Apply the toplevel-facing half of a [`SurfaceConfig`].
    ///
    /// `cfg.extent.content_size()` is the CSS-measured *content* size. For a
    /// window they are a request, not a decision: they seed the initial size,
    /// and nothing more — unless the surface is declared non-resizable, in
    /// which case reporting them as both min and max pins the window to its
    /// content.
    ///
    /// A resizable window deliberately sends *no* min size. The measured size
    /// is a component's natural size, not its minimum; publishing it as
    /// `set_min_size` would let the user grow a window but never shrink it, and
    /// would fight a tiling compositor over every layout.
    fn apply_window_config(&mut self, cfg: SurfaceConfig, keyboard_mode: KeyboardMode) {
        let Some(window) = self.role.as_window() else {
            return;
        };
        let window = window.clone();

        if cfg.window.title != self.cfg.window.title || self.applied_window_identity_pending {
            window.set_title(cfg.window.title.clone());
        }
        if cfg.window.app_id != self.cfg.window.app_id || self.applied_window_identity_pending {
            window.set_app_id(cfg.window.app_id.clone());
        }
        self.applied_window_identity_pending = false;

        let content = cfg.content_size();
        let pinned = (!cfg.window.resizable).then_some(content);
        let hints = WindowSizeHints {
            min: pinned,
            max: pinned,
        };
        if let WaylandRole::Window(role) = &mut self.role
            && role.applied_size_hints != Some(hints)
        {
            window.set_min_size(hints.min);
            window.set_max_size(hints.max);
            role.applied_size_hints = Some(hints);
        }

        self.cfg = cfg;
        self.applied_keyboard_mode = keyboard_mode;
        window.commit();
        tracing::debug!(
            configured = self.configured,
            width = self.cfg.content_size().0,
            height = self.cfg.content_size().1,
            "layer_shell: window config committed"
        );
    }

    /// Tell the compositor which part of the buffer is the window proper.
    ///
    /// The compositor places and constrains this geometry instead of the
    /// transparent shadow/filter reserves of a popup's buffer. Input regions
    /// use the same content rectangle, except for pointer-transparent tooltips.
    pub(super) fn stage_window_geometry(&self, content: DamageRect) -> Option<DamageRect> {
        let (xdg_surface, applied_geometry) = match &self.role {
            WaylandRole::Window(role) => (role.window.xdg_surface(), role.applied_geometry),
            WaylandRole::Popup(role) => (role.popup.xdg_surface(), role.applied_geometry),
            _ => return None,
        };
        let geometry = DamageRect {
            x: content.x,
            y: content.y,
            width: content.width.max(1),
            height: content.height.max(1),
        };
        if applied_geometry == Some(geometry) {
            return None;
        }
        xdg_surface.set_window_geometry(
            content.x as i32,
            content.y as i32,
            geometry.width as i32,
            geometry.height as i32,
        );
        Some(geometry)
    }

    pub(super) fn mark_window_geometry_committed(&mut self, geometry: DamageRect) {
        match &mut self.role {
            WaylandRole::Window(role) => role.applied_geometry = Some(geometry),
            WaylandRole::Popup(role) => role.applied_geometry = Some(geometry),
            _ => {}
        }
    }

    pub(super) fn input_region_needs_commit(&self, input_region: Option<DamageRect>) -> bool {
        self.applied_input_region != Some(input_region)
    }

    pub(super) fn stage_input_region(
        &self,
        input_region: Option<DamageRect>,
        compositor_state: &CompositorState,
    ) -> bool {
        let Some(rect) = input_region else {
            self.wl_surface().set_input_region(None);
            return true;
        };
        let Ok(region) = Region::new(compositor_state) else {
            return false;
        };
        region.add(
            rect.x as i32,
            rect.y as i32,
            rect.width as i32,
            rect.height as i32,
        );
        self.wl_surface().set_input_region(Some(region.wl_region()));
        true
    }

    pub(super) fn mark_input_region_committed(&mut self, region: Option<DamageRect>) {
        self.applied_input_region = Some(region);
    }

    pub(super) fn stage_opaque_region(&self, compositor_state: &CompositorState) -> bool {
        if !self.opaque_region_dirty {
            return false;
        }
        let Some(rect) = self.pending_opaque_region else {
            self.wl_surface().set_opaque_region(None);
            return true;
        };
        let Ok(region) = Region::new(compositor_state) else {
            return false;
        };
        region.add(
            rect.x as i32,
            rect.y as i32,
            rect.width as i32,
            rect.height as i32,
        );
        self.wl_surface()
            .set_opaque_region(Some(region.wl_region()));
        true
    }

    pub(super) fn mark_opaque_region_committed(&mut self) {
        self.opaque_region_dirty = false;
    }

    pub(super) fn copy_into_shm_buffer(
        &mut self,
        pool: &mut SlotPool,
        bytes_held_by_others: usize,
        src: &[u8],
        width: u32,
        height: u32,
        damage: &[DamageRect],
    ) -> Result<Option<(usize, SmallVec<[DamageRect; MAX_PROTOCOL_DAMAGE_RECTS]>)>, PresentationError>
    {
        let width = width.max(1);
        let height = height.max(1);
        let full = full_damage(width, height);
        let pool_config = try_shm_pool_config_for(width, height, self.viewport.is_some())?;
        if self.shm_pool_config != Some(pool_config) {
            self.shm_buffers.clear();
            self.shm_buffer_bytes = 0;
            self.next_shm_buffer = 0;
            self.buffer_backpressured = false;
            self.shm_pool_config = Some(pool_config);
        }

        while self.shm_buffers.len() < SHM_BUFFER_POOL_DEPTH {
            if self.shm_buffer_bytes > MAX_SHM_SURFACE_BYTES.saturating_sub(pool_config.bytes)
                || !shm_allocation_allowed(
                    pool.len(),
                    bytes_held_by_others + self.shm_buffer_bytes,
                    pool_config.bytes,
                )
            {
                return Err(PresentationError::BufferAlloc(format!(
                    "SHM pool budget exceeded while allocating {}x{} ({} bytes)",
                    pool_config.width, pool_config.height, pool_config.bytes
                )));
            }
            let generation = self.generations.allocate_buffer()?;
            self.shm_buffers.push(create_surface_shm_buffer(
                pool,
                pool_config,
                full,
                generation,
            )?);
            self.shm_buffer_bytes += pool_config.bytes;
        }

        for slot in &mut self.shm_buffers {
            extend_pending_damage(&mut slot.pending_damage, damage, full);
        }

        let len = self.shm_buffers.len();
        for offset in 0..len {
            let index = (self.next_shm_buffer + offset) % len;
            if let Some(canvas) = pool.canvas(&self.shm_buffers[index].buffer) {
                let copy_damage = std::mem::take(&mut self.shm_buffers[index].pending_damage);
                for rect in &copy_damage {
                    if let Err(error) = copy_bgra_damage_to_canvas(
                        src,
                        canvas,
                        width,
                        height,
                        pool_config.width,
                        *rect,
                    ) {
                        restore_pending_damage(
                            &mut self.shm_buffers[index].pending_damage,
                            &copy_damage,
                            full,
                        );
                        return Err(PresentationError::BufferCopy(error.to_string()));
                    }
                }
                self.next_shm_buffer = (index + 1) % self.shm_buffers.len();
                self.buffer_backpressured = false;
                // When a buffer is reused while older frame callbacks are still
                // outstanding, `pending_damage` can be larger than the current
                // frame's damage. We must report the region we actually copied
                // into this buffer, otherwise the compositor may keep showing
                // stale pixels outside `frame_damage`.
                return Ok(Some((index, copy_damage)));
            }
        }

        if self.shm_buffers.len() >= SHM_BUFFER_POOL_MAX {
            // The compositor still owns every slot. No allocation failed: this
            // is ordinary Wayland backpressure (notably for occluded/offscreen
            // surfaces whose frame callbacks and releases may be throttled).
            // Let the present boundary return NotReady so the shell retains
            // this frame's damage and retries after dispatching more events.
            self.buffer_backpressured = true;
            return Ok(None);
        }

        if self.shm_buffer_bytes > MAX_SHM_SURFACE_BYTES.saturating_sub(pool_config.bytes)
            || !shm_allocation_allowed(
                    pool.len(),
                    bytes_held_by_others + self.shm_buffer_bytes,
                    pool_config.bytes,
                )
        {
            return Err(PresentationError::BufferAlloc(format!(
                "SHM pool budget exceeded while allocating {}x{} ({} bytes)",
                pool_config.width, pool_config.height, pool_config.bytes
            )));
        }

        let index = self.shm_buffers.len();
        let generation = self.generations.allocate_buffer()?;
        let (wl_buffer, canvas) = pool
            .create_buffer(
                pool_config.width as i32,
                pool_config.height as i32,
                pool_config.stride,
                wl_shm::Format::Argb8888,
            )
            .map_err(|e| PresentationError::BufferAlloc(format!("create_buffer: {e}")))?;
        copy_bgra_to_canvas(src, canvas, width, height, pool_config.width)
            .map_err(|error| PresentationError::BufferCopy(error.to_string()))?;
        self.shm_buffers.push(SurfaceShmBuffer {
            generation,
            buffer: wl_buffer,
            pending_damage: SmallVec::new(),
        });
        self.shm_buffer_bytes += pool_config.bytes;
        self.next_shm_buffer = (index + 1) % self.shm_buffers.len();
        self.buffer_backpressured = false;
        Ok(Some((index, smallvec![full])))
    }

    /// Drop this surface's SHM buffers. A buffer the compositor still reads
    /// is destroyed when it releases it. Returns whether any were held.
    pub(super) fn release_shm_buffers(&mut self) -> bool {
        let held = !self.shm_buffers.is_empty();
        self.shm_buffers.clear();
        self.shm_buffer_bytes = 0;
        self.shm_pool_config = None;
        self.next_shm_buffer = 0;
        held
    }

    pub(super) fn shm_buffer_bytes(&self) -> usize {
        self.shm_buffer_bytes
    }

    pub(in crate::wayland_surface) fn holds_shm_buffers(&self) -> bool {
        !self.shm_buffers.is_empty()
    }

    #[cfg(feature = "gpu")]
    pub(in crate::wayland_surface) fn retire_dmabuf_buffers(
        &mut self,
        dmabuf: &mut DmabufProtocol,
    ) {
        self.dmabuf_ring.retire(dmabuf);
    }

    #[cfg(feature = "gpu")]
    pub(super) fn dmabuf_slot_available(&self, busy: &std::collections::HashSet<ObjectId>) -> bool {
        self.dmabuf_ring.has_free_slot(busy)
    }

    #[cfg(feature = "gpu")]
    pub(super) fn mark_buffer_backpressured(&mut self) {
        self.buffer_backpressured = true;
    }

    #[cfg(feature = "gpu")]
    pub(super) fn copy_into_dmabuf_buffer(
        &mut self,
        dmabuf: &mut DmabufProtocol,
        qh: &QueueHandle<State>,
        output: mesh_core_render::gpu::scene::GpuSceneOutput,
    ) -> Result<Option<(usize, SmallVec<[DamageRect; MAX_PROTOCOL_DAMAGE_RECTS]>)>, PresentationError>
    {
        let prepared = self
            .dmabuf_ring
            .prepare(dmabuf, qh, &mut self.generations, output)?;
        self.buffer_backpressured = prepared.is_none();
        Ok(prepared)
    }

    #[cfg(feature = "gpu")]
    pub(super) fn mark_dmabuf_attached(&self, index: usize, dmabuf: &mut DmabufProtocol) {
        self.dmabuf_ring.mark_attached(index, dmabuf);
    }

    #[cfg(feature = "gpu")]
    pub(super) fn dmabuf_buffer_id(&self, index: usize) -> ObjectId {
        self.dmabuf_ring.slot(index).buffer().id()
    }

    pub(super) fn attach_buffer(
        &mut self,
        qh: &QueueHandle<State>,
        presentation: Option<&WpPresentation>,
        surface_id: &str,
        slot: BufferSlot,
        logical_width: u32,
        logical_height: u32,
        physical_width: u32,
        physical_height: u32,
        damage_rects: &[DamageRect],
        copy_damage: &[DamageRect],
        scale: f32,
        submitted_at: Instant,
        origins: crate::PresentationOrigins,
    ) -> Result<(), PresentationError> {
        let wl_surface = self.role.wl_surface();
        // Activate the slot before staging any other surface state. If the
        // activation fails, the caller restores the copied damage and no
        // partially prepared commit is acknowledged as presented.
        let buffer_generation = match slot {
            BufferSlot::Shm(index) => {
                self.shm_buffers[index]
                    .buffer
                    .attach_to(wl_surface)
                    .map_err(|error| PresentationError::BufferAttach(error.to_string()))?;
                self.shm_buffers[index].generation
            }
            #[cfg(feature = "gpu")]
            BufferSlot::Dmabuf(index) => {
                wl_surface.attach(Some(self.dmabuf_ring.slot(index).buffer()), 0, 0);
                self.dmabuf_ring.generation(index)
            }
        };

        // `copy_damage` is everything copied into this buffer: the current
        // frame plus damage accumulated while the slot was busy. Report the
        // disjoint union of both, clipped to the buffer, so a rect is never
        // sent twice and the per-commit budget is not halved.
        let mut reported = mesh_core_render::DeviceDamage::default();
        for rect in damage_rects.iter().chain(copy_damage) {
            reported.add(clip_damage_rect_to_buffer(
                *rect,
                physical_width,
                physical_height,
            ));
        }
        let clipped_damage = reported.rects();

        let protocol_damage =
            protocol_damage_rects(clipped_damage, physical_width, physical_height);
        for rect in protocol_damage.iter().copied() {
            wl_surface.damage_buffer(
                rect.x as i32,
                rect.y as i32,
                rect.width as i32,
                rect.height as i32,
            );
        }

        let buffer_scale = mesh_core_render::FractionalScale::new(scale)
            .protocol_buffer_scale(self.viewport.is_some());
        wl_surface.set_buffer_scale(buffer_scale);

        // Viewporter source coordinates apply *after* buffer scaling. Crop the
        // rounded SHM allocation to the actual rendered extent, then scale that
        // source to the authoritative logical size. Without a viewport, pool
        // configs stay exact-sized so this branch is not needed.
        if let Some(ref viewport) = self.viewport {
            let (source_width, source_height) =
                viewport_source_dimensions(physical_width, physical_height, buffer_scale);
            viewport.set_source(0.0, 0.0, source_width, source_height);
            viewport.set_destination(logical_width as i32, logical_height as i32);
        }

        let callback = self
            .generations
            .begin_frame(surface_id, buffer_generation)?;
        wl_surface.frame(qh, callback);
        if let Some(presentation) = presentation {
            presentation.feedback(
                wl_surface,
                qh,
                PresentationFeedbackData {
                    surface_id: Arc::from(surface_id),
                    committed_at: Instant::now(),
                    submitted_at,
                    origins,
                },
            );
        }
        wl_surface.commit();
        self.pending_layer_config = None;
        self.pending_ack_commit = false;
        self.generations.commit_buffer(buffer_generation);
        if self.frame_pending_since.is_some() {
            self.withheld_frames = self.withheld_frames.saturating_add(1);
        }
        self.frame_pending_since = Some(Instant::now());
        self.width = logical_width;
        self.height = logical_height;
        Ok(())
    }

    pub(super) fn restore_copied_damage(
        &mut self,
        slot: BufferSlot,
        copied_damage: &[DamageRect],
        bounds: DamageRect,
    ) {
        match slot {
            BufferSlot::Shm(index) => {
                if let Some(buffer) = self.shm_buffers.get_mut(index) {
                    restore_pending_damage(&mut buffer.pending_damage, copied_damage, bounds);
                }
            }
            #[cfg(feature = "gpu")]
            BufferSlot::Dmabuf(index) => {
                self.dmabuf_ring
                    .restore_damage(index, copied_damage, bounds);
            }
        }
    }

    pub(in crate::wayland_surface) fn frame_callback_deadline(&self) -> Option<Instant> {
        if !self.generations.has_pending_frame() {
            return None;
        }
        self.frame_pending_since?
            .checked_add(frame_callback_wait(self.withheld_frames))
    }

    pub(in crate::wayland_surface) fn waiting_for_frame_callback(&self) -> bool {
        self.frame_callback_deadline()
            .is_some_and(|deadline| Instant::now() < deadline)
    }

    /// Refresh the explicit buffer-release gate after Wayland dispatch. The
    /// slot pool learns that a compositor-owned buffer is reusable through its
    /// `wl_buffer.release` event; polling the pool here avoids a timer-based
    /// retry loop while still allowing the next shell pass to proceed promptly.
    pub(in crate::wayland_surface) fn refresh_buffer_backpressure(
        &mut self,
        pool: Option<&mut SlotPool>,
        #[cfg(feature = "gpu")] dmabuf_busy: &std::collections::HashSet<ObjectId>,
    ) {
        if !self.buffer_backpressured {
            return;
        }
        let shm_free = pool.is_some_and(|pool| {
            self.shm_buffers
                .iter()
                .any(|slot| pool.canvas(&slot.buffer).is_some())
        });
        #[cfg(feature = "gpu")]
        let shm_free = shm_free || self.dmabuf_ring.has_free_slot(dmabuf_busy);
        if shm_free {
            self.buffer_backpressured = false;
        }
    }

    pub(in crate::wayland_surface) fn waiting_for_buffer_release(&self) -> bool {
        self.buffer_backpressured
    }
}

pub(super) fn surface_is_configured_or_missing(state: &State, surface_id: &str) -> bool {
    state
        .surfaces
        .get(surface_id)
        .map(|entry| entry.configured)
        .unwrap_or(true)
}

pub(super) fn set_pending_blur_regions(
    current: &mut Vec<DamageRect>,
    dirty: &mut bool,
    next: Vec<DamageRect>,
) {
    if *current == next && !*dirty {
        return;
    }
    *current = next;
    *dirty = true;
}

#[cfg(test)]
mod frame_callback_wait_tests {
    use super::*;

    #[test]
    fn withheld_frame_callbacks_lengthen_the_wait_to_a_bound() {
        assert_eq!(frame_callback_wait(0), MAX_FRAME_CALLBACK_WAIT);
        assert_eq!(frame_callback_wait(1), Duration::from_millis(100));
        assert_eq!(frame_callback_wait(4), Duration::from_millis(800));
        assert_eq!(frame_callback_wait(5), Duration::from_millis(800));
        assert_eq!(frame_callback_wait(u32::MAX), Duration::from_millis(800));
    }
}

#[cfg(test)]
mod pointer_rect_tests {
    use super::*;
    use crate::restrict_to_pointer_rect;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> DamageRect {
        DamageRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn pointer_rect_narrows_the_content_rect_after_its_reserve() {
        let content = rect(0, 20, 1920, 600);
        assert_eq!(
            restrict_to_pointer_rect(content, rect(660, 6, 600, 48)),
            rect(660, 26, 600, 48)
        );
        assert_eq!(
            restrict_to_pointer_rect(content, rect(1800, 580, 400, 400)),
            rect(1800, 600, 120, 20),
            "clipped to the content"
        );
        let empty = restrict_to_pointer_rect(content, rect(0, 0, 0, 0));
        assert_eq!((empty.width, empty.height), (0, 0));
    }
}

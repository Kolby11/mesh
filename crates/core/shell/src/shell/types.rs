pub(super) use mesh_core_backend::BackendIdentity;
#[cfg(test)]
pub use mesh_core_frontend_shell_adapter::ChildSurfaceRequest;
pub use mesh_core_frontend_shell_adapter::{
    ChildSurfaceDiagnostic, ChildSurfaceKind, ComponentContext,
    ComponentError, ComponentInput, CoreEvent, CoreRequest,
    FrontendEffectRevision, FrontendFrame, FrontendFrameEffects, FrontendFrameError,
    FrontendFrameRevision, FrontendFrameRevisions, FrontendInvalidation, FrontendPaintMetadata,
    FrontendServiceSnapshot, KeyModifiers, ModuleActionOutcome, PopoverSurfaceRelationship, PopoverTriggerReference,
    ServiceEvent, ServiceInterfaceEventSubscription, ServiceObservationSummary, ShellComponent,
    SurfaceExtent, SurfaceId, TabFocusTarget,
};
use mesh_core_presentation::{LayerSurfaceSizePolicy, PopupConfig, SurfaceConfig};
use mesh_core_render::{DamageRect, SurfaceCanvas};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tokio::sync::oneshot;

use super::module_config::ModuleConfigRollback;

pub(super) fn watched_source_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| !metadata.file_type().is_symlink())
        .and_then(|metadata| metadata.modified().ok())
}

/// Identifies which surface owned by a [`ComponentRuntime`] a piece of work
/// refers to: the component's primary (parent) surface, or one of its
/// auto-derived child surfaces (xdg_popups) by index into `children`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TargetRef {
    Parent,
    Child(usize),
}

/// Repeated shell-boundary failures disable one component for the session,
/// while allowing a later source reload or activation replacement to recover
/// it.
pub(super) const COMPONENT_FAILURES_BEFORE_QUARANTINE: u32 = 3;

/// Per-surface render state. A component owns one of these for its parent
/// surface plus one per auto-derived child surface (see [`ChildSurface`]).
/// Splitting this out is what lets a single component VM drive N Wayland
/// surfaces (parent + popups) instead of the old 1:1 component↔surface model.
pub(super) struct SurfaceTarget {
    pub(super) surface_id: SurfaceId,
    pub(super) paint_buffer: Option<SurfaceCanvas>,
    pub(super) resource_paints: mesh_core_render::ResourcePaintConsumer,
    pub(super) unmap_ticket: Option<u64>,
    pub(super) pending_origins: mesh_core_presentation::PresentationOrigins,
    pub(super) painted_origins: mesh_core_presentation::PresentationOrigins,
    pub(super) last_surface_config: Option<SurfaceConfig>,
    pub(super) surface_size_policy: LayerSurfaceSizePolicy,
    /// Last surface size resolved by shell/presentation without requiring a
    /// compositor roundtrip on every render or input event.
    pub(super) known_surface_size: Option<(u32, u32)>,
    pub(super) force_full_present: bool,
    /// Damage already painted into `paint_buffer` but deferred until the
    /// compositor configures this surface.
    pub(super) pending_present_damage: Vec<DamageRect>,
    /// When set, this surface is realized as an `xdg_popup` child of the
    /// named parent surface rather than as a layer surface.
    pub(super) popup_parent_surface: Option<String>,
    /// Popup config; `placement.size` is updated each render frame to the
    /// measured content size before being handed to `configure_popup`.
    pub(super) popup_config: Option<PopupConfig>,
    /// Typed trigger/child identity retained after popup promotion. The
    /// legacy `popup_parent_surface` field remains as a compact routing index,
    /// while this record is the observable semantic relationship.
    pub(super) popover_relationship: Option<PopoverSurfaceRelationship>,
    /// Last size handed to `configure_popup`; used to skip redundant calls.
    pub(super) last_popup_size: Option<(u32, u32)>,
    /// Display-list generation, resource revision, surface size, content
    /// size and a hash of the tooltip blur regions behind the last pushed
    /// opaque and blur regions.
    pub(super) last_region_state:
        Option<(u64, u64, Option<(u32, u32)>, Option<(u32, u32)>, u64)>,
    /// Resource revision used by the pixels most recently painted into this
    /// target's buffer. It is separate from compositor region state because a
    /// resource replacement can require a new raster even when the tree and
    /// region geometry are unchanged.
    pub(super) last_paint_resource_revision: Option<u64>,
    pub(super) last_wallpaper_frame: Option<mesh_core_render::BackdropFrame>,
    pub(super) backdrop_scans: super::runtime::BackdropScans,
    /// The frame shown before an appearance change, fading out over the
    /// frames painted after it.
    pub(super) appearance_fade: Option<super::runtime::AppearanceFade>,
}

impl SurfaceTarget {
    /// Bind latency attribution to the canvas. A deferred child presentation
    /// must keep its old attribution if another event arrives before configure.
    pub(super) fn bind_paint_origins(&mut self) {
        let pending = std::mem::take(&mut self.pending_origins);
        self.painted_origins.input = pending.input.or(self.painted_origins.input);
        self.painted_origins.service = pending.service.or_else(|| self.painted_origins.service.take());
    }

    pub(super) fn new(surface_id: SurfaceId, surface_size_policy: LayerSurfaceSizePolicy) -> Self {
        Self {
            surface_id,
            paint_buffer: None,
            resource_paints: mesh_core_render::ResourcePaintConsumer::with_pending_tracking(),
            unmap_ticket: None,
            pending_origins: Default::default(),
            painted_origins: Default::default(),
            last_surface_config: None,
            surface_size_policy,
            known_surface_size: None,
            force_full_present: false,
            pending_present_damage: Vec::new(),
            popup_parent_surface: None,
            popup_config: None,
            popover_relationship: None,
            last_popup_size: None,
            last_region_state: None,
            last_paint_resource_revision: None,
            last_wallpaper_frame: None,
            backdrop_scans: Default::default(),
            appearance_fade: None,
        }
    }
}

/// A child surface derived from an in-tree node. Popovers and overflow nodes
/// are realized as `xdg_popup` children; explicitly promoted widgets are
/// realized as independent `xdg_toplevel` windows. Every target is painted
/// from the *same* component VM and keyed by the originating node's stable
/// retained key so it survives re-renders.
pub(super) struct ChildSurface {
    pub(super) target: SurfaceTarget,
    pub(super) kind: ChildSurfaceKind,
    /// Stable `_mesh_key` of the originating `WidgetNode`.
    pub(super) node_key: String,
    /// Trigger-to-surface identity after this child is promoted as a popup.
    pub(super) popover_relationship: Option<PopoverSurfaceRelationship>,
    /// Anchor rectangle in the parent surface's coordinate space.
    pub(super) anchor_rect: (i32, i32, i32, i32),
    /// Extra buffer padding (left, top, right, bottom) reserved for
    /// `box-shadow`/`filter` overshoot; see `ChildSurfaceRequest::content_padding`.
    pub(super) content_padding: (u32, u32, u32, u32),
    /// Set once the originating node drops out of the open-popover requests
    /// while its own CSS exit transition still has time left to run. The
    /// child surface is kept alive and repainted with `exiting = true` until
    /// this deadline passes, then torn down.
    pub(super) closing_until: Option<std::time::Instant>,
    /// Last authoritative component paint generation rasterized into this
    /// child's buffer. `None` keeps conservative eager repainting.
    pub(super) last_paint_generation: Option<u64>,
    /// Entrance/exit mode used for the cached pixels.
    pub(super) last_paint_exiting: Option<bool>,
    /// Scale and logical content origin used for the cached raster.
    pub(super) last_paint_scale_bits: Option<u32>,
    pub(super) last_paint_content_offset: Option<(u32, u32)>,
    /// Logical child-local damage awaiting presentation after the latest
    /// retained raster. Legacy child painters leave this empty and request a
    /// full present through `target.force_full_present` instead.
    pub(super) pending_present_damage: Vec<mesh_core_render::DamageRect>,
    /// The canvas holds a frame the compositor was not ready for (the popup
    /// still awaits its first configure, or its buffers are busy). It is
    /// presented as soon as the surface is ready, without painting again.
    pub(super) present_deferred: bool,
    /// A render pass skipped this popup while the compositor still held its
    /// last frame, although its pixels were stale. The pass cleared the
    /// component's dirty state, so only this schedules the repaint.
    pub(super) paint_deferred: bool,
}

pub(super) struct ComponentRuntime {
    /// Immutable identity of the component, equal to its parent surface id.
    pub(super) surface_id: SurfaceId,
    pub(super) component: Box<dyn ShellComponent>,
    /// Every `.mesh` source path that contributes to this component
    /// (entrypoint + locally imported sub-components), with each file's
    /// last-seen mtime. The hot-reload watcher recompiles when *any* of
    /// these changes — editing a sub-component triggers a reload even
    /// though the entrypoint mtime is unchanged.
    pub(super) source_paths: Vec<(PathBuf, Option<SystemTime>)>,
    /// Render state for the component's primary (parent) surface.
    pub(super) parent: SurfaceTarget,
    /// Auto-derived child surfaces (xdg_popups), reconciled from the painted
    /// tree each frame. Empty for components with no open escape-bounds nodes.
    pub(super) children: Vec<ChildSurface>,
    /// Child surfaces that the compositor dismissed while the component still
    /// reported them open. Popovers suppress immediate recreation until their
    /// request is absent for a frame; overflow surfaces are retried because
    /// their geometry, rather than an outside-click state, owns their life.
    pub(super) dismissed_child_surfaces: HashSet<(ChildSurfaceKind, String)>,
    /// Overflow copies are withheld while another component has a popup open;
    /// see `Shell::yield_overflow_copies`.
    pub(super) overflow_yielded: bool,
    /// Newly requested child nodes waiting for one parent repaint with the
    /// scoped entrance class before their popup surface is mapped.
    pub(super) entering_child_node_keys: HashSet<String>,
    /// Whether the component has an outstanding mount. Keeping this state at
    /// the shell boundary makes repeated teardown paths idempotent even for a
    /// component implementation whose authored unmount is not a no-op.
    pub(super) mounted: bool,
    /// Shell-boundary failures are counted independently of the component's
    /// authored runtime so one broken callback cannot terminate sibling work.
    /// Three repeated failures quarantine the component until a source reload
    /// or explicit activation replacement succeeds.
    pub(super) failure_count: u32,
    /// Why the source on disk was rejected, while the last good one runs.
    pub(super) reload_error: Option<String>,
    pub(super) quarantined: bool,
    /// Whether idle preparation has been attempted for this hidden surface.
    pub(super) prewarmed: bool,
    /// Whether the parent surface has painted at least once, shown or
    /// prewarmed, so its content measurement comes from a retained tree.
    pub(super) painted: bool,
    /// The theme an outgoing profile surface keeps until it retires, so its
    /// exit frames resolve its own module tokens rather than the incoming
    /// profile's. See [`super::profile::ProfileHandoff`].
    pub(super) pinned_theme: Option<std::sync::Arc<mesh_core_theme::Theme>>,
    /// The connector the parent surface is placed on; `None` leaves the
    /// choice to the compositor. Assigned by output placement.
    pub(super) output: Option<String>,
    /// For an extra per-output instance, the root instance it repeats. It
    /// reads that root's settings and is not itself a profile root.
    pub(super) output_root: Option<String>,
}

#[derive(Debug)]
pub(super) struct ServiceDeliveryIndex {
    pub(super) dirty: bool,
    pub(super) component_summaries: Vec<Option<ServiceObservationSummary>>,
    pub(super) fallback_components: Vec<usize>,
    pub(super) update_services: HashMap<String, Vec<usize>>,
    pub(super) cached_update_services: HashMap<String, Vec<usize>>,
    pub(super) interface_events: HashMap<String, HashMap<String, Vec<usize>>>,
    pub(super) delivery_epoch: u64,
    pub(super) component_epochs: Vec<u64>,
    /// Each component's observation token at its last summary check.
    pub(super) observation_tokens: Vec<Option<u64>>,
    /// Per-interface consumer demand derived from these summaries. It
    /// outlives index rebuilds.
    pub(super) demand: ServiceDemand,
}

impl Default for ServiceDeliveryIndex {
    fn default() -> Self {
        Self {
            // Components may be registered before the first delivery. Build
            // the index lazily from that initial component set instead of
            // treating an empty index as authoritative.
            dirty: true,
            component_summaries: Vec::new(),
            fallback_components: Vec::new(),
            update_services: HashMap::new(),
            cached_update_services: HashMap::new(),
            interface_events: HashMap::new(),
            delivery_epoch: 0,
            component_epochs: Vec::new(),
            observation_tokens: Vec::new(),
            demand: ServiceDemand::default(),
        }
    }
}

impl ServiceDeliveryIndex {
    pub(super) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Rendering is where frontend runtimes discover field reads and event
    /// subscriptions. Only rebuild the shell index when that summary changes;
    /// a paint that merely redraws a surface must not turn the next service
    /// update back into a full-component scan.
    /// Whether `token` is the one recorded at this component's last summary
    /// check, so its summary cannot have changed since. Records it otherwise.
    pub(super) fn observation_token_unchanged(
        &mut self,
        component_index: usize,
        token: Option<u64>,
    ) -> bool {
        let Some(token) = token else {
            return false;
        };
        if self.observation_tokens.len() <= component_index {
            self.observation_tokens.resize(component_index + 1, None);
        }
        let slot = &mut self.observation_tokens[component_index];
        let unchanged = *slot == Some(token);
        *slot = Some(token);
        unchanged
    }

    pub(super) fn mark_dirty_if_summary_changed(
        &mut self,
        component_index: usize,
        summary: Option<ServiceObservationSummary>,
    ) {
        if self.component_summaries.get(component_index) != Some(&summary) {
            self.dirty = true;
        }
    }

    pub(super) fn begin_delivery_epoch(&mut self, component_count: usize) -> u64 {
        self.delivery_epoch = self.delivery_epoch.wrapping_add(1);
        if self.delivery_epoch == 0 {
            self.component_epochs.fill(0);
            self.delivery_epoch = 1;
        }
        if self.component_epochs.len() < component_count {
            self.component_epochs.resize(component_count, 0);
        }
        self.delivery_epoch
    }
}

/// How long an interface keeps demand after its last consumer leaves, so a
/// surface that closes and reopens does not restart provider work.
pub(super) const SERVICE_DEMAND_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// Why a consumer holds demand for an interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ServiceDemandReason {
    /// A template read on a visible surface.
    VisibleRead,
    /// A read outside template evaluation (effect, task, handler or
    /// top-level script), which may make a hidden surface show itself.
    BackgroundRead,
    EventSubscription,
    /// The component has no observation summary, so it may read anything.
    NoSummary,
    /// A shell subsystem reads the interface from Rust.
    CorePin,
}

impl ServiceDemandReason {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::VisibleRead => "visible_read",
            Self::BackgroundRead => "background_read",
            Self::EventSubscription => "event_subscription",
            Self::NoSummary => "no_summary",
            Self::CorePin => "core_pin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ServiceDemandHolder {
    /// The component's surface id, or `@mesh/shell` for a core pin.
    pub(super) holder: String,
    pub(super) reason: ServiceDemandReason,
}

/// Consumer demand per service, delivered to providers that declared
/// `demand: "consumers"`. Keys are service names (`network-details` for
/// `mesh.network-details`), matching observation summaries. Rising demand is
/// delivered at once; falling demand after [`SERVICE_DEMAND_GRACE`].
#[derive(Debug, Default)]
pub(super) struct ServiceDemand {
    /// One channel per service, shared by every runtime generation of its
    /// provider so a restart starts from the current value.
    channels: HashMap<String, tokio::sync::watch::Sender<bool>>,
    holders: HashMap<String, Vec<ServiceDemandHolder>>,
    /// Components without a summary: each holds every service.
    unsummarized: Vec<String>,
    /// When a service that lost its holders is told so.
    falling: HashMap<String, std::time::Instant>,
    /// How often each service's demand returned after a pause.
    resumed: HashMap<String, u64>,
    /// Fingerprint of the inputs the holders were computed from; `None`
    /// before the first computation.
    inputs: Option<u64>,
    /// Bumped by every delivery index rebuild.
    pub(super) summary_revision: u64,
    /// Bumped when holders or delivered demand change.
    pub(super) revision: u64,
}

impl ServiceDemand {
    /// A receiver for `service`'s demand. Before the first computation every
    /// service starts with demand, since no consumer has reported yet.
    pub(super) fn receiver(&mut self, service: &str) -> tokio::sync::watch::Receiver<bool> {
        let initial = self.inputs.is_none() || self.wants(service);
        self.channels
            .entry(service.to_string())
            .or_insert_with(|| tokio::sync::watch::channel(initial).0)
            .subscribe()
    }

    pub(super) fn inputs(&self) -> Option<u64> {
        self.inputs
    }

    pub(super) fn set_holders(
        &mut self,
        inputs: u64,
        holders: HashMap<String, Vec<ServiceDemandHolder>>,
        unsummarized: Vec<String>,
    ) {
        self.inputs = Some(inputs);
        if self.holders != holders || self.unsummarized != unsummarized {
            self.holders = holders;
            self.unsummarized = unsummarized;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn wants(&self, service: &str) -> bool {
        !self.unsummarized.is_empty() || self.holders.contains_key(service)
    }

    /// The demand most recently delivered to `service`'s provider.
    pub(super) fn delivered(&self, service: &str) -> Option<bool> {
        self.channels.get(service).map(|channel| *channel.borrow())
    }

    /// Counts the pauses `service`'s provider came back from. What it
    /// publishes next is a fresh reading, not a change.
    pub(super) fn resumptions(&self, service: &str) -> u64 {
        self.resumed.get(service).copied().unwrap_or(0)
    }

    pub(super) fn holders(&self, service: &str) -> Vec<ServiceDemandHolder> {
        let mut holders = self.holders.get(service).cloned().unwrap_or_default();
        holders.extend(self.unsummarized.iter().map(|holder| ServiceDemandHolder {
            holder: holder.clone(),
            reason: ServiceDemandReason::NoSummary,
        }));
        holders
    }

    #[cfg(test)]
    pub(super) fn services(&self) -> impl Iterator<Item = &str> {
        self.channels.keys().map(String::as_str)
    }

    /// Deliver rising demand now and falling demand whose grace has passed.
    pub(super) fn apply(&mut self, now: std::time::Instant) {
        let mut changes = Vec::new();
        for (service, channel) in &self.channels {
            let wanted = !self.unsummarized.is_empty() || self.holders.contains_key(service);
            let delivered = *channel.borrow();
            if wanted || !delivered {
                self.falling.remove(service);
                if wanted && !delivered {
                    channel.send_replace(true);
                    *self.resumed.entry(service.clone()).or_default() += 1;
                    changes.push((service.clone(), true));
                }
                continue;
            }
            let due = *self
                .falling
                .entry(service.clone())
                .or_insert(now + SERVICE_DEMAND_GRACE);
            if due <= now {
                self.falling.remove(service);
                channel.send_replace(false);
                changes.push((service.clone(), false));
            }
        }
        if !changes.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        }
        for (service, active) in changes {
            tracing::debug!(
                service,
                active,
                holders = ?self.holders(&service),
                "service demand changed"
            );
        }
    }

    pub(super) fn next_deadline(&self) -> Option<std::time::Instant> {
        self.falling.values().min().copied()
    }
}

/// The component whose callback returned a request. The effect scheduler
/// charges the request's budget to this component, not to the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EffectOrigin {
    pub(super) module_id: String,
    pub(super) runtime_id: String,
}

impl EffectOrigin {
    pub(super) fn attribute(
        &self,
        requests: impl IntoIterator<Item = CoreRequest>,
    ) -> impl Iterator<Item = SourcedRequest> {
        requests.into_iter().map(|request| SourcedRequest {
            request,
            origin: Some(self.clone()),
        })
    }
}

/// A request on its way to the effect scheduler. Requests the shell builds
/// itself have no origin and are charged by what they target.
#[derive(Debug, Clone)]
pub(super) struct SourcedRequest {
    pub(super) request: CoreRequest,
    pub(super) origin: Option<EffectOrigin>,
}

impl From<CoreRequest> for SourcedRequest {
    fn from(request: CoreRequest) -> Self {
        Self {
            request,
            origin: None,
        }
    }
}

impl ComponentRuntime {
    pub(super) fn new(component: Box<dyn ShellComponent>) -> Self {
        let surface_id = component.surface_id().to_string();
        let surface_size_policy = if component.allows_shrink_to_fit() {
            LayerSurfaceSizePolicy::Flexible
        } else {
            LayerSurfaceSizePolicy::Fixed
        };
        let source_paths: Vec<(PathBuf, Option<SystemTime>)> = component
            .watched_source_paths()
            .into_iter()
            .map(|path| {
                let mtime = watched_source_mtime(&path);
                (path, mtime)
            })
            .collect();
        Self {
            parent: SurfaceTarget::new(surface_id.clone(), surface_size_policy),
            children: Vec::new(),
            dismissed_child_surfaces: HashSet::new(),
            overflow_yielded: false,
            entering_child_node_keys: HashSet::new(),
            surface_id,
            component,
            source_paths,
            mounted: false,
            failure_count: 0,
            reload_error: None,
            quarantined: false,
            prewarmed: false,
            painted: false,
            pinned_theme: None,
            output: None,
            output_root: None,
        }
    }

    /// Whether service state still reaches this component. A surface waiting
    /// to retire keeps what it shows: rebuilding it would delay the surfaces
    /// that replace it. A quarantined one is seeded again when it recovers.
    pub(super) fn receives_updates(&self) -> bool {
        !self.quarantined && self.pinned_theme.is_none()
    }

    pub(super) fn note_failure(&mut self) -> bool {
        if self.quarantined {
            return false;
        }
        self.failure_count = self.failure_count.saturating_add(1);
        if self.failure_count >= COMPONENT_FAILURES_BEFORE_QUARANTINE {
            self.quarantined = true;
            true
        } else {
            false
        }
    }

    pub(super) fn clear_failure_state(&mut self) {
        self.failure_count = 0;
        self.quarantined = false;
    }

    pub(super) fn effect_origin(&self) -> EffectOrigin {
        EffectOrigin {
            module_id: self.component.id().to_string(),
            runtime_id: self.surface_id.clone(),
        }
    }

    pub(super) fn unmount(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        if !self.mounted {
            return Ok(Vec::new());
        }
        self.mounted = false;
        self.component.unmount()
    }

    /// Iterate every surface target this component owns: parent first, then
    /// each child surface in `children` order.
    pub(super) fn targets(&self) -> impl Iterator<Item = &SurfaceTarget> {
        std::iter::once(&self.parent).chain(self.children.iter().map(|child| &child.target))
    }

    /// Resolve a surface id owned by this component to its [`TargetRef`].
    pub(super) fn target_ref_for_surface(&self, surface_id: &str) -> Option<TargetRef> {
        if self.parent.surface_id == surface_id {
            return Some(TargetRef::Parent);
        }
        self.children
            .iter()
            .position(|child| child.target.surface_id == surface_id)
            .map(TargetRef::Child)
    }

    pub(super) fn target(&self, target: TargetRef) -> &SurfaceTarget {
        match target {
            TargetRef::Parent => &self.parent,
            TargetRef::Child(index) => &self.children[index].target,
        }
    }

    pub(super) fn target_mut(&mut self, target: TargetRef) -> &mut SurfaceTarget {
        match target {
            TargetRef::Parent => &mut self.parent,
            TargetRef::Child(index) => &mut self.children[index].target,
        }
    }
}

pub(super) type ServiceCommandMsg = mesh_core_backend::BackendServiceCommand;

#[derive(Debug, Clone)]
pub(super) struct PendingServiceCommand {
    pub(super) call_id: mesh_core_backend::CallId,
    pub(super) payload: serde_json::Value,
}

/// One optimistic state write awaiting its correlated backend result and/or
/// the provider snapshot that confirms the desired value. The previous value
/// is captured at admission time so a failed write can restore exactly what
/// the caller saw, while a newer write can take ownership of the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingBoundServiceState {
    pub(super) call_id: mesh_core_backend::CallId,
    pub(super) interface: String,
    pub(super) field: String,
    pub(super) provider_id: String,
    pub(super) identity: BackendIdentity,
    pub(super) previous_call_id: Option<mesh_core_backend::CallId>,
    pub(super) previous: Option<serde_json::Value>,
    pub(super) optimistic: serde_json::Value,
    /// The last differing value the provider reported while this write covered
    /// the field.
    pub(super) reported: Option<serde_json::Value>,
    pub(super) terminal_status: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ServiceCallRoute {
    pub(super) interface: String,
    pub(super) instance_id: String,
    pub(super) module_id: String,
    pub(super) generation: u64,
}

/// Per-(interface, command) leading+trailing throttle state for coalescable
/// service commands. Leading edge fires immediately; subsequent calls within
/// the interval park as `pending` (last-wins) and are flushed by the main
/// loop on the next tick after the interval elapses.
#[derive(Debug, Clone)]
pub(super) struct CommandThrottleState {
    pub(super) last_send: std::time::Instant,
    pub(super) pending: Option<PendingServiceCommand>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LatestServiceState {
    pub(super) interface: String,
    pub(super) provider_id: String,
    pub(super) generation: u64,
    pub(super) identity: BackendIdentity,
    /// Shared with the frontend delivery of this snapshot.
    pub(super) state: std::sync::Arc<serde_json::Value>,
    pub(super) layer_origins: Option<std::sync::Arc<super::surface_geometry::LayerOrigins>>,
    /// Keeps the blobs `state` references resolvable until this snapshot is
    /// replaced, whatever the provider does with candidate snapshots meanwhile.
    pub(super) blob_lease: Option<std::sync::Arc<mesh_core_resources::blob::BlobLease>>,
}

impl LatestServiceState {
    pub(super) fn new_with_identity(
        interface: String,
        provider_id: String,
        generation: u64,
        identity: BackendIdentity,
        state: serde_json::Value,
    ) -> Self {
        Self {
            interface,
            provider_id,
            generation,
            identity,
            blob_lease: lease_state_blobs(&state),
            state: std::sync::Arc::new(state),
            layer_origins: None,
        }
    }
}

fn lease_state_blobs(
    state: &serde_json::Value,
) -> Option<std::sync::Arc<mesh_core_resources::blob::BlobLease>> {
    fn collect<'a>(value: &'a serde_json::Value, handles: &mut Vec<&'a str>) {
        match value {
            serde_json::Value::String(text)
                if text.starts_with(mesh_core_resources::blob::BLOB_SCHEME) =>
            {
                handles.push(text)
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|item| collect(item, handles))
            }
            serde_json::Value::Object(fields) => {
                fields.values().for_each(|field| collect(field, handles))
            }
            _ => {}
        }
    }
    let mut handles = Vec::new();
    collect(state, &mut handles);
    if handles.is_empty() {
        return None;
    }
    let lease = mesh_core_resources::blob::BlobLease::new(handles);
    (!lease.is_empty()).then(|| std::sync::Arc::new(lease))
}

#[derive(Debug)]
pub(super) enum IpcProfileSwitchResponse {
    Committed {
        profile_id: String,
        generation: u64,
    },
    Rejected {
        profile_id: String,
        generation: u64,
        reason: String,
    },
    /// A later switch request replaced this one before it started or
    /// committed; the later request's caller receives the real outcome.
    Superseded {
        profile_id: String,
        generation: u64,
        superseded_by: String,
    },
}

pub(super) type IpcProfileSwitchResponseSender = oneshot::Sender<IpcProfileSwitchResponse>;

/// How a `shell:lock` request ended: the compositor confirmed the lock, or
/// the lock was refused or ended before it was confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum IpcLockResponse {
    Locked,
    Refused { reason: String },
}

pub(super) type IpcLockResponseSender = oneshot::Sender<IpcLockResponse>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum IpcFocusResponse {
    Queued,
    UnknownSurface(SurfaceId),
    ShuttingDown,
}

/// How a `shell:action:<surface>:<action>` request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum IpcActionResponse {
    /// The handler ran without an error.
    Invoked { surface: SurfaceId, action: String },
    Refused { reason: String },
}

#[derive(Debug, Clone)]
pub(super) struct ThemeWatchState {
    pub(super) path: PathBuf,
    pub(super) modified_at: Option<SystemTime>,
    pub(super) fingerprint: Option<u64>,
    pub(super) mode: Option<String>,
    pub(super) revision: u64,
}

#[derive(Debug, Clone)]
pub(super) struct SettingsWatchState {
    pub(super) path: PathBuf,
    pub(super) modified_at: Option<SystemTime>,
}

#[derive(Debug)]
pub(super) enum ShellMessage {
    BackendIngress(std::sync::Arc<super::backend::ingress::BackendIngressEntry>),
    BackendServiceUpdate {
        interface: String,
        provider_id: String,
        identity: BackendIdentity,
        event: ServiceEvent,
    },
    BackendLifecycle {
        interface: String,
        provider_id: String,
        identity: BackendIdentity,
        stage: String,
        status: String,
        message: String,
    },
    BackendCommandResult {
        interface: String,
        provider_id: String,
        identity: BackendIdentity,
        generation: u64,
        call_id: mesh_core_backend::CallId,
        command: String,
        result: serde_json::Value,
        outcome: mesh_core_backend::BackendCommandOutcome,
    },
    BackendInterfaceEvent {
        interface: String,
        provider_id: String,
        identity: BackendIdentity,
        name: String,
        payload: serde_json::Value,
        generation: u64,
    },
    /// A supervised backend restart delay elapsed; respawn the interface's
    /// best available provider.
    BackendRestartDue {
        interface: String,
        provider_id: String,
        identity: BackendIdentity,
        restart_generation: u64,
    },
    FilesystemChanged {
        /// Watch-set generation that observed the event. Retired generations
        /// remain conservative hints to reread the current filesystem state.
        generation: u64,
        /// `None` requires broad reconciliation (overflow or unknown origin).
        paths: Option<Vec<PathBuf>>,
    },
    /// The managed inotify worker reconciled its directory bindings. `active`
    /// is false when the desired inputs have no existing directories; the
    /// manager remains alive so a later generation can bind them.
    FileWatcherStatus {
        generation: u64,
        active: bool,
        watched_paths: usize,
    },
    /// The managed inotify worker exited (setup or read failure). Polling stays
    /// bounded until a later watch-set change can start a fresh worker.
    FileWatcherStopped {
        generation: u64,
    },
    Ipc(CoreRequest),
    /// Acknowledges a known target once the request is queued for normal dispatch.
    IpcFocus {
        surface_id: SurfaceId,
        response: oneshot::Sender<IpcFocusResponse>,
    },
    /// `None` switches to the profile after the active one.
    IpcProfileSwitch {
        profile_id: Option<String>,
        response: IpcProfileSwitchResponseSender,
    },
    /// Answered once the session is locked or the lock was refused.
    IpcLock {
        response: IpcLockResponseSender,
    },
    /// Answered once the action's handler returned or was refused.
    IpcAction {
        surface: String,
        action: String,
        response: oneshot::Sender<IpcActionResponse>,
    },
    Automation(super::automation::Inbound),
    /// Answered with the automation clients and waiting requests.
    IpcAutomationList {
        response: oneshot::Sender<serde_json::Value>,
    },
    /// Answered once the grant is stored.
    IpcAutomationGrant {
        client: String,
        scopes: super::automation::Scopes,
        response: oneshot::Sender<super::automation::GrantOutcome>,
    },
    IpcAutomationRevoke {
        client: String,
        response: oneshot::Sender<super::automation::GrantOutcome>,
    },
    /// Answered with the render path as of this shell turn.
    IpcRenderPath {
        response: oneshot::Sender<mesh_core_presentation::RenderPathReport>,
    },
    /// Answered with the module health report as of this shell turn.
    IpcHealth {
        response: oneshot::Sender<serde_json::Value>,
    },
    ThemePreparationFinished {
        result: Result<(super::runtime::ControlPlaneSettingsCandidate, super::surface_layout::PreparedThemeState), String>,
    },
    ControlPlaneSettingsCommitFinished {
        result: Result<super::runtime::ControlPlaneSettingsCommit, String>,
    },
    /// The dependency probe worker finished a run.
    DependencyProbeFinished {
        ticket: u64,
        results: super::module_health::ProbeResults,
    },
    GraphCandidateLoaded {
        ticket: u64,
        result: Result<
            mesh_core_module::package::InstalledModuleGraph,
            mesh_core_module::package::ModuleManifestError,
        >,
    },
    ProfileCandidateLoaded {
        ticket: u64,
        result: Result<Box<super::profile::LoadedProfileCandidate>, String>,
    },
    PackageQueryFinished {
        call_id: u64,
        result: Result<serde_json::Value, String>,
    },
    ProfileWriteFinished {
        operation: ProfileWriteOperation,
        result: Result<DurableProfileWriteResult, String>,
    },
}

#[derive(Debug)]
pub(super) enum ProfileWriteOperation {
    /// The active-profile pointer of the prepared profile switch.
    ActiveProfile,
    Package,
    Composition {
        profile_id: String,
        ack: Option<IpcProfileSwitchResponseSender>,
    },
    NodeSlot {
        profile_id: String,
        apply_switch: bool,
    },
    BackendProviderSelection {
        interface: String,
        provider_id: String,
    },
    ProviderSelection {
        interface: String,
        provider_id: String,
    },
    ModuleEnabled {
        module_id: String,
        active_profile_id: Option<String>,
    },
}

#[derive(Debug)]
pub(super) enum DurableProfileWriteResult {
    /// Whether the pointer still named the expected profile and was replaced.
    ActiveProfile(bool),
    Composition(Box<super::profile::editor::PreparedEdit>),
    Package(Box<super::package::PreparedPackage>),
    Complete,
    Rollback(ModuleConfigRollback),
}

#[derive(Debug, Default)]
pub(super) struct ShellCoreState {
    pub(super) surfaces: HashMap<SurfaceId, SurfaceState>,
    pub(super) shutting_down: bool,
    /// The startup sound plays if `mesh.audio` first becomes ready before
    /// this. `None` once it was played, or before the shell runs.
    pub(super) startup_sound_until: Option<std::time::Instant>,
    pub(super) keybind_collection: Option<KeybindCollection>,
}

/// The last time keybinds were collected for `mesh.keybinds` consumers.
#[derive(Debug)]
pub(super) struct KeybindCollection {
    pub(super) settings_revision: u64,
    pub(super) help_context: Option<SurfaceId>,
    pub(super) at: std::time::Instant,
    /// A later turn skipped collecting, so one more is due.
    pub(super) stale: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SurfaceState {
    pub(super) visible: bool,
    pub(super) closing_until: Option<std::time::Instant>,
}

impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            visible: true,
            closing_until: None,
        }
    }
}

pub(super) use mesh_core_backend::BackendIdentity;
pub use mesh_core_frontend_shell_adapter::{
    ChildSurfaceDiagnostic, ChildSurfaceKind, ChildSurfaceRequest, ComponentContext,
    ComponentError, ComponentInput, ComponentProfilingRecord, CoreEvent, CoreRequest,
    FrontendEffectRevision, FrontendFrame, FrontendFrameEffects, FrontendFrameError,
    FrontendFrameRevision, FrontendFrameRevisions, FrontendInvalidation, FrontendPaintMetadata,
    FrontendServiceSnapshot, KeyModifiers, PopoverSurfaceRelationship, PopoverTriggerReference,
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
    pub(super) last_region_state: Option<(u64, u64, Option<(u32, u32)>, Option<(u32, u32)>)>,
    /// Resource revision used by the pixels most recently painted into this
    /// target's buffer. It is separate from compositor region state because a
    /// resource replacement can require a new raster even when the tree and
    /// region geometry are unchanged.
    pub(super) last_paint_resource_revision: Option<u64>,
    pub(super) last_wallpaper_frame: Option<mesh_core_render::BackdropFrame>,
}

impl SurfaceTarget {
    pub(super) fn new(surface_id: SurfaceId, surface_size_policy: LayerSurfaceSizePolicy) -> Self {
        Self {
            surface_id,
            paint_buffer: None,
            resource_paints: mesh_core_render::ResourcePaintConsumer::with_pending_tracking(),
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
    pub(super) quarantined: bool,
    /// Whether an idle prewarm has already painted this hidden surface.
    pub(super) prewarmed: bool,
    /// Whether the parent surface has painted at least once, shown or
    /// prewarmed, so its content measurement comes from a retained tree.
    pub(super) painted: bool,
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
            entering_child_node_keys: HashSet::new(),
            surface_id,
            component,
            source_paths,
            mounted: false,
            failure_count: 0,
            quarantined: false,
            prewarmed: false,
            painted: false,
        }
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
    pub(super) state: serde_json::Value,
    pub(super) layer_origins: Option<std::sync::Arc<super::surface_geometry::LayerOrigins>>,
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
            state,
            layer_origins: None,
        }
    }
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
}

pub(super) type IpcProfileSwitchResponseSender = oneshot::Sender<IpcProfileSwitchResponse>;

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
    IpcProfileSwitch {
        profile_id: String,
        response: IpcProfileSwitchResponseSender,
    },
    ThemePreparationFinished {
        result: Result<(super::runtime::ControlPlaneSettingsCandidate, super::surface_layout::PreparedThemeState), String>,
    },
    ControlPlaneSettingsCommitFinished {
        result: Result<super::runtime::ControlPlaneSettingsCommit, String>,
    },
    GraphCandidateLoaded {
        ticket: u64,
        result: Result<
            mesh_core_module::package::InstalledModuleGraph,
            mesh_core_module::package::ModuleManifestError,
        >,
    },
    ProfileWriteFinished {
        operation: ProfileWriteOperation,
        result: Result<DurableProfileWriteResult, String>,
    },
}

#[derive(Debug)]
pub(super) enum ProfileWriteOperation {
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
    Complete,
    Rollback(ModuleConfigRollback),
}

#[derive(Debug, Default)]
pub(super) struct ShellCoreState {
    pub(super) surfaces: HashMap<SurfaceId, SurfaceState>,
    pub(super) shutting_down: bool,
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

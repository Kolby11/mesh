use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mesh_core_capability::CapabilitySet;
use mesh_core_debug::{ProfilingInvalidationSnapshot, ProfilingStage};
use mesh_core_diagnostics::{DiagnosticIssue, Diagnostics};
use mesh_core_elements::{FrameSnapshot, WidgetNode};
pub use mesh_core_elements::{
    PopoverPlacement, PopoverPlacementDiagnostic, PopoverPlacementDiagnosticKind,
    PopoverPlacementField,
};
use mesh_core_locale::LocaleEngine;
use mesh_core_render::{DamageRect, DisplayPaintCommand, SurfaceCanvas};
use mesh_core_scripting::ScriptError;
pub use mesh_core_surface_policy::SafeAreaInsets;
use mesh_core_theme::Theme;
use mesh_core_wayland::{KeyboardMode, ShellSurface, WindowStates};

pub use mesh_core_frontend_abi::{
    DebugEffect, EffectRejection, EffectScope, EffectSource, FrontendEffect, FrontendEffectBatch,
    FrontendEffectRevision, ScopedFrontendEffect, ServiceEffect, SurfaceEffect, SurfaceRole,
};

pub type SurfaceId = String;

/// A point in a top-level surface or one of its promoted child buffers.
#[derive(Clone, Copy)]
pub struct TransferPoint<'a> {
    pub child: Option<(&'a str, (f32, f32))>,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceObservationSummary {
    pub update_services: Vec<String>,
    /// Retained before any live runtime observes a field, so lazily-created
    /// runtimes start from real state.
    pub cached_update_services: Vec<String>,
    pub interface_events: Vec<ServiceInterfaceEventSubscription>,
    /// Services read only while evaluating the template. They hold provider
    /// demand only while the component's surface is visible.
    pub foreground_services: Vec<String>,
    /// Services read outside template evaluation (effects, tasks, handlers,
    /// top-level script). They hold provider demand while hidden too, since
    /// such code can show the surface. An `update_services` entry in neither
    /// list counts as a background read.
    pub background_services: Vec<String>,
}

/// The revisions that must agree for one frontend frame to be consumed as a
/// coherent snapshot. `frame` identifies the publication, while the other
/// revisions identify the inputs that produced it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrontendFrameRevisions {
    pub frame: u64,
    pub catalog: u64,
    pub runtime: u64,
    pub tree: u64,
    pub services: u64,
}

/// Singular compatibility name for callers that treat the revision tuple as
/// the frame's revision token.
pub type FrontendFrameRevision = FrontendFrameRevisions;

impl FrontendFrameRevisions {
    pub const fn new(frame: u64, catalog: u64, runtime: u64, tree: u64, services: u64) -> Self {
        Self {
            frame,
            catalog,
            runtime,
            tree,
            services,
        }
    }

    pub const fn effect_revision(&self) -> FrontendEffectRevision {
        FrontendEffectRevision::new(self.catalog, self.runtime)
    }
}

/// Service information that is safe to publish with a frontend frame.
/// Payloads remain in capability-filtered runtime state; the frame carries
/// only the observation/index data needed by the shell and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontendServiceSnapshot {
    revision: u64,
    observations: ServiceObservationSummary,
}

impl FrontendServiceSnapshot {
    pub fn new(revision: u64, observations: ServiceObservationSummary) -> Self {
        Self {
            revision,
            observations,
        }
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn observations(&self) -> &ServiceObservationSummary {
        &self.observations
    }
}

/// Invalidation output associated with the frame that was just published.
/// The profiling detail is optional because a component may be invalidated
/// before it has completed a paint pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontendInvalidation {
    revision: u64,
    profiling: Option<ProfilingInvalidationSnapshot>,
}

impl FrontendInvalidation {
    pub fn new(revision: u64, profiling: Option<ProfilingInvalidationSnapshot>) -> Self {
        Self {
            revision,
            profiling,
        }
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn profiling(&self) -> Option<&ProfilingInvalidationSnapshot> {
        self.profiling.as_ref()
    }
}

/// Paint metadata that remains renderer-neutral while allowing a shell
/// adapter to correlate damage and retained-display-list work with the same
/// tree/catalog/runtime snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontendPaintMetadata {
    display_list_generation: u64,
    present_damage: Vec<DamageRect>,
}

impl FrontendPaintMetadata {
    pub fn new(display_list_generation: u64, present_damage: Vec<DamageRect>) -> Self {
        Self {
            display_list_generation,
            present_damage,
        }
    }

    pub const fn display_list_generation(&self) -> u64 {
        self.display_list_generation
    }

    pub fn present_damage(&self) -> &[DamageRect] {
        &self.present_damage
    }
}

/// UTF-8 byte-indexed text state projected by a focused component to the
/// presentation backend. The host keeps this protocol-neutral so components
/// do not depend on a particular compositor protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInputState {
    pub surrounding_text: String,
    pub cursor: usize,
    pub anchor: usize,
    /// The input hides what is typed, so no input method may be offered it.
    pub masked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceInterfaceEventSubscription {
    pub service: String,
    pub event: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChildSurfaceRequest {
    pub node_key: String,
    pub kind: ChildSurfaceKind,
    pub anchor_rect: (i32, i32, i32, i32),
    pub content_size: (u32, u32),
    /// Padding beyond `content_size` reserved for `box-shadow`/`filter`
    /// overshoot, so shadows don't clip at the popup buffer edge.
    pub content_padding: (u32, u32, u32, u32),
    pub placement: PopoverPlacement,
    /// The authored trigger reference for an inline popover. The shell
    /// resolves this reference before promotion and carries the resulting
    /// surface relationship on the promoted target.
    pub popover_trigger: Option<PopoverTriggerReference>,
}

/// A stable authored reference to the element that opens/anchors an inline
/// popover. It intentionally remains a reference rather than a `NodeId`: the
/// shell's retained tree assigns runtime node identities after composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopoverTriggerReference {
    pub reference: String,
}

/// The cross-surface relationship created when an inline popover is promoted.
/// This is the observable seam shared by shell focus, dismissal, diagnostics,
/// and accessibility integrations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopoverSurfaceRelationship {
    pub trigger_surface_id: SurfaceId,
    pub trigger_reference: PopoverTriggerReference,
    pub popup_surface_id: SurfaceId,
    pub popup_node_key: String,
}

/// A typed child-surface validation failure attached to an authored popover
/// node. Invalid requests are not promoted, so the compositor never observes
/// a silently substituted placement or anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildSurfaceDiagnostic {
    Placement {
        node_key: String,
        diagnostic: PopoverPlacementDiagnostic,
    },
    MissingTrigger {
        node_key: String,
        reference: PopoverTriggerReference,
    },
}

/// Logical pixels a promoted tooltip keeps between its box and the output
/// edge when the compositor slides it, so the border and shadow stay visible.
/// The compositor constrains window geometry, which would otherwise be the
/// bare box.
pub const TOOLTIP_CONSTRAINT_MARGIN: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChildSurfaceKind {
    /// Authored `<popover>` state: placement, focus transfer, and dismissal
    /// follow the popover controller and its trigger relationship.
    Popover,
    /// Geometry-derived escape-bounds content: owned by the parent node,
    /// non-grabbing, non-focus-owning, and retried while it still escapes.
    Overflow,
    /// An embedded widget promoted into its own `xdg_toplevel` window.
    Window,
    /// The hovered element's tooltip, when it does not fit inside its own
    /// surface: anchored to the element, flipped by the compositor at output
    /// edges, and transparent to pointer input.
    Tooltip,
}

/// Paint-only overshoot of a surface root beyond its content box, in logical
/// pixels per side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct PaintOverflow {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl PaintOverflow {
    pub fn is_zero(&self) -> bool {
        *self == Self::default()
    }
}

/// The two sizes a surface paints against, which are not the same size.
///
/// `content` is the UI's own extent: what the component lays out into, what the
/// shell records as the surface size, and what input coordinates are relative
/// to. `padded` is the buffer the compositor was actually configured with —
/// `content` plus whatever reserve the surface declared so tooltips and
/// descendant `box-shadow`/`filter` overshoot have pixels outside the content
/// box (`SurfacePadding` in `mesh-core-presentation`).
///
/// They are one argument because collapsing them into one number is how the
/// reserve leaked into layout: [`ShellComponent::paint`] used to take a single
/// extent and fall back to it whenever nothing was measured yet, so a shipped
/// bar laid its first frame out against a surface 200 logical pixels taller
/// than the bar and recorded that as its content size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceExtent {
    /// Logical size of the content itself. `0` on an axis means the shell has
    /// no size for it yet — the compositor has not configured the surface and
    /// nothing has been measured — and is NOT a request to lay out against
    /// zero. See [`SurfaceExtent::content_width_known`].
    pub content: (u32, u32),
    /// Logical size of the buffer, i.e. `content` plus its declared reserve.
    /// Never smaller than `content`.
    pub padded: (u32, u32),
    /// Where `content` starts inside `padded`: the leading (left, top) part of
    /// the reserve. The component lays its root out at this offset, so layout,
    /// input and damage coordinates all stay buffer-local.
    content_origin: (u32, u32),
    /// The content values are generous bounds for an intrinsic first layout,
    /// rather than sizes the shell is allowed to stamp onto the surface root.
    /// This is used while a promoted popup is measuring before its first
    /// `xdg_popup` configure.
    intrinsic_bound: bool,
    /// The compositor decided `content` (a window configure, or a layer
    /// configure narrower than the request), so it binds layout even after the
    /// surface has measured a different size of its own.
    compositor_bound: bool,
}

impl SurfaceExtent {
    /// A surface whose buffer is exactly its content: windows, popups with no
    /// overshoot ring, the debug inspector, and any caller that never inflates.
    pub fn unpadded(width: u32, height: u32) -> Self {
        Self {
            content: (width, height),
            padded: (width, height),
            content_origin: (0, 0),
            intrinsic_bound: false,
            compositor_bound: false,
        }
    }

    /// `content` painted into a buffer of `padded`. The reserve is whatever
    /// `padded` has beyond `content`; a `padded` smaller than `content` is a
    /// caller bug and is clamped up rather than silently cropping the UI.
    pub fn padded(content: (u32, u32), padded: (u32, u32)) -> Self {
        Self {
            content,
            padded: (padded.0.max(content.0), padded.1.max(content.1)),
            content_origin: (0, 0),
            intrinsic_bound: false,
            compositor_bound: false,
        }
    }

    /// Lay out against `bound`, but keep both axes semantically unknown so an
    /// intrinsic root can measure its content instead of becoming permanently
    /// pinned to the bound. The bound is still large enough to avoid the
    /// `(1, 1)` placeholder collapsing cross-axis content on a popup's first
    /// frame.
    pub fn intrinsic(bound: (u32, u32)) -> Self {
        let bound = (bound.0.max(1), bound.1.max(1));
        Self {
            content: bound,
            padded: bound,
            content_origin: (0, 0),
            intrinsic_bound: true,
            compositor_bound: false,
        }
    }

    /// Place `content` at `origin` inside `padded`, clamped so the content
    /// never extends past the buffer.
    pub fn with_content_origin(mut self, origin: (u32, u32)) -> Self {
        self.content_origin = (
            origin.0.min(self.padded.0.saturating_sub(self.content.0)),
            origin.1.min(self.padded.1.saturating_sub(self.content.1)),
        );
        self
    }

    pub fn content_origin(&self) -> (u32, u32) {
        self.content_origin
    }

    /// Mark `content` as decided by the compositor. See
    /// [`SurfaceExtent::compositor_bound`].
    pub fn bound_by_compositor(mut self, bound: bool) -> Self {
        self.compositor_bound = bound && !self.intrinsic_bound;
        self
    }

    /// Whether layout must use `content` on its known axes rather than the
    /// surface's own measured size.
    pub fn compositor_bound(&self) -> bool {
        self.compositor_bound
    }

    pub fn content_width(&self) -> u32 {
        self.content.0
    }

    pub fn content_height(&self) -> u32 {
        self.content.1
    }

    pub fn padded_width(&self) -> u32 {
        self.padded.0
    }

    pub fn padded_height(&self) -> u32 {
        self.padded.1
    }

    /// Whether the shell actually knows this axis, as opposed to having no
    /// size for it yet.
    ///
    /// An unknown axis must not become a definite layout box: a surface root
    /// pinned to a fabricated 1px collapses shrinkable content to 1px, and
    /// that collapsed measurement is what the surface then reports as its
    /// content size — permanently, since a nonzero size stops being dynamic.
    /// [`ShellComponent::paint`] lays an unknown axis out as `auto` instead,
    /// which is what content measurement means in the first place.
    pub fn content_width_known(&self) -> bool {
        self.content.0 > 0 && !self.intrinsic_bound
    }

    pub fn content_height_known(&self) -> bool {
        self.content.1 > 0 && !self.intrinsic_bound
    }

    /// Whether any of this surface is paint-only reserve.
    pub fn has_reserve(&self) -> bool {
        self.padded != self.content
    }
}

#[derive(Debug, Clone)]
pub struct ComponentContext {
    pub component_id: String,
    pub surface_id: SurfaceId,
    pub diagnostics: Diagnostics,
}

#[derive(Debug, Clone)]
pub enum ComponentInput {
    PointerMove {
        x: f32,
        y: f32,
    },
    PointerLeave,
    PointerButton {
        x: f32,
        y: f32,
        /// Linux input-event code, for example `BTN_LEFT` (`0x110`).
        button: u32,
        pressed: bool,
    },
    Scroll {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    TwoFingerScroll {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    GestureSwipeBegin {
        fingers: u32,
    },
    GestureSwipeUpdate {
        dx: f32,
        dy: f32,
    },
    GestureSwipeEnd {
        cancelled: bool,
    },
    GesturePinchBegin {
        fingers: u32,
    },
    GesturePinchUpdate {
        dx: f32,
        dy: f32,
        scale: f32,
        rotation: f32,
    },
    GesturePinchEnd {
        cancelled: bool,
    },
    GestureHoldBegin {
        fingers: u32,
    },
    GestureHoldEnd {
        cancelled: bool,
    },
    TouchDown {
        id: i32,
        x: f32,
        y: f32,
    },
    TouchMove {
        id: i32,
        x: f32,
        y: f32,
    },
    TouchUp {
        id: i32,
    },
    TouchCancel,
    /// A committed text payload from the compositor or an input method.
    ///
    /// Unlike [`Self::Char`], this preserves the payload's commit boundary
    /// and can carry multiple Unicode scalars (for example a composed input
    /// sequence) without making the shell dispatch several partial values.
    TextInput {
        text: String,
    },
    /// Delete UTF-8 bytes around the focused input cursor.
    ///
    /// Text-input protocols report these lengths in bytes. The component
    /// runtime clamps them to Unicode scalar boundaries before mutating the
    /// value, so malformed or stale protocol payloads cannot split UTF-8.
    TextDelete {
        before_bytes: usize,
        after_bytes: usize,
    },
    /// One atomic text-input-v3 transaction. Preedit is optional because a
    /// compositor may send only a commit or deletion in a done group.
    TextInputEdit {
        preedit_present: bool,
        preedit: Option<String>,
        preedit_cursor_begin: i32,
        preedit_cursor_end: i32,
        commit: Option<String>,
        before_bytes: usize,
        after_bytes: usize,
    },
    KeyPressed {
        key: String,
        modifiers: KeyModifiers,
    },
    KeyReleased {
        key: String,
        modifiers: KeyModifiers,
    },
    Char {
        ch: char,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Debug, Clone)]
pub struct ComponentProfilingRecord {
    pub stage: ProfilingStage,
    pub duration: Duration,
    pub module_id: Option<String>,
    pub trigger_kind: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ComponentError {
    #[error("component '{component_id}' failed: {message}")]
    Failed {
        component_id: String,
        message: String,
    },

    #[error("component '{component_id}' script error: {source}")]
    Script {
        component_id: String,
        #[source]
        source: ScriptError,
    },
}

/// Which settings layer owns a theme selection made under an active profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeScope {
    /// The shared choice that every shell follows.
    User,
    /// A pin that applies only to the active profile.
    Profile,
}

impl ThemeScope {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "profile" => Some(Self::Profile),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Profile => "profile",
        }
    }
}

#[derive(Debug, Clone)]
pub enum CoreRequest {
    ToggleSurface {
        surface_id: SurfaceId,
    },
    ShowSurface {
        surface_id: SurfaceId,
    },
    HideSurface {
        surface_id: SurfaceId,
    },
    /// Give a visible surface the keyboard, as a press on it would, and focus
    /// its first Tab stop when nothing in it is focused. Lets a compositor
    /// keybind reach `on_demand` chrome without a pointer.
    FocusSurface {
        surface_id: SurfaceId,
    },
    HidePopover {
        surface_id: SurfaceId,
        defer_for_hover_bridge: bool,
    },
    /// Move a live surface between shell chrome and an ordinary window. The
    /// component VM, retained tree, Lua state, and subscriptions all survive;
    /// only the compositor object is swapped.
    SetSurfaceRole {
        surface_id: SurfaceId,
        role: mesh_core_wayland::SurfaceRole,
    },
    /// Separate from [`Self::SetSurfaceRole`] because the current role lives in
    /// the shell, so a component cannot compute the target itself.
    ToggleSurfaceRole {
        surface_id: SurfaceId,
    },
    /// Move one embedded widget between its parent's retained tree and an
    /// independent `xdg_toplevel`. The owning surface and shared component VM
    /// remain alive in both states.
    SetChildSurfaceRole {
        surface_id: SurfaceId,
        node_key: String,
        role: mesh_core_wayland::SurfaceRole,
    },
    /// Reposition below a trigger element, anchored top-left.
    PositionSurface {
        surface_id: SurfaceId,
        margin_top: i32,
        margin_left: i32,
    },
    PublishDiagnostics {
        message: String,
    },
    /// A Luau service-proxy invocation whose terminal result must be routed
    /// back to the originating context's ticket.
    ServiceCall {
        interface: String,
        command: String,
        payload: serde_json::Value,
        call_id: u64,
        source_instance_id: String,
        source_module_id: String,
        source_capabilities: CapabilitySet,
    },
    /// Caller-driven cancellation for a previously published service call.
    CancelServiceCall {
        interface: String,
        call_id: u64,
        source_instance_id: String,
        source_module_id: String,
        source_capabilities: CapabilitySet,
    },
    WriteClipboard {
        text: String,
    },
    SetTheme {
        theme_id: String,
        /// `None` keeps the choice where the current value lives.
        scope: Option<ThemeScope>,
    },
    SetThemeMode {
        mode: String,
    },
    SetLocale {
        locale: String,
    },
    SetHourCycle {
        hour_cycle: Option<String>,
    },
    SetFirstDay {
        first_day: Option<String>,
    },
    SetIconTheme {
        theme_id: String,
    },
    /// An empty id follows the active theme and the profile again.
    SetSoundTheme {
        theme_id: String,
    },
    /// Change sticky hints on the focused or named surface. An absent
    /// `enabled` toggles the current state.
    SetKeyHints {
        surface_id: Option<SurfaceId>,
        enabled: Option<bool>,
    },
    /// Merge `value` into `shell.keyboard.<field>` (a patch, so nested maps
    /// keep their other entries). Used to persist auto-assigned keys.
    SetKeyboardSetting {
        field: String,
        value: serde_json::Value,
    },
    SetFontSize {
        size: u32,
    },
    SetShellScale {
        scale: u32,
    },
    SetFontFamily {
        family: String,
    },
    /// Patch user theme token overrides; a `null` value removes one.
    SetThemeTokens {
        tokens: serde_json::Map<String, serde_json::Value>,
        accessibility: bool,
    },
    SetBackdropImage {
        path: String,
    },
    SetProvider {
        interface: String,
        provider_id: String,
    },
    SetModuleEnabled {
        module_id: String,
        enabled: bool,
    },
    /// Install a module from a local directory or Git source, then make it
    /// available to the installed graph. Frontends are added to the selected
    /// profile unless `available_only` is set.
    InstallModule {
        source: String,
        profile_id: Option<String>,
        available_only: bool,
        allow_elevated: bool,
        allow_high: bool,
        review_id: Option<String>,
    },
    /// Remove an installed module and its lock entry. Without `force`, active
    /// profile references and dependent lock entries refuse the operation.
    UninstallModule {
        module_id: String,
        force: bool,
    },
    SetProviderSetting {
        module_id: String,
        field: String,
        value: serde_json::Value,
    },
    /// `instance_id = None` targets `props.global`; otherwise
    /// `props.instances.<instance-id>`.
    SetModuleProp {
        module_id: String,
        instance_id: Option<String>,
        prop: String,
        value: serde_json::Value,
    },
    /// Remove an override so the declaration default applies again.
    UnsetModuleProp {
        module_id: String,
        instance_id: Option<String>,
        prop: String,
    },
    /// Set or clear one `shell.layout` preference. `scope` is `"global"` (the
    /// shared settings, every shell) or `"profile"` (the active shell only);
    /// `value = None` removes that layer's entry.
    SetLayoutPreference {
        key: String,
        value: Option<String>,
        scope: String,
    },
    /// Set or clear one `shell.outputs` preference (`primary` or `mode`), in
    /// the scopes of [`Self::SetLayoutPreference`]; no scope means `"global"`.
    SetOutputPreference {
        key: String,
        value: Option<String>,
        scope: Option<String>,
    },
    /// Set `shell.motion.reduced`, in the scopes of
    /// [`Self::SetOutputPreference`]; `None` removes that layer's entry.
    SetReducedMotion {
        enabled: Option<bool>,
        scope: Option<String>,
    },
    /// Set `shell.auth_agent.enabled` in the shared settings.
    SetAuthAgentEnabled {
        enabled: bool,
    },
    /// Atomically replace one author-declared customizable slot list.
    ApplyNodeSlot {
        profile_id: String,
        root_instance: String,
        slot: String,
        nodes: serde_json::Value,
        expected_generation: String,
    },
    /// Change the placement or presence of installed UI instances as one edit.
    ApplyRoots {
        profile_id: String,
        roots: serde_json::Value,
        expected_generation: String,
    },
    /// Replace several slot lists in one revision-checked profile write, so a
    /// node moved between slots is never removed without being inserted.
    /// `slots` holds `{root_instance, slot, nodes}` records.
    ApplyNodeSlots {
        profile_id: String,
        slots: serde_json::Value,
        expected_generation: String,
    },
    /// Remove the sparse override so composition/author defaults apply.
    ResetNodeSlot {
        profile_id: String,
        root_instance: String,
        slot: String,
        expected_generation: String,
    },
    /// Transactional: candidates are prepared before the active pointer and
    /// visible roots change.
    SwitchProfile {
        profile_id: String,
    },
    /// The shell records `(trigger_surface, trigger_key)` so Tab from that key
    /// transfers focus into the popover.
    ActivatePopover {
        surface_id: SurfaceId,
        trigger_surface: SurfaceId,
        trigger_key: String,
        /// Insert into the focus chain immediately, with the trigger as the
        /// return target.
        focus: bool,
    },
    TransferTabFocus {
        from_surface: SurfaceId,
        to_surface: SurfaceId,
        target: TabFocusTarget,
        /// Where the popover sends focus back on exit.
        return_target: Option<(SurfaceId, String)>,
        /// Hide the popover when Tab or Shift+Tab leaves its chain.
        target_closes_on_leave: bool,
        /// Surface to hide as part of this transfer.
        close_source: Option<SurfaceId>,
    },
    ToggleDebugOverlay,
    ToggleDebugLayoutBounds,
    ToggleDebugElementPicker,
    OpenDebugSource {
        path: String,
        line: u32,
    },
    ToggleDebugProfiling,
    RunDebugBenchmark {
        scenario_id: String,
    },
    /// Ask the session-lock authority to lock the session.
    LockSession,
    /// Check the password typed into the lock UI. The session-lock authority
    /// holds it; no request or script ever carries it.
    AuthenticateSession,
    Shutdown,
    /// Shut down, then start the MESH binary on disk in this process's
    /// place. Sent only for a user's request.
    RestartShell,
}

/// A password the core holds for the session lock or the authentication
/// agent.
///
/// `Debug` never prints it, and every owned copy overwrites its bytes when
/// dropped. The input events it was assembled from are wiped by the shell's
/// router; the compositor connection's own buffers are outside this
/// guarantee.
#[derive(Clone, Default)]
pub struct SessionSecret(Vec<u8>);

impl SessionSecret {
    pub fn new(secret: &str) -> Self {
        Self(secret.as_bytes().to_vec())
    }

    /// Take ownership of `secret`'s buffer, so it is wiped on drop.
    pub fn from_string(secret: String) -> Self {
        Self(secret.into_bytes())
    }

    /// Take ownership of `secret`'s buffer, so it is wiped on drop.
    pub fn from_bytes(secret: Vec<u8>) -> Self {
        Self(secret)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Characters held, for an indicator that must not reveal the bytes.
    pub fn char_count(&self) -> usize {
        std::str::from_utf8(&self.0).map_or(self.0.len(), |text| text.chars().count())
    }

    /// Append typed text, refusing to grow past `max_bytes`.
    pub fn push_str(&mut self, text: &str, max_bytes: usize) {
        if self.0.len().saturating_add(text.len()) > max_bytes {
            return;
        }
        if self.0.capacity() < max_bytes {
            // Reserve once, so appending never reallocates and strands an
            // unwiped copy in the old allocation.
            let mut grown = Vec::with_capacity(max_bytes);
            grown.extend_from_slice(&self.0);
            self.wipe();
            self.0 = grown;
        }
        self.0.extend_from_slice(text.as_bytes());
    }

    /// Remove the last character.
    pub fn pop_char(&mut self) {
        let Ok(text) = std::str::from_utf8(&self.0) else {
            self.wipe();
            return;
        };
        let Some((index, _)) = text.char_indices().next_back() else {
            return;
        };
        wipe_bytes(&mut self.0[index..]);
        self.0.truncate(index);
    }

    /// Overwrite and clear the held bytes.
    pub fn wipe(&mut self) {
        wipe_bytes(&mut self.0);
        self.0.clear();
    }

    pub fn take(&mut self) -> Self {
        Self(std::mem::take(&mut self.0))
    }
}

/// Volatile writes keep the optimizer from eliding a wipe of memory that is
/// about to be freed.
fn wipe_bytes(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, exclusively borrowed `u8`.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl Drop for SessionSecret {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl std::fmt::Debug for SessionSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SessionSecret(<redacted>)")
    }
}

#[cfg(test)]
mod session_secret_tests {
    use super::SessionSecret;

    #[test]
    fn debug_never_prints_the_secret() {
        let secret = SessionSecret::new("hunter2");
        assert!(!format!("{secret:?}").contains("hunter2"));
    }

    #[test]
    fn editing_counts_characters_and_respects_the_cap() {
        let mut secret = SessionSecret::default();
        secret.push_str("pä", 8);
        secret.push_str("ss", 8);
        assert_eq!(secret.char_count(), 4);
        secret.push_str("toolong", 8);
        assert_eq!(secret.as_bytes(), "päss".as_bytes());
        secret.pop_char();
        secret.pop_char();
        secret.pop_char();
        assert_eq!(secret.as_bytes(), b"p");
        let taken = secret.take();
        assert!(secret.is_empty());
        assert_eq!(taken.as_bytes(), b"p");
    }
}

/// Effects produced while preparing one frontend frame. Host requests are
/// retained for the existing shell adapter, while typed effects provide the
/// renderer-neutral ABI for callers that already use `mesh-core-frontend-abi`.
#[derive(Debug, Clone, Default)]
pub struct FrontendFrameEffects {
    host_requests: Vec<CoreRequest>,
    host_request_revisions: Vec<Option<FrontendEffectRevision>>,
    typed_effects: Vec<ScopedFrontendEffect>,
}

impl FrontendFrameEffects {
    pub fn from_host_requests(requests: Vec<CoreRequest>) -> Self {
        let request_count = requests.len();
        Self {
            host_requests: requests,
            host_request_revisions: vec![None; request_count],
            typed_effects: Vec::new(),
        }
    }

    pub fn from_host_requests_at(
        requests: Vec<CoreRequest>,
        revision: FrontendEffectRevision,
    ) -> Self {
        Self {
            host_request_revisions: vec![Some(revision); requests.len()],
            host_requests: requests,
            typed_effects: Vec::new(),
        }
    }

    pub fn from_typed_effects(batch: FrontendEffectBatch) -> Self {
        Self {
            host_requests: Vec::new(),
            host_request_revisions: Vec::new(),
            typed_effects: batch.into_scoped().collect(),
        }
    }

    pub fn extend_host_requests<I>(&mut self, requests: I)
    where
        I: IntoIterator<Item = CoreRequest>,
    {
        self.host_requests.extend(requests);
        self.host_request_revisions.extend(
            std::iter::repeat(None)
                .take(self.host_requests.len() - self.host_request_revisions.len()),
        );
    }

    pub fn extend_host_requests_at<I>(&mut self, requests: I, revision: FrontendEffectRevision)
    where
        I: IntoIterator<Item = CoreRequest>,
    {
        let requests = requests.into_iter().collect::<Vec<_>>();
        self.host_requests.extend(requests.iter().cloned());
        self.host_request_revisions
            .extend(std::iter::repeat(Some(revision)).take(requests.len()));
    }

    pub fn extend_typed_effects<I>(&mut self, effects: I)
    where
        I: IntoIterator<Item = ScopedFrontendEffect>,
    {
        self.typed_effects.extend(effects);
    }

    /// Drop effects whose producing revision has been superseded. Keep each
    /// surviving stamp intact: obsolete requests must never be retagged, and
    /// one obsolete request must not discard the rest of a current batch.
    pub fn discard_stale(&mut self, revision: FrontendEffectRevision) -> usize {
        let before = self.host_requests.len() + self.typed_effects.len();
        let mut revisions = std::mem::take(&mut self.host_request_revisions).into_iter();
        self.host_requests.retain(|_| {
            let actual = revisions.next().expect("one revision per host request");
            let keep = actual.is_none_or(|actual| actual == revision);
            if keep {
                self.host_request_revisions.push(actual);
            }
            keep
        });
        self.typed_effects
            .retain(|effect| effect.revision().is_none_or(|actual| actual == revision));
        before - self.host_requests.len() - self.typed_effects.len()
    }

    /// Stamp typed effects with the catalog/runtime revision that produced the
    /// frame. An already stamped effect must agree; silently retagging it would
    /// turn an obsolete capability-bearing request into a current one.
    pub fn bind_revision(
        &mut self,
        revision: FrontendEffectRevision,
    ) -> Result<(), EffectRejection> {
        for actual in self.host_request_revisions.iter().flatten() {
            if *actual != revision {
                return Err(EffectRejection::StaleRevision {
                    effect: "host-request".to_owned(),
                    expected_catalog: revision.catalog(),
                    expected_runtime: revision.runtime(),
                    actual_catalog: actual.catalog(),
                    actual_runtime: actual.runtime(),
                });
            }
        }
        self.host_request_revisions.fill(Some(revision));
        for effect in &self.typed_effects {
            if let Some(actual) = effect.revision()
                && actual != revision
            {
                return Err(EffectRejection::StaleRevision {
                    effect: effect.effect.kind().to_owned(),
                    expected_catalog: revision.catalog(),
                    expected_runtime: revision.runtime(),
                    actual_catalog: actual.catalog(),
                    actual_runtime: actual.runtime(),
                });
            }
        }
        self.typed_effects = self
            .typed_effects
            .drain(..)
            .map(|effect| effect.with_revision(revision))
            .collect();
        Ok(())
    }

    pub fn host_requests(&self) -> &[CoreRequest] {
        &self.host_requests
    }

    pub fn host_request_revisions(&self) -> &[Option<FrontendEffectRevision>] {
        &self.host_request_revisions
    }

    pub fn typed_effects(&self) -> &[ScopedFrontendEffect] {
        &self.typed_effects
    }

    pub fn is_empty(&self) -> bool {
        self.host_requests.is_empty() && self.typed_effects.is_empty()
    }
}

/// The immutable frontend-to-shell publication boundary for one completed
/// frontend evaluation. A frame owns one tree snapshot and the exact catalog,
/// runtime, service, invalidation, diagnostic, paint, and effect metadata that
/// was current when that tree was published.
#[derive(Debug, Clone)]
pub struct FrontendFrame {
    source: EffectSource,
    revisions: FrontendFrameRevisions,
    tree: Option<FrameSnapshot>,
    services: FrontendServiceSnapshot,
    invalidation: FrontendInvalidation,
    diagnostics: Vec<DiagnosticIssue>,
    effects: FrontendFrameEffects,
    child_surface_requests: Vec<ChildSurfaceRequest>,
    paint: FrontendPaintMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrontendFrameError {
    #[error("frontend tree revision {actual} does not match frame tree revision {expected}")]
    TreeRevisionMismatch { expected: u64, actual: u64 },
    #[error("frontend service revision {actual} does not match frame service revision {expected}")]
    ServiceRevisionMismatch { expected: u64, actual: u64 },
    #[error("frontend effect revision does not match frame revision: {message}")]
    EffectRevisionMismatch { message: String },
}

impl FrontendFrame {
    /// Construct a frame after all source, runtime, tree, and side-channel
    /// work has completed. The fallible constructor keeps accidental mixing of
    /// independently revised trees and service snapshots visible to callers.
    pub fn try_new(
        source: EffectSource,
        revisions: FrontendFrameRevisions,
        tree: Option<FrameSnapshot>,
        services: FrontendServiceSnapshot,
        invalidation: FrontendInvalidation,
        diagnostics: Vec<DiagnosticIssue>,
        mut effects: FrontendFrameEffects,
        child_surface_requests: Vec<ChildSurfaceRequest>,
        paint: FrontendPaintMetadata,
    ) -> Result<Self, FrontendFrameError> {
        if let Some(tree) = &tree
            && tree.revision() != revisions.tree
        {
            return Err(FrontendFrameError::TreeRevisionMismatch {
                expected: revisions.tree,
                actual: tree.revision(),
            });
        }
        if services.revision() != revisions.services {
            return Err(FrontendFrameError::ServiceRevisionMismatch {
                expected: revisions.services,
                actual: services.revision(),
            });
        }
        effects
            .bind_revision(revisions.effect_revision())
            .map_err(|error| FrontendFrameError::EffectRevisionMismatch {
                message: error.to_string(),
            })?;
        Ok(Self {
            source,
            revisions,
            tree,
            services,
            invalidation,
            diagnostics,
            effects,
            child_surface_requests,
            paint,
        })
    }

    /// Infallible convenience for trusted host publication code. Untrusted or
    /// independently assembled snapshots should use [`Self::try_new`].
    pub fn new(
        source: EffectSource,
        revisions: FrontendFrameRevisions,
        tree: Option<FrameSnapshot>,
        services: FrontendServiceSnapshot,
        invalidation: FrontendInvalidation,
        diagnostics: Vec<DiagnosticIssue>,
        effects: FrontendFrameEffects,
        child_surface_requests: Vec<ChildSurfaceRequest>,
        paint: FrontendPaintMetadata,
    ) -> Self {
        Self::try_new(
            source,
            revisions,
            tree,
            services,
            invalidation,
            diagnostics,
            effects,
            child_surface_requests,
            paint,
        )
        .expect("frontend frame revisions must agree")
    }

    pub fn source(&self) -> &EffectSource {
        &self.source
    }

    pub const fn revisions(&self) -> FrontendFrameRevisions {
        self.revisions
    }

    pub const fn revision(&self) -> u64 {
        self.revisions.frame
    }

    pub const fn catalog_revision(&self) -> u64 {
        self.revisions.catalog
    }

    pub const fn runtime_revision(&self) -> u64 {
        self.revisions.runtime
    }

    pub const fn tree_revision(&self) -> u64 {
        self.revisions.tree
    }

    pub const fn service_revision(&self) -> u64 {
        self.revisions.services
    }

    pub fn tree(&self) -> Option<&FrameSnapshot> {
        self.tree.as_ref()
    }

    pub fn services(&self) -> &FrontendServiceSnapshot {
        &self.services
    }

    pub fn invalidation(&self) -> &FrontendInvalidation {
        &self.invalidation
    }

    pub fn diagnostics(&self) -> &[DiagnosticIssue] {
        &self.diagnostics
    }

    pub fn effects(&self) -> &FrontendFrameEffects {
        &self.effects
    }

    pub fn child_surface_requests(&self) -> &[ChildSurfaceRequest] {
        &self.child_surface_requests
    }

    pub fn paint(&self) -> &FrontendPaintMetadata {
        &self.paint
    }
}

/// Shell-side lowering for renderer-neutral frontend effects.
///
/// Frontend components and runtime integrations can exchange
/// [`ScopedFrontendEffect`] without importing Wayland, render buffers, or
/// shell storage. This adapter is the only place where those effects become
/// the legacy shell request vocabulary.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShellEffectAdapter;

#[derive(Debug, thiserror::Error)]
pub enum ShellEffectError {
    #[error("frontend effect rejected: {0}")]
    Rejected(#[from] EffectRejection),
}

impl ShellEffectAdapter {
    pub fn lower(effect: ScopedFrontendEffect) -> Result<CoreRequest, ShellEffectError> {
        let revision = effect.revision().ok_or_else(|| {
            ShellEffectError::Rejected(EffectRejection::MissingRevision {
                effect: effect.effect.kind().to_owned(),
            })
        })?;
        Self::lower_at(effect, revision)
    }

    /// Compatibility escape hatch for legacy event fixtures that are not tied
    /// to a live frontend frame. Runtime/frontend publication must use
    /// [`Self::lower_at`] or [`Self::lower_frame`].
    pub fn lower_unchecked(effect: ScopedFrontendEffect) -> Result<CoreRequest, ShellEffectError> {
        effect.authorize()?;
        Self::lower_authorized(effect)
    }

    /// Lower an effect only when it was produced against the current catalog
    /// and runtime revisions. This is the required path for frame effects.
    pub fn lower_at(
        effect: ScopedFrontendEffect,
        revision: FrontendEffectRevision,
    ) -> Result<CoreRequest, ShellEffectError> {
        effect.authorize_at(revision)?;
        Self::lower_authorized(effect)
    }

    /// Lower all typed effects from a frame after checking the frame itself and
    /// every effect against the adapter's current revisions.
    pub fn lower_frame(
        frame: &FrontendFrame,
        revision: FrontendEffectRevision,
    ) -> Result<Vec<CoreRequest>, ShellEffectError> {
        let frame_revision =
            FrontendEffectRevision::new(frame.catalog_revision(), frame.runtime_revision());
        if frame_revision != revision {
            return Err(ShellEffectError::Rejected(EffectRejection::StaleRevision {
                effect: "frontend-frame".to_owned(),
                expected_catalog: revision.catalog(),
                expected_runtime: revision.runtime(),
                actual_catalog: frame_revision.catalog(),
                actual_runtime: frame_revision.runtime(),
            }));
        }
        for actual in frame.effects().host_request_revisions().iter().flatten() {
            if *actual != revision {
                return Err(ShellEffectError::Rejected(EffectRejection::StaleRevision {
                    effect: "host-request".to_owned(),
                    expected_catalog: revision.catalog(),
                    expected_runtime: revision.runtime(),
                    actual_catalog: actual.catalog(),
                    actual_runtime: actual.runtime(),
                }));
            }
        }
        let mut requests = frame.effects().host_requests().to_vec();
        requests.extend(
            frame
                .effects()
                .typed_effects()
                .iter()
                .cloned()
                .map(|effect| Self::lower_at(effect, revision))
                .collect::<Result<Vec<_>, _>>()?,
        );
        Ok(requests)
    }

    fn lower_authorized(effect: ScopedFrontendEffect) -> Result<CoreRequest, ShellEffectError> {
        let ScopedFrontendEffect { scope, effect } = effect;
        let source_module_id = scope.source().module_id.clone();
        let source_capabilities = scope.capabilities().clone();
        Ok(match effect {
            FrontendEffect::Surface(effect) => match effect {
                SurfaceEffect::Toggle { surface_id } => CoreRequest::ToggleSurface { surface_id },
                SurfaceEffect::Show { surface_id } => CoreRequest::ShowSurface { surface_id },
                SurfaceEffect::Hide { surface_id } => CoreRequest::HideSurface { surface_id },
                SurfaceEffect::HidePopover {
                    surface_id,
                    defer_for_hover_bridge,
                } => CoreRequest::HidePopover {
                    surface_id,
                    defer_for_hover_bridge,
                },
                SurfaceEffect::SetRole { surface_id, role } => CoreRequest::SetSurfaceRole {
                    surface_id,
                    role: match role {
                        SurfaceRole::Layer => mesh_core_wayland::SurfaceRole::Layer,
                        SurfaceRole::Window => mesh_core_wayland::SurfaceRole::Window,
                    },
                },
                SurfaceEffect::ToggleRole { surface_id } => {
                    CoreRequest::ToggleSurfaceRole { surface_id }
                }
                SurfaceEffect::SetChildRole {
                    surface_id,
                    node_key,
                    role,
                } => CoreRequest::SetChildSurfaceRole {
                    surface_id,
                    node_key,
                    role: match role {
                        SurfaceRole::Layer => mesh_core_wayland::SurfaceRole::Layer,
                        SurfaceRole::Window => mesh_core_wayland::SurfaceRole::Window,
                    },
                },
                SurfaceEffect::Position {
                    surface_id,
                    margin_top,
                    margin_left,
                } => CoreRequest::PositionSurface {
                    surface_id,
                    margin_top,
                    margin_left,
                },
                SurfaceEffect::ActivatePopover {
                    surface_id,
                    trigger_surface,
                    trigger_key,
                    focus,
                } => CoreRequest::ActivatePopover {
                    surface_id,
                    trigger_surface,
                    trigger_key,
                    focus,
                },
            },
            FrontendEffect::Service(effect) => match effect {
                ServiceEffect::Call {
                    interface,
                    command,
                    payload,
                    call_id,
                    instance_id,
                } => CoreRequest::ServiceCall {
                    interface,
                    command,
                    payload,
                    call_id,
                    source_instance_id: instance_id,
                    source_module_id,
                    source_capabilities,
                },
                ServiceEffect::Cancel {
                    interface,
                    call_id,
                    instance_id,
                } => CoreRequest::CancelServiceCall {
                    interface,
                    call_id,
                    source_instance_id: instance_id,
                    source_module_id,
                    source_capabilities,
                },
            },
            FrontendEffect::SetLocale { locale } => CoreRequest::SetLocale { locale },
            FrontendEffect::SetHourCycle { hour_cycle } => CoreRequest::SetHourCycle { hour_cycle },
            FrontendEffect::SetFirstDay { first_day } => CoreRequest::SetFirstDay { first_day },
            FrontendEffect::WriteClipboard { text } => CoreRequest::WriteClipboard { text },
            FrontendEffect::Debug(effect) => match effect {
                DebugEffect::ToggleOverlay => CoreRequest::ToggleDebugOverlay,
                DebugEffect::ToggleLayoutBounds => CoreRequest::ToggleDebugLayoutBounds,
                DebugEffect::ToggleElementPicker => CoreRequest::ToggleDebugElementPicker,
                DebugEffect::OpenSource { path, line } => {
                    CoreRequest::OpenDebugSource { path, line }
                }
                DebugEffect::ToggleProfiling => CoreRequest::ToggleDebugProfiling,
                DebugEffect::RunBenchmark { scenario_id } => {
                    CoreRequest::RunDebugBenchmark { scenario_id }
                }
            },
        })
    }

    pub fn lower_batch(batch: FrontendEffectBatch) -> Result<Vec<CoreRequest>, ShellEffectError> {
        batch.into_scoped().map(Self::lower).collect()
    }
}

impl mesh_core_frontend_abi::FrontendEffectSink for ShellEffectAdapter {
    type Request = CoreRequest;
    type Error = ShellEffectError;

    fn publish(&mut self, effect: ScopedFrontendEffect) -> Result<Self::Request, Self::Error> {
        Self::lower(effect)
    }
}

#[cfg(test)]
mod effect_adapter_tests {
    use super::*;
    use mesh_core_capability::Capability;
    use serde_json::json;

    fn scope(capability: &str) -> EffectScope {
        let capabilities = mesh_core_capability::CapabilitySet::from_ids([capability]);
        EffectScope::new(
            EffectSource::new("@mesh/test", Some("instance".into())),
            capabilities,
        )
        .with_revision(FrontendEffectRevision::new(4, 9))
    }

    #[test]
    fn adapter_defers_service_authorization_to_contract_aware_dispatch() {
        let effect = ScopedFrontendEffect::new(
            EffectScope::new(
                EffectSource::new("@mesh/test", Some("instance".into())),
                mesh_core_capability::CapabilitySet::default(),
            )
            .with_revision(FrontendEffectRevision::new(4, 9)),
            FrontendEffect::Service(ServiceEffect::Call {
                interface: "mesh.audio".into(),
                command: "set_volume".into(),
                payload: json!({ "percent": 50 }),
                call_id: 1,
                instance_id: "instance".into(),
            }),
        );

        // Operation capabilities come from the interface contract, which the
        // adapter does not hold; it forwards the caller's grants for the
        // shell to check at dispatch.
        assert!(matches!(
            ShellEffectAdapter::lower(effect),
            Ok(CoreRequest::ServiceCall { source_capabilities, .. })
                if source_capabilities.granted().is_empty()
        ));
    }

    #[test]
    fn adapter_lowers_service_effects_with_source_identity() {
        let effect = ScopedFrontendEffect::new(
            scope("service.audio.control"),
            FrontendEffect::Service(ServiceEffect::Call {
                interface: "mesh.audio".into(),
                command: "set_volume".into(),
                payload: json!({ "percent": 50 }),
                call_id: 7,
                instance_id: "instance".into(),
            }),
        );

        assert!(matches!(
            ShellEffectAdapter::lower(effect),
            Ok(CoreRequest::ServiceCall {
                interface,
                command,
                call_id: 7,
                source_instance_id,
                source_module_id,
                source_capabilities,
                ..
            }) if interface == "mesh.audio"
                && command == "set_volume"
                && source_instance_id == "instance"
                && source_module_id == "@mesh/test"
                && source_capabilities.is_granted(&Capability::new("service.audio.control"))
        ));
    }
}

#[cfg(test)]
mod frontend_frame_tests {
    use super::*;
    use mesh_core_elements::WidgetNode;

    fn effect_scope(capability: &str) -> EffectScope {
        let capabilities = mesh_core_capability::CapabilitySet::from_ids([capability]);
        EffectScope::new(
            EffectSource::new("@mesh/test", Some("surface".into())),
            capabilities,
        )
    }

    fn frame_tree(revision: u64) -> FrameSnapshot {
        let root = WidgetNode::new("box");
        FrameSnapshot::complete(&root, revision, None).expect("valid frame tree")
    }

    #[test]
    fn frontend_frame_keeps_all_publication_inputs_at_one_revision_boundary() {
        let tree = frame_tree(7);
        let observations = ServiceObservationSummary {
            update_services: vec!["audio".into()],
            cached_update_services: vec!["power".into()],
            interface_events: vec![ServiceInterfaceEventSubscription {
                service: "audio".into(),
                event: "changed".into(),
            }],
            foreground_services: vec!["audio".into()],
            background_services: Vec::new(),
        };
        let frame = FrontendFrame::try_new(
            EffectSource::new("@mesh/test", Some("surface".into())),
            FrontendFrameRevisions::new(11, 4, 9, 7, 3),
            Some(tree),
            FrontendServiceSnapshot::new(3, observations.clone()),
            FrontendInvalidation::default(),
            Vec::new(),
            FrontendFrameEffects::from_host_requests(vec![CoreRequest::ShowSurface {
                surface_id: "@mesh/test".into(),
            }]),
            Vec::new(),
            FrontendPaintMetadata::new(12, Vec::new()),
        )
        .expect("matching frame revisions");

        assert_eq!(frame.revisions().frame, 11);
        assert_eq!(frame.revisions().catalog, 4);
        assert_eq!(frame.revisions().runtime, 9);
        assert_eq!(frame.tree().map(FrameSnapshot::revision), Some(7));
        assert_eq!(frame.services().revision(), 3);
        assert_eq!(frame.services().observations(), &observations);
        assert_eq!(frame.effects().host_requests().len(), 1);
        assert_eq!(
            frame.effects().host_request_revisions(),
            &[Some(FrontendEffectRevision::new(4, 9))]
        );
        assert_eq!(frame.paint().display_list_generation(), 12);
    }

    #[test]
    fn frontend_frame_rejects_mixed_tree_and_service_revisions() {
        let tree = frame_tree(7);
        let error = FrontendFrame::try_new(
            EffectSource::new("@mesh/test", None),
            FrontendFrameRevisions::new(1, 2, 3, 8, 5),
            Some(tree),
            FrontendServiceSnapshot::new(5, ServiceObservationSummary::default()),
            FrontendInvalidation::default(),
            Vec::new(),
            FrontendFrameEffects::default(),
            Vec::new(),
            FrontendPaintMetadata::default(),
        )
        .expect_err("tree revision mismatch must be rejected");

        assert_eq!(
            error,
            FrontendFrameError::TreeRevisionMismatch {
                expected: 8,
                actual: 7,
            }
        );

        let tree = frame_tree(7);
        let error = FrontendFrame::try_new(
            EffectSource::new("@mesh/test", None),
            FrontendFrameRevisions::new(1, 2, 3, 7, 5),
            Some(tree),
            FrontendServiceSnapshot::new(4, ServiceObservationSummary::default()),
            FrontendInvalidation::default(),
            Vec::new(),
            FrontendFrameEffects::default(),
            Vec::new(),
            FrontendPaintMetadata::default(),
        )
        .expect_err("service revision mismatch must be rejected");

        assert_eq!(
            error,
            FrontendFrameError::ServiceRevisionMismatch {
                expected: 5,
                actual: 4,
            }
        );
    }

    #[test]
    fn shell_adapter_rejects_typed_effects_from_obsolete_frame_revisions() {
        let frame = FrontendFrame::try_new(
            EffectSource::new("@mesh/test", Some("surface".into())),
            FrontendFrameRevisions::new(1, 4, 9, 0, 0),
            None,
            FrontendServiceSnapshot::new(0, ServiceObservationSummary::default()),
            FrontendInvalidation::default(),
            Vec::new(),
            FrontendFrameEffects::from_typed_effects(FrontendEffectBatch::new(
                effect_scope("shell.surface"),
                vec![FrontendEffect::Surface(SurfaceEffect::Show {
                    surface_id: "@mesh/test".into(),
                })],
            )),
            Vec::new(),
            FrontendPaintMetadata::default(),
        )
        .expect("frame effects should be bound to the frame revisions");

        assert!(matches!(
            ShellEffectAdapter::lower_frame(&frame, FrontendEffectRevision::new(5, 9)),
            Err(ShellEffectError::Rejected(
                EffectRejection::StaleRevision { .. }
            ))
        ));
        assert!(matches!(
            ShellEffectAdapter::lower_frame(
                &frame,
                FrontendEffectRevision::new(4, 9)
            ),
            Ok(requests) if matches!(requests.as_slice(), [CoreRequest::ShowSurface { .. }])
        ));
    }

    #[test]
    fn stale_effect_filter_preserves_current_and_unbound_requests() {
        let current = FrontendEffectRevision::new(5, 9);
        let mut effects = FrontendFrameEffects::from_host_requests_at(
            vec![CoreRequest::Shutdown],
            FrontendEffectRevision::new(4, 9),
        );
        effects.extend_host_requests_at(
            vec![CoreRequest::ShowSurface {
                surface_id: "old-runtime".into(),
            }],
            FrontendEffectRevision::new(5, 8),
        );
        effects.extend_host_requests_at(
            vec![CoreRequest::ShowSurface {
                surface_id: "current".into(),
            }],
            current,
        );
        effects.extend_host_requests(vec![CoreRequest::Shutdown]);
        effects.extend_typed_effects([
            ScopedFrontendEffect::new(
                effect_scope("shell.surface"),
                FrontendEffect::Surface(SurfaceEffect::Show {
                    surface_id: "old".into(),
                }),
            )
            .with_revision(FrontendEffectRevision::new(5, 8)),
            ScopedFrontendEffect::new(
                effect_scope("shell.surface"),
                FrontendEffect::Surface(SurfaceEffect::Show {
                    surface_id: "current".into(),
                }),
            )
            .with_revision(current),
        ]);
        assert_eq!(effects.discard_stale(current), 3);
        assert!(
            matches!(effects.host_requests(), [CoreRequest::ShowSurface { surface_id }, CoreRequest::Shutdown] if surface_id == "current")
        );
        assert_eq!(effects.host_request_revisions(), &[Some(current), None]);
        assert_eq!(effects.typed_effects().len(), 1);
        assert_eq!(effects.typed_effects()[0].revision(), Some(current));
        effects.bind_revision(current).unwrap();
        assert_eq!(effects.discard_stale(current), 0);
    }

    #[test]
    fn frontend_frame_rejects_stale_host_requests() {
        let frame = FrontendFrame::try_new(
            EffectSource::new("@mesh/test", Some("surface".into())),
            FrontendFrameRevisions::new(1, 5, 9, 0, 0),
            None,
            FrontendServiceSnapshot::new(0, ServiceObservationSummary::default()),
            FrontendInvalidation::default(),
            Vec::new(),
            FrontendFrameEffects::from_host_requests_at(
                vec![CoreRequest::ShowSurface {
                    surface_id: "@mesh/test".into(),
                }],
                FrontendEffectRevision::new(4, 9),
            ),
            Vec::new(),
            FrontendPaintMetadata::default(),
        )
        .expect_err("host requests from an older catalog must be rejected");

        assert!(matches!(
            frame,
            FrontendFrameError::EffectRevisionMismatch { message }
                if message.contains("host-request")
                    && message.contains("expected catalog/runtime 5/9")
        ));
    }

    #[test]
    fn frontend_frame_rejects_host_requests_from_an_old_runtime() {
        let frame = FrontendFrame::try_new(
            EffectSource::new("@mesh/test", Some("surface".into())),
            FrontendFrameRevisions::new(1, 5, 9, 0, 0),
            None,
            FrontendServiceSnapshot::new(0, ServiceObservationSummary::default()),
            FrontendInvalidation::default(),
            Vec::new(),
            FrontendFrameEffects::from_host_requests_at(
                vec![CoreRequest::ShowSurface {
                    surface_id: "@mesh/test".into(),
                }],
                FrontendEffectRevision::new(5, 8),
            ),
            Vec::new(),
            FrontendPaintMetadata::default(),
        )
        .expect_err("host requests from an older runtime must be rejected");

        assert!(matches!(
            frame,
            FrontendFrameError::EffectRevisionMismatch { message }
                if message.contains("host-request")
                    && message.contains("expected catalog/runtime 5/9")
                    && message.contains("got 5/8")
        ));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabFocusTarget {
    /// First tabbable in the target surface's tree.
    First,
    /// Last tabbable in the target surface's tree.
    Last,
    /// The named key itself.
    AtKey(String),
    /// Tabbable that immediately follows `key` in the target surface's tree order.
    AfterKey(String),
}

#[derive(Debug, Clone)]
pub enum CoreEvent {
    Started,
    SurfaceVisibilityChanged {
        surface_id: SurfaceId,
        visible: bool,
    },
    ThemeChanged {
        snapshot: std::sync::Arc<mesh_core_theme::ThemeSnapshot>,
    },
    LocaleChanged {
        /// The complete committed selection, including its fallback chain and
        /// revision. Subscribers must not reconstruct locale state from the
        /// active tag alone.
        selection: mesh_core_locale::LocaleSelection,
    },
    ShuttingDown,
}

#[derive(Debug, Clone)]
pub enum ServiceEvent {
    Updated {
        service: String,
        source_module: String,
        /// Structured state emitted by the backend module.
        payload: serde_json::Value,
    },
    InterfaceEvent {
        service: String,
        source_module: String,
        name: String,
        payload: serde_json::Value,
    },
}

/// One immutable payload and fingerprint shared by the frontend recipients
/// of an admitted service update.
pub struct SharedServicePayload {
    pub value: Arc<serde_json::Value>,
    pub fingerprint: u64,
}

impl SharedServicePayload {
    pub fn new(payload: &serde_json::Value) -> Self {
        Self::from_shared(Arc::new(payload.clone()))
    }

    /// Share a snapshot the caller already holds, without copying it.
    pub fn from_shared(value: Arc<serde_json::Value>) -> Self {
        let fingerprint = mesh_core_scripting::ScriptContext::service_payload_fingerprint(&value);
        Self { value, fingerprint }
    }
}

/// What output placement reads from a root surface: its protocol role,
/// layer, anchor, whether it starts visible, and its raw `surface.output`
/// (`follow`, `every`, `primary` or a connector name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurfaceOutputHint<'a> {
    pub role: mesh_core_wayland::SurfaceRole,
    pub layer: mesh_core_wayland::Layer,
    pub edge: mesh_core_wayland::Edge,
    pub visible_on_start: bool,
    pub output: &'a str,
}

/// What a module action's handler did.
#[derive(Debug)]
pub enum ModuleActionOutcome {
    Ran {
        requests: Vec<CoreRequest>,
        /// The surface should be shown and given the keyboard.
        focus: bool,
    },
    /// The handler raised an error, does not exist, or its component never
    /// started. No request it made is issued.
    Failed,
}

pub trait ShellComponent: Send {
    fn set_paint_context(&mut self, _context: mesh_core_render::PaintContext) {}
    fn id(&self) -> &str;
    fn surface_id(&self) -> &str;
    /// Return the last atomically published frontend frame. The snapshot is
    /// immutable and remains valid until the component publishes a newer one.
    fn frontend_frame(&self) -> Option<FrontendFrame> {
        None
    }
    fn initial_visibility(&self) -> Option<bool> {
        None
    }
    fn mount(&mut self, ctx: ComponentContext) -> Result<Vec<CoreRequest>, ComponentError>;
    /// Diagnostic work the component skipped at mount, packaged to run on
    /// another thread. It must not touch the component itself.
    fn take_deferred_mount_check(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        None
    }
    /// Contain a failure raised at the shell/component boundary. Frontend
    /// implementations can retain their last-known-good tree or install a
    /// bounded placeholder; simpler components may leave this as a no-op while
    /// the shell still records and supervises the failure.
    fn isolate_runtime_failure(&mut self, _phase: &str, _message: &str) -> bool {
        false
    }
    /// Clear a failure placeholder after a successful source replacement.
    fn clear_runtime_failure(&mut self) {}
    /// Tear down this component and run authored frontend lifecycle cleanup.
    ///
    /// Implementations should make this idempotent: the shell may call it
    /// before a reload, deactivation, replacement, or shutdown, and a drop
    /// guard may subsequently release the component.
    fn unmount(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// Handle a declared alias inside this surface. None keeps normal root visibility handling.
    fn handle_surface_alias(
        &mut self,
        _alias: &str,
        _action: &str,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        Ok(None)
    }
    fn handle_core_event(&mut self, event: &CoreEvent) -> Result<Vec<CoreRequest>, ComponentError>;
    fn handle_service_event(
        &mut self,
        event: &ServiceEvent,
    ) -> Result<Vec<CoreRequest>, ComponentError>;
    /// Deliver a service update with the Rust-owned shell snapshot generation
    /// that admitted it. Implementations may use this to reject an older
    /// snapshot that was queued behind a newer provider state.
    fn handle_service_event_with_generation(
        &mut self,
        event: &ServiceEvent,
        _generation: u64,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.handle_service_event(event)
    }
    fn handle_shared_service_update(
        &mut self,
        event: &ServiceEvent,
        generation: u64,
        _payload: &SharedServicePayload,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.handle_service_event_with_generation(event, generation)
    }
    /// Deliver a terminal correlated service result to the matching frontend
    /// instance. Returns true when this component owns the instance.
    fn deliver_service_call_result(
        &mut self,
        _instance_id: &str,
        _call_id: u64,
        _status: &str,
        _result: &serde_json::Value,
    ) -> bool {
        false
    }
    fn observes_service_event(&self, _event: &ServiceEvent) -> bool {
        true
    }
    /// The compositor has released this root's role and keyboard focus.
    /// A root shown again before confirmation receives no stale notification.
    /// `interrupted` means a lock or credential dialog took precedence.
    fn surface_unmapped(&mut self, _interrupted: bool) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// Run the effects a service update left for the next paint and return
    /// the host requests they made. The shell calls this for hidden surfaces,
    /// which do not paint but may need to react (to show themselves).
    fn settle_effects_offscreen(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// Take host requests produced by a completed paint. Each request is
    /// returned once; the shell queues it with this component's effect origin.
    fn take_paint_requests(&mut self) -> Vec<CoreRequest> {
        Vec::new()
    }
    /// Record a payload for a declared-but-unread service without the full
    /// update path. A surface with no tree yet reads no field, so it is not a
    /// delivery target, but the payload must still seed its runtime later.
    fn cache_service_payload(&mut self, _event: &ServiceEvent) {}
    /// Cache a service update together with its authoritative Rust snapshot
    /// generation. Components without a cache can use the legacy hook.
    fn cache_service_payload_with_generation(&mut self, event: &ServiceEvent, _generation: u64) {
        self.cache_service_payload(event);
    }
    fn cache_shared_service_update(
        &mut self,
        event: &ServiceEvent,
        generation: u64,
        _payload: &SharedServicePayload,
    ) {
        self.cache_service_payload_with_generation(event, generation);
    }
    fn service_observation_summary(&self) -> Option<ServiceObservationSummary> {
        None
    }
    /// A value that changes whenever [`Self::service_observation_summary`]
    /// would, computed without building the summary. `None` means the
    /// component cannot tell, and the summary is read every time.
    fn service_observation_token(&self) -> Option<u64> {
        None
    }
    fn wants_tick(&self) -> bool {
        true
    }
    /// Next `tick()` deadline, or `None` with no pending timer. The default
    /// keeps the roughly-60Hz contract for components that never opted in.
    fn next_tick_deadline(&self) -> Option<Instant> {
        Some(Instant::now() + Duration::from_millis(16))
    }
    fn tick(&mut self) -> Result<Vec<CoreRequest>, ComponentError>;
    fn wants_render(&self) -> bool;
    /// Whether the parent surface needs painting, independently of child work.
    fn wants_parent_render(&self) -> bool {
        self.wants_render()
    }
    /// Restrict an animation-only frame to the realized child targets it affects.
    /// `None` keeps the conservative parent/child readiness gate, including
    /// input, script, resource, and geometry changes with unknown coverage.
    fn animation_child_render_targets(&self, _child_node_keys: &[&str]) -> Option<Vec<String>> {
        None
    }
    /// Discard child-only paint work when its target is unsupported or dismissed.
    fn discard_child_surface_paint(&mut self, _node_key: &str) {}
    /// A paint-only frame, implying no script, layout, or style change.
    fn request_paint(&mut self) {}
    /// The session went idle (no input on any seat for the compositor's idle
    /// timeout) or became active again. An idle session watches nothing, so
    /// a component pauses animation that never ends.
    fn set_session_idle(&mut self, _idle: bool) {}
    /// Refresh the target whose asynchronously requested paint resource changed.
    fn request_resource_paint(&mut self, _child_key: Option<&str>) {
        self.request_paint();
    }

    /// The shell drew pixels the component did not paint (debug overlays)
    /// into its paint buffer, so retained pixels must not be moved in place
    /// until the next full repaint replaces them.
    fn buffer_overlaid(&mut self) {}
    /// Seed queries on axes that have no content size yet. The hint neither
    /// measures content nor overrides a previously configured query size.
    fn set_initial_style_container_size(&mut self, _size: (u32, u32)) {}
    fn surface_size_changed(&mut self, _width: u32, _height: u32) -> bool {
        false
    }
    /// Returns whether a restyle is owed. Only window surfaces ever see
    /// anything but the default.
    fn surface_window_states_changed(&mut self, _states: WindowStates) -> bool {
        false
    }
    /// Returns whether a restyle is owed. The role is a CSS state
    /// (`:windowed`) and inverts sizing, so both directions invalidate.
    fn surface_role_changed(&mut self, _role: mesh_core_wayland::SurfaceRole) -> bool {
        false
    }
    /// The role this component's surface is currently realized under.
    fn surface_role(&self) -> mesh_core_wayland::SurfaceRole {
        mesh_core_wayland::SurfaceRole::Layer
    }
    /// The keyboard interactivity this surface asks the compositor for,
    /// including any runtime override. Known before the first render.
    fn surface_keyboard_mode(&self) -> mesh_core_wayland::KeyboardMode {
        mesh_core_wayland::KeyboardMode::None
    }
    /// Whether [`CoreRequest::SetSurfaceRole`] applies to this surface.
    fn surface_promotable(&self) -> bool {
        false
    }
    /// The placement facts that decide which outputs the surface is shown
    /// on (spec 01 §3.3). `None` for a component the shell does not place.
    fn surface_output_hint(&self) -> Option<SurfaceOutputHint<'_>> {
        None
    }
    /// Tell the component which output the shell placed its surface on, so
    /// scripts can read `surface.output`.
    fn set_surface_output(&mut self, _output: Option<&str>) {}
    /// Tell the component the safe-area insets and usable work area for its
    /// placed output, so scripts can read `surface.safe_area` and
    /// `surface.work_area`.
    fn set_surface_safe_area(&mut self, _insets: SafeAreaInsets, _work_area: Option<(u32, u32)>) {}
    /// Queue script preparation without mounting or painting the hidden
    /// surface. Returns whether work was scheduled.
    fn prepare_hidden_scripts(&self) -> bool {
        false
    }
    /// Resolve, off the shell thread, the icons the hidden surface will ask
    /// for when it first paints, so they are cached by then. Returns whether
    /// work was scheduled.
    fn prepare_hidden_icons(&self) -> bool {
        false
    }
    /// Revision of the normalized surface policy accepted by this component.
    /// The shell uses it to seed presentation configs without publishing a
    /// speculative generation before the compositor accepts the change.
    fn surface_policy_revision(&self) -> u64 {
        0
    }
    /// Promote or demote an embedded widget identified by its retained node
    /// key. The default is a no-op for non-frontend components.
    fn set_child_surface_promoted(&mut self, _node_key: &str, _promoted: bool) -> bool {
        false
    }
    fn render(&mut self, surface: &mut dyn ShellSurface) -> Result<(), ComponentError>;
    /// Paint one frame. `extent` carries the content size and the padded buffer
    /// size separately — see [`SurfaceExtent`]; laying out against the padded
    /// size is the bug that type exists to prevent.
    fn paint(
        &mut self,
        theme: &Theme,
        extent: SurfaceExtent,
        canvas: &mut SurfaceCanvas,
        scale: f32,
    ) -> Result<(), ComponentError>;
    fn theme_changed(&mut self) -> Result<(), ComponentError>;
    fn locale_changed(&mut self, _locale: &LocaleEngine) -> Result<(), ComponentError> {
        Ok(())
    }
    /// Snapshot a capability-authorized source at a real Wayland press.
    fn drag_source(&self, _point: TransferPoint<'_>) -> Option<mesh_core_wayland::DragSource> {
        None
    }
    /// Release local pointer capture after the compositor takes the drag.
    fn drag_started(&mut self) {}
    fn drop_target(&self, _point: TransferPoint<'_>) -> Option<mesh_core_wayland::DropTarget> {
        None
    }
    /// Revalidate a completed transfer before dispatch. None rejects a stale target.
    fn handle_drop(
        &mut self,
        _point: TransferPoint<'_>,
        _target: &mesh_core_wayland::DropTarget,
        _data: mesh_core_wayland::Transfer,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        Ok(None)
    }
    fn handle_input(
        &mut self,
        _theme: &Theme,
        _width: u32,
        _height: u32,
        _input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// Input in child-surface-local coordinates. `content_offset` is where the
    /// subtree's box starts inside the padded child buffer and must match the
    /// offset it was painted at, or hit testing is skewed by the padding.
    fn handle_child_surface_input(
        &mut self,
        _node_key: &str,
        theme: &Theme,
        width: u32,
        height: u32,
        _content_offset: (f32, f32),
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.handle_input(theme, width, height, input)
    }
    /// Return the focused editable field's UTF-8 byte-indexed surrounding
    /// text, or `None` when this component has no focused input.
    fn text_input_state(&self) -> Option<TextInputState> {
        None
    }
    /// Whether the current pointer hover target should use an interactive cursor.
    fn hovered_target_is_interactive(&self) -> bool {
        false
    }
    /// The CSS `cursor` the hover target or its nearest ancestor declares;
    /// `None` leaves the choice to [`Self::hovered_target_is_interactive`].
    fn hovered_cursor(&self) -> Option<&'static str> {
        None
    }
    /// Cross-surface Tab transfer; a no-op for non-frontend components.
    fn receive_focus_transfer(
        &mut self,
        _target: &TabFocusTarget,
        _return_focus: Option<(SurfaceId, String)>,
        _close_on_focus_leave: bool,
    ) {
    }
    /// Drop focus state on a component that just transferred focus away.
    fn release_focus_for_transfer(&mut self) {}
    /// The surface was focused from the keyboard with no pointer involved:
    /// focus its first Tab stop, with a ring, unless something is focused.
    fn receive_keyboard_entry(&mut self) {}
    /// Whether this root declares `mesh.surface.role: "auth-prompt"`, the
    /// dialog only the authentication agent shows.
    fn is_auth_prompt(&self) -> bool {
        false
    }
    /// Fill this component's password field with one placeholder per
    /// character the core holds for it, as if typed, so scripts learn the
    /// length and never the text. `None` when no password field is laid out
    /// yet; the caller asks again.
    fn set_secret_length(
        &mut self,
        _characters: usize,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        Ok(None)
    }
    /// Record that `trigger_key` activated the popover at `popover_surface`.
    fn register_popover_trigger(&mut self, _trigger_key: String, _popover_surface: SurfaceId) {}
    /// Drop a previously-registered popover trigger when the popover hides.
    fn unregister_popover_trigger(&mut self, _popover_surface: &str) {}
    /// Override the surface's effective keyboard_mode at runtime.
    fn set_keyboard_mode_override(&mut self, _mode: Option<KeyboardMode>) {}
    /// While promoted, the `xdg_positioner` places the surface, so the host
    /// skips the layer-surface anchor/margin/size path.
    fn set_popup_promoted(&mut self, _promoted: bool) {}
    /// Whether a focused, authorized shortcut editor owns the next chord.
    fn recording_shortcut(&self) -> bool { false }
    /// Show or hide key hints, or toggle them when `enabled` is absent.
    fn set_key_hints(&mut self, _enabled: Option<bool>) {}
    fn debug_keybinds(&self) -> Vec<mesh_core_debug::DebugKeybindEntry> {
        Vec::new()
    }
    /// Metadata for a picked component instance, excluding values and script source.
    fn inspect_script(&self, _instance: Option<&str>) -> Option<serde_json::Value> {
        None
    }
    fn set_profiling_enabled(&mut self, _enabled: bool) {}
    fn take_profiling_records(&mut self) -> Vec<ComponentProfilingRecord> {
        Vec::new()
    }
    fn take_invalidation_snapshot(
        &mut self,
    ) -> Option<mesh_core_debug::ProfilingInvalidationSnapshot> {
        None
    }
    /// Damage from the most recent paint; empty means skip the present.
    fn take_present_damage(&mut self) -> Vec<DamageRect> {
        Vec::new()
    }
    /// Whether pending dirtiness should be resolved in the same render pass.
    fn wants_immediate_rerender(&self) -> bool {
        self.wants_render()
    }
    fn source_path(&self) -> Option<&Path> {
        None
    }
    /// Every source path that should trigger a recompile when modified.
    fn watched_source_paths(&self) -> Vec<PathBuf> {
        self.source_path().map(PathBuf::from).into_iter().collect()
    }
    fn reload_source(&mut self) -> Result<bool, ComponentError> {
        Ok(false)
    }
    /// Adopt a newly published frontend-module catalog generation.
    ///
    /// Components that do not compose installable frontend modules can ignore
    /// this notification. Returns whether the component invalidated render
    /// state in response.
    fn frontend_catalog_changed(&mut self) -> bool {
        false
    }
    /// Adopt a freshly loaded settings store.
    ///
    /// Every user decision lives in one file, so the shell reloads it once and
    /// hands the same store to every component rather than each component
    /// stat-ing and parsing its own file. Returns whether anything this
    /// component actually reads changed.
    fn apply_settings(
        &mut self,
        _settings: &Arc<mesh_core_config::SettingsStore>,
    ) -> Result<bool, ComponentError> {
        Ok(false)
    }
    /// Return a settings-selected role that still needs the shell's
    /// transactional transition supervisor. Components stage this separately
    /// from their realized role so the supervisor can tear down child
    /// surfaces, focus state, and compositor bookkeeping atomically.
    fn pending_surface_role_change(&self) -> Option<mesh_core_wayland::SurfaceRole> {
        None
    }
    /// Return the retained display list paint commands from the most recent paint,
    /// for opaque region computation.
    fn display_list_first_paint_command(&self) -> Option<&DisplayPaintCommand> {
        self.display_list_paint_commands().first()
    }
    fn display_list_paint_commands(&self) -> &[DisplayPaintCommand] {
        &[]
    }
    /// Stable compositor blur regions for the parent surface, derived from the
    /// full widget tree (not the scoped paint-command selection) so partial
    /// retained repaints never collapse them to a whole-surface blur.
    fn display_list_blur_regions(&self) -> &[DamageRect] {
        &[]
    }
    /// Compositor blur regions of overlay chrome painted outside the display
    /// list, such as a tooltip with `backdrop-filter`, in surface coordinates.
    fn tooltip_blur_regions(&self) -> &[DamageRect] {
        &[]
    }
    fn display_list_generation(&self) -> u64 {
        0
    }
    /// Authoritative paint generation for a promoted child subtree. Returning
    /// `None` keeps conservative eager child repainting.
    fn child_surface_paint_generation(&self, _node_key: &str) -> Option<u64> {
        None
    }
    /// Return logical child-local damage produced by the most recent
    /// `paint_child_surface` call. `None` keeps the conservative full-surface
    /// present used by components without retained child damage tracking.
    fn child_surface_present_damage(&self, _node_key: &str) -> Option<Vec<DamageRect>> {
        None
    }
    /// Regions of the child subtree's nodes with an active
    /// `backdrop-filter`, in child-local logical coordinates (including the
    /// content padding offset passed to `paint_child_surface`). Drives the
    /// compositor blur region (blur protocol) for promoted popups, the
    /// same way the parent surface's display list drives its blur region.
    fn child_surface_blur_regions(&self, _node_key: &str) -> Vec<DamageRect> {
        Vec::new()
    }
    /// The interactive content size, excluding any tooltip-overlay buffer padding.
    /// Used to confine the surface's pointer input region to the real content so
    /// clicks over the padding fall through to the windows beneath. `None` leaves
    /// the input region at the whole-surface default.
    fn content_input_size(&self) -> Option<(u32, u32)> {
        None
    }
    /// Where the content takes pointer input, in content coordinates, when its
    /// root declares `pointer-events: none`: the bounding box of the nodes that
    /// still receive pointer input, empty when none do. `None` keeps the whole
    /// content rect interactive.
    fn pointer_input_rect(&self) -> Option<DamageRect> {
        None
    }
    /// Whether the surface root asked for the whole output (`height: 100%` on
    /// a top/bottom surface). Its zero height is then a deliberate span, not
    /// a missing measurement.
    fn fills_output(&self) -> bool {
        false
    }
    /// Return the last widget tree built by `paint`, for the debug layout inspector.
    fn last_widget_tree(&self) -> Option<&WidgetNode> {
        None
    }
    /// The last finalized frame, whose semantic projection is what assistive
    /// technology is shown. Borrowed, so asking every turn costs nothing.
    fn semantic_frame(&self) -> Option<&FrameSnapshot> {
        None
    }
    /// Apply an element action (`click`, `focus`, `blur`, `set_value`,
    /// `scroll_into_view`, `scroll_to`) to the node whose `_mesh_key` is
    /// `node_key`, through the same paths a script's `refs.<name>` action
    /// takes. `args` is the action's positional arguments as a JSON array.
    /// `None` when this component has no such node in its last tree.
    ///
    /// Two further actions are user edits rather than script writes, so they
    /// run the element's handlers: `commit_value` sets a slider's or an
    /// editable input's value, and `step` moves a slider by a number of steps.
    fn apply_element_action(
        &mut self,
        _node_key: &str,
        _action: &str,
        _args: serde_json::Value,
    ) -> Option<Result<Vec<CoreRequest>, ComponentError>> {
        None
    }
    /// Ids of the actions the module declares in `mesh.contributes.actions`.
    fn module_actions(&self) -> Vec<String> {
        Vec::new()
    }
    /// Run the handler of a declared module action with the arguments its
    /// manifest gives it. `None` when the module declares no such action.
    /// Script failures are recorded by the component and reported as
    /// [`ModuleActionOutcome::Failed`].
    fn invoke_module_action(
        &mut self,
        _action: &str,
    ) -> Option<Result<ModuleActionOutcome, ComponentError>> {
        None
    }
    /// Return a child-surface subtree normalized to child-local coordinates,
    /// for debug layout overlays on promoted popups. `content_offset` must be
    /// the same `(pad_left, pad_top)` passed to `paint_child_surface` for
    /// this child, or the debug boxes land at a constant offset from the
    /// real (padding-shifted) rendered content.
    fn child_surface_debug_tree(
        &self,
        _node_key: &str,
        _content_offset: (f32, f32),
    ) -> Option<WidgetNode> {
        None
    }
    /// Return child surfaces that should be auto-derived from the last painted
    /// tree. Authors still write normal inline UI; the shell uses these
    /// requests to realize escape-bounds nodes as compositor child surfaces.
    fn child_surface_requests(&self) -> Vec<ChildSurfaceRequest> {
        Vec::new()
    }
    /// Paint a keyed subtree into a child-surface buffer at local origin,
    /// offset by `content_offset` (the left/top padding reserved for
    /// shadow/filter overshoot; see `ChildSurfaceRequest::content_padding`).
    /// When `exiting` is set, the painted subtree gets the same
    /// `mesh-surface-exiting` class treatment top-level surfaces get while
    /// playing their hide transition, so a closing popover's CSS exit
    /// animation (opacity/transform) has pixels to animate before teardown.
    /// Returns `true` when the node existed and pixels were painted.
    fn paint_child_surface(
        &self,
        _node_key: &str,
        _canvas: &mut SurfaceCanvas,
        _scale: f32,
        _content_offset: (u32, u32),
        _exiting: bool,
    ) -> Result<bool, ComponentError> {
        Ok(false)
    }
    /// Duration in milliseconds to keep a closing child popover's surface
    /// alive so its own CSS exit transition can play, read from the popover
    /// subtree's own resolved style rather than the component root. Mirrors
    /// `hide_transition_ms` for the in-tree child-surface path.
    fn child_hide_transition_ms(&self, _node_key: &str) -> u64 {
        0
    }
    /// Whether the closing child popover at `node_key` still has an exit
    /// transition or animation running. Asked once its exiting styles have
    /// painted; `false` lets the shell unmap it before
    /// [`child_hide_transition_ms`](Self::child_hide_transition_ms) elapses.
    fn closing_child_animating(&self, _node_key: &str) -> bool {
        true
    }
    /// Tell the component which in-tree child popovers (by `_mesh_key`) are
    /// currently playing their exit transition. The component scopes
    /// `mesh-surface-exiting` to just these subtrees on its next tree build,
    /// so the popover's own CSS transition resolves and advances through the
    /// normal per-node transition engine instead of a one-shot style snap.
    fn set_closing_child_keys(&mut self, _keys: std::collections::HashSet<String>) {}
    /// The compositor dismissed the child surface for `node_key`. A component
    /// owning an `open` state for it should propose closing it.
    fn child_surface_dismissed(
        &mut self,
        _node_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// A primary press landed on a surface owned by another component. A
    /// component should treat it as a press outside every popover it shows:
    /// the compositor does not dismiss a popup for presses on surfaces of its
    /// own client, and keyboard focus has moved to the pressed surface.
    fn pointer_pressed_on_other_surface(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// Whether the component shows something an interaction elsewhere should
    /// dismiss, so the compositor must report presses outside the shell.
    /// Polled every shell turn; keep it a field read.
    fn awaits_outside_interaction(&self) -> bool {
        false
    }
    /// The user interacted outside every shell surface: a press landed
    /// elsewhere, or (`focus_left`) the keyboard moved to another client on a
    /// compositor that does not report such presses.
    fn interacted_outside_shell(
        &mut self,
        _focus_left: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        Ok(Vec::new())
    }
    /// Tell the component where the popup of the child popover `node_key` is.
    /// `None` when the popup is gone. Returns whether pixels already painted
    /// for the popup are wrong there, so they must not be presented.
    fn set_child_popup_placement(
        &mut self,
        _node_key: &str,
        _placement: Option<mesh_core_elements::PlacedPopup>,
    ) -> bool {
        false
    }
    /// Borrowed variant for hot reconciliation paths. Implementations can
    /// compare against their existing state before allocating an owned set.
    fn set_closing_child_keys_from_slice(&mut self, keys: &[&str]) {
        self.set_closing_child_keys(keys.iter().map(|key| (*key).to_owned()).collect());
    }
    /// Tell the component which newly opened child popovers should be painted
    /// in their authored entrance state. The shell maps the child from this
    /// paint, then clears the keys so normal CSS transitions animate it to its
    /// resting state instead of exposing the resting frame first.
    fn set_entering_child_keys(&mut self, _keys: std::collections::HashSet<String>) {}
    /// Borrowed variant for hot reconciliation paths. Implementations can
    /// compare against their existing state before allocating an owned set.
    fn set_entering_child_keys_from_slice(&mut self, keys: &[&str]) {
        self.set_entering_child_keys(keys.iter().map(|key| (*key).to_owned()).collect());
    }
    /// Logical pixels on each side of the surface root that its painted
    /// effects (the root's own `box-shadow`/`filter`, and for desktop layers
    /// its subtree below the content) need outside the content box.
    fn paint_overflow(&self) -> PaintOverflow {
        PaintOverflow::default()
    }

    /// Best-known logical content size for surface sizing: the measured content
    /// size once a paint has produced one, otherwise the manifest-declared
    /// width/height. Never returns a zero/`1x1` placeholder, so popup creation
    /// can size the surface correctly on first open before any paint exists.
    fn declared_or_measured_size(&self) -> (u32, u32) {
        (0, 0)
    }
    /// True for a content-measured surface that has not yet produced a measured
    /// size from a paint. The shell uses this to defer creating a promoted
    /// popover's `xdg_popup` by one render iteration — letting the loop's first
    /// real paint measure the content — so the popup is created at its true size
    /// instead of a declared placeholder that grows on the next open.
    fn needs_content_measure(&self) -> bool {
        false
    }
    /// Mark the surface config (size, anchor, margins, keyboard mode) as needing
    /// to be re-emitted on the next `render`.
    ///
    /// `render` refreshes the shell's surface record only while that config is
    /// dirty, which is what keeps a quiet component from re-deriving its
    /// placement every frame. The shell calls this when it takes a second render
    /// pass specifically to correct a configure — the paint in between has just
    /// produced the measurement the first pass lacked, and without this the
    /// corrective pass would recompute the configure from the same unmeasured
    /// dimensions and send them.
    fn invalidate_surface_config(&mut self) {}
    /// Bounds `(left, top, right, bottom)` of a node in this surface's last
    /// painted tree, in surface-local logical coordinates. Used to anchor a
    /// promoted popover to its real trigger rect so the compositor can center
    /// and constrain it without the component hardcoding its own width.
    fn node_bounds_by_key(&self, _key: &str) -> Option<(f32, f32, f32, f32)> {
        None
    }
    /// Override this surface's position for popover placement.
    fn apply_position(&mut self, _margin_top: i32, _margin_left: i32) {}
    /// The margin-left currently stored in the surface layout (set by the most
    /// recent `apply_position` call). Used to derive the `xdg_popup` anchor
    /// rect's x-offset at `ActivatePopover` time, before the next render frame
    /// updates the `SurfaceIntent` via `render_layout`.
    fn popover_margin_left(&self) -> i32 {
        0
    }
    /// Duration in milliseconds to keep a surface mapped while it exits.
    fn hide_transition_ms(&self) -> u64 {
        0
    }
    /// Bounds of the element the user last pressed or activated by key, in
    /// this surface's coordinates.
    fn activated_bounds(&self) -> Option<mesh_core_elements::LayoutRect> {
        None
    }
    /// An explicit transition key on the activated element, if any.
    fn activated_motion_key(&self) -> Option<&str> {
        None
    }
    fn set_trigger_motion_key(&mut self, _key: Option<&str>) {}
    /// The element that opened this surface, in this surface's coordinates.
    /// The surface grows out of it when shown and shrinks back into it when
    /// hidden. `None` leaves both to the authored styles.
    fn set_open_trigger(&mut self, _trigger: Option<mesh_core_elements::LayoutRect>) {}
    /// A child popover is about to open from `trigger`, given in the box the
    /// popover's authored placement puts it in.
    fn open_child_from_trigger(
        &mut self,
        _node_key: &str,
        _trigger: mesh_core_elements::LayoutRect,
    ) {
    }
    /// Mark whether the surface is currently playing its hide transition.
    fn set_surface_exiting(&mut self, _exiting: bool) {}
    /// Marks the surface as leaving because the shell switched profile; its
    /// exit styles also match `.mesh-profile-exiting`.
    fn set_profile_exiting(&mut self) {}
    /// Whether an exiting surface has painted its exit styles and has no
    /// transition or keyframe animation left to run. The shell may unmap it
    /// before [`hide_transition_ms`](Self::hide_transition_ms) elapses.
    fn exit_settled(&self) -> bool {
        false
    }
    fn allows_shrink_to_fit(&self) -> bool {
        false
    }
}

mod builtin_contracts;
pub use builtin_contracts::{
    AUTH_AGENT_INTERFACE, AUTH_AGENT_RESPOND_CAPABILITY, AUTOMATION_CONSENT_CAPABILITY,
    AUTOMATION_INTERFACE, PACKAGES_INTERFACE,
    PACKAGES_INTERFACE_VERSION, SESSION_LOCK_AUTHENTICATE_CAPABILITY, SESSION_LOCK_INTERFACE,
    builtin_interface_catalog,
};

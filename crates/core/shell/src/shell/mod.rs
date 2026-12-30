use mesh_core_capability::EffectiveCapabilities;
use mesh_core_config::{
    ModuleSettingsOverrides, SettingsNamespaceSchema, SettingsStore, ShellSettings,
    default_discovery_paths,
};
use mesh_core_debug::{
    BackendRuntimeEntry, DebugDiagnosticEntry, DebugOverlayState, DebugSnapshot, HealthEntry,
    InterfaceEntry, ModuleEntry, ProviderEntry,
};
use mesh_core_diagnostics::DiagnosticsCollector;
use mesh_core_locale::LocaleEngine;
use mesh_core_module::DependencyGraphError;
use mesh_core_module::lifecycle::{ModuleInstance, ModuleState};
use mesh_core_module::package::{
    InstalledModuleGraph, ModuleKind, PackageTransaction, ShellProfile,
};
#[cfg(test)]
use mesh_core_service::InterfaceProvider;
use mesh_core_service::{
    ResolvedServiceCatalogHandle, canonical_interface_name, canonical_interface_name_cow,
    canonical_interface_name_owned,
};
use mesh_core_theme::ThemeEngine;
use mesh_core_wayland::{BackgroundClipboard, ClipboardWriter, Layer, SurfaceIntent, WaylandClipboard};

use std::collections::{HashMap, VecDeque};
use std::env;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinHandle};

pub(super) fn record_localized_miss(
    diagnostics: &mut DiagnosticsCollector,
    resolution: &mesh_core_locale::LocalizedTextResolution,
    field_path: Option<&str>,
) -> bool {
    let Some(key) = resolution.key.as_deref() else {
        return false;
    };
    let issue_code = format!("i18n-missing:{}:{key}", resolution.owner_module_id);
    if !resolution.missing {
        return diagnostics.resolve_instance_issue(
            &resolution.owner_module_id,
            "i18n",
            &issue_code,
        );
    }
    let field = resolution
        .field_path
        .as_deref()
        .or(field_path)
        .unwrap_or("runtime");
    diagnostics.record_instance_issue_with_source(
        resolution.owner_module_id.clone(),
        "i18n",
        issue_code,
        mesh_core_diagnostics::DiagnosticCategory::I18n,
        mesh_core_diagnostics::IssueSeverity::Warning,
        format!(
            "missing localized text: module_id='{}' field_path='{field}' key='{key}' fallback='{}' source='{}' snapshot_revision={}",
            resolution.owner_module_id,
            resolution.fallback.as_deref().unwrap_or(""),
            resolution
                .source
                .as_ref()
                .map(|source| source.path.display().to_string())
                .unwrap_or_else(|| "missing".to_string()),
            resolution.snapshot_revision,
        ),
        resolution
            .source
            .as_ref()
            .map(|source| source.path.display().to_string()),
        None,
    )
}

pub(super) use mesh_core_frontend_runtime::locale::{
    locale_service_payload, resolve_manifest_text,
};

mod accessibility;
mod auth_agent;
mod capture;
mod automation;
mod backend;
use mesh_core_frontend_runtime::component;
#[cfg(test)]
mod component_integration;
mod core_provider;
mod diagnostics_service;
mod discovery;
mod file_watch;
pub mod harness;
mod idle_inhibit;
mod ipc;
mod module_config;
mod module_health;
mod observation;
mod output_placement;
mod package;
mod profile;
mod profile_summaries;
mod resource_explanation;
#[cfg(test)]
mod replay_hooks;
mod runtime;
mod runtime_compat;
mod service;
mod session_lock;
mod signals;
mod sounds;
mod surface_geometry;
mod surface_layout;
mod surface_trigger;
mod timeline;
mod types;

#[cfg(test)]
use backend::{BackendLaunchCandidate, backend_launch_candidates_from_graph};
use backend::{BackendRuntimeStatus, BackendRuntimeStatusEntry};
use core_provider::CoreServiceRegistry;
use ipc::spawn_ipc_server;
use mesh_core_backend::BackendServiceEvent;
use mesh_core_presentation::{
    PresentationEngine, WindowEvent, WindowKeyEvent, coalesce_input_events,
};
use mesh_core_render::{DebugOverlay, PixelBuffer};
use runtime::EffectScheduler;
use runtime::secret_input;
use sounds::STARTUP_SOUND_WINDOW;
use surface_layout::{
    PreparedThemeState, apply_font_family, default_surface_visibility, default_theme_state,
    prepare_theme_state_for_graph, selected_theme_mode,
};
use types::{
    BackendIdentity, CommandThrottleState, ComponentRuntime, DurableProfileWriteResult,
    EffectOrigin, IpcLockResponse, IpcLockResponseSender, IpcProfileSwitchResponse, LatestServiceState, PendingBoundServiceState,
    PendingServiceCommand, ProfileWriteOperation, ServiceCallRoute, ServiceCommandMsg,
    ServiceDeliveryIndex, SettingsWatchState, ShellCoreState, ShellMessage, SourcedRequest,
    SurfaceState, TargetRef, ThemeWatchState,
};

/// An owned duplicate of the shell wake descriptor. Workers keep this handle
/// in their own task/thread state instead of borrowing the shell's raw fd, so
/// a late wake can never target a closed or reused descriptor.
#[derive(Debug, Clone)]
pub(in crate::shell) struct WakeHandle {
    fd: Arc<OwnedFd>,
}

impl WakeHandle {
    pub(in crate::shell) fn from_fd(fd: &OwnedFd) -> std::io::Result<Self> {
        Ok(Self {
            fd: Arc::new(fd.try_clone()?),
        })
    }

    pub(in crate::shell) fn wake(&self) {
        let _ = rustix::io::write(self.fd.as_fd(), &1u64.to_ne_bytes());
    }

    #[cfg(test)]
    pub(in crate::shell) fn testing() -> Self {
        let fd = rustix::event::eventfd(0, rustix::event::EventfdFlags::NONBLOCK).unwrap();
        Self { fd: Arc::new(fd) }
    }
}
pub use automation::default_automation_socket_path;
pub use profile::{ActiveSnapshot, CandidatePreview, CandidatePreviewSurface};
pub use surface_layout::compose_theme_for_inspection;
pub use types::{
    ChildSurfaceDiagnostic, ComponentContext, ComponentError, ComponentInput, CoreEvent,
    CoreRequest, FrontendEffectRevision, FrontendFrame, FrontendFrameEffects, FrontendFrameError,
    FrontendFrameRevision, FrontendFrameRevisions, FrontendInvalidation, FrontendPaintMetadata,
    FrontendServiceSnapshot, KeyModifiers, PopoverSurfaceRelationship, PopoverTriggerReference,
    ServiceEvent, ServiceInterfaceEventSubscription, ServiceObservationSummary, ShellComponent,
    SurfaceExtent, SurfaceId, TabFocusTarget,
};

/// Ordered lifecycle phases for shutting down the shell. Quiescing is the
/// admission boundary: once entered, new external work is rejected while
/// already accepted component teardown is allowed to settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShellShutdownPhase {
    Running,
    Quiescing,
    StoppingComponents,
    StoppingProviders,
    DestroyingPresentation,
    StoppingWorkers,
    Flushing,
    Stopped,
}

impl ShellShutdownPhase {
    pub const fn accepts_external_work(self) -> bool {
        matches!(self, Self::Running)
    }

    pub const fn is_stopped(self) -> bool {
        matches!(self, Self::Stopped)
    }
}

use service::{service_capabilities, service_name_from_interface};

/// The durable revision that identifies one effective control-plane snapshot.
/// Shared settings and profile settings are separate files, so the revision
/// carries both counters instead of manufacturing a content hash that cannot
/// be checked against either persistence boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::shell) struct DurableControlPlaneRevision {
    pub(in crate::shell) shared: u64,
    pub(in crate::shell) profile: Option<u64>,
}

impl DurableControlPlaneRevision {
    pub(in crate::shell) fn new(shared: u64, profile: Option<u64>) -> Self {
        Self { shared, profile }
    }

    pub(in crate::shell) fn as_string(self) -> String {
        match self.profile {
            Some(profile) => format!("shared:{};profile:{profile}", self.shared),
            None => format!("shared:{}", self.shared),
        }
    }
}

/// Identifies which persisted composition policy owns shell activation.
///
/// The absence of `active-profile` is an intentional migration-era legacy
/// mode. It must not be represented by the same value as a malformed graph or
/// profile, because the latter must fail closed into recovery rather than
/// enabling an implicit set of frontends or backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::shell) enum ShellCompositionMode {
    LegacyNoProfile,
    ConfiguredProfile { id: String },
    Recovery { reason: String },
}

impl ShellCompositionMode {
    pub(in crate::shell) fn is_recovery(&self) -> bool {
        matches!(self, Self::Recovery { .. })
    }

    pub(in crate::shell) fn service_name(&self) -> &'static str {
        match self {
            Self::LegacyNoProfile => "legacy_no_profile",
            Self::ConfiguredProfile { .. } => "configured_profile",
            Self::Recovery { .. } => "recovery",
        }
    }

    pub(in crate::shell) fn recovery_reason(&self) -> Option<&str> {
        match self {
            Self::Recovery { reason } => Some(reason),
            Self::LegacyNoProfile | Self::ConfiguredProfile { .. } => None,
        }
    }
}

/// A popup may map a frame after its initiating press. Pointer credentials
/// live until shortly after release. Key credentials expire from the press,
/// so holding a key or receiving repeats cannot renew a grab.
#[derive(Debug, Clone)]
struct PendingPopupGrab {
    surface_id: String,
    identity: mesh_core_presentation::InputPressIdentity,
    held_button: Option<u32>,
    timestamp: std::time::Instant,
}

const POPUP_GRAB_CLICK_WINDOW: std::time::Duration = std::time::Duration::from_millis(500);

/// Translates the user's blur settings into the painter's quality knobs.
/// Values outside the painter's supported range are clamped rather than
/// rejected: a settings file asking for eight passes gets the most the painter
/// offers, not an unpainted blur.
fn blur_quality_from_settings(
    settings: &mesh_core_config::BlurSettings,
) -> mesh_core_render::BlurQuality {
    mesh_core_render::BlurQuality {
        passes: settings.passes.clamp(1, mesh_core_render::MAX_BLUR_PASSES),
        max_radius: settings.max_radius.max(0.0),
    }
}

impl Shell {
    /// Decodes the backdrop image `settings` selects on a worker, for
    /// [`Self::apply_backdrop`] to install when the switch commits.
    pub(in crate::shell) fn start_candidate_backdrop(&mut self, settings: &SettingsStore) {
        let image = mesh_core_config::resolve_shell_locale_settings(settings.shell())
            .render
            .backdrop
            .image
            .filter(|path| !path.is_empty());
        let unchanged = image == self.settings.render.backdrop.image;
        self.candidate_backdrop = None;
        let Some(path) = image.filter(|_| !unchanged) else {
            return;
        };
        let load_path = PathBuf::from(&path);
        self.candidate_backdrop = std::thread::Builder::new()
            .name("mesh-backdrop-load".into())
            .spawn(move || mesh_core_render::prepare_backdrop_image(Some(&load_path)))
            .inspect_err(|error| tracing::debug!("decoding the candidate backdrop later: {error}"))
            .ok()
            .map(|load| CandidateBackdrop { path, load });
    }

    /// Installs the backdrop image the committed settings select, using the
    /// candidate decode when it is for the same file.
    pub(in crate::shell) fn apply_backdrop(&mut self) {
        let backdrop = self.settings.render.backdrop.clone();
        if let Some(candidate) = self.candidate_backdrop.take()
            && backdrop.image.as_deref() == Some(candidate.path.as_str())
        {
            match candidate.load.join() {
                Ok(Ok(prepared)) => {
                    self.backdrop_ready = match mesh_core_render::install_backdrop_image(prepared) {
                        Ok(()) => true,
                        Err(error) => {
                            tracing::warn!("backdrop image could not be installed: {error}");
                            let _ = mesh_core_render::set_backdrop_image(None);
                            false
                        }
                    };
                    return;
                }
                Ok(Err(error)) => {
                    tracing::warn!(
                        "backdrop image could not be loaded, refraction disabled: {error}"
                    );
                    let _ = mesh_core_render::set_backdrop_image(None);
                    self.backdrop_ready = false;
                    return;
                }
                Err(_) => tracing::warn!("candidate backdrop decode panicked; decoding again"),
            }
        }
        self.backdrop_ready = apply_backdrop_settings(&backdrop);
    }

    pub(in crate::shell) fn finish_backdrop_load(&mut self) {
        if let Some(load) = self.backdrop_load.take() {
            self.backdrop_ready = load.join().unwrap_or_else(|_| {
                tracing::warn!("backdrop image load panicked; refraction disabled");
                let _ = mesh_core_render::set_backdrop_image(None);
                false
            });
        }
    }
}

pub(in crate::shell) struct CandidateBackdrop {
    path: String,
    load: std::thread::JoinHandle<Result<mesh_core_render::PreparedBackdropImage, String>>,
}

/// Load the image `backdrop-filter: refract()` samples. A missing or
/// unreadable file is reported and leaves refraction off rather than failing
/// the settings change.
fn apply_backdrop_settings(settings: &mesh_core_config::BackdropSettings) -> bool {
    let path = settings
        .image
        .as_deref()
        .filter(|path| !path.is_empty())
        .map(Path::new);
    if let Err(error) = mesh_core_render::set_backdrop_image(path) {
        tracing::warn!("backdrop image could not be loaded, refraction disabled: {error}");
        let _ = mesh_core_render::set_backdrop_image(None);
        return false;
    }
    path.is_some()
}

#[cfg(test)]
pub(crate) fn prepare_icon_pack_bindings(
    module_id: &str,
    module_dir: &Path,
    section: &mesh_core_module::manifest::IconPackSection,
) -> Result<mesh_core_icon::IconPackBindings, String> {
    let host_catalog = mesh_core_resources::discover_system_resources();
    prepare_icon_pack_bindings_with_catalog(
        module_id,
        module_dir,
        section,
        &host_catalog,
        None,
        &mesh_core_resources::ResourcePreparationToken::new(),
    )
}

#[cfg(test)]
pub(crate) fn prepare_icon_pack_bindings_with_cancellation(
    module_id: &str,
    module_dir: &Path,
    section: &mesh_core_module::manifest::IconPackSection,
    cancellation: &mesh_core_resources::ResourcePreparationToken,
) -> Result<mesh_core_icon::IconPackBindings, String> {
    let host_catalog = mesh_core_resources::discover_system_resources();
    prepare_icon_pack_bindings_with_catalog(
        module_id,
        module_dir,
        section,
        &host_catalog,
        None,
        cancellation,
    )
}

pub(crate) fn prepare_icon_pack_bindings_with_catalog(
    module_id: &str,
    module_dir: &Path,
    section: &mesh_core_module::manifest::IconPackSection,
    host_catalog: &mesh_core_resources::SystemResourceCatalog,
    previous: Option<&mesh_core_icon::IconRegistryHandle>,
    cancellation: &mesh_core_resources::ResourcePreparationToken,
) -> Result<mesh_core_icon::IconPackBindings, String> {
    if cancellation.is_cancelled() {
        return Err("resource preparation cancelled".into());
    }
    section.validate()?;
    let mut font_aliases = std::collections::HashMap::new();
    for req in &section.requires.fonts {
        if cancellation.is_cancelled() {
            return Err("resource preparation cancelled".into());
        }
        let (glyph_map_path, prepared_glyphs) = match req.glyph_map.as_deref() {
            Some(path) => {
                let (glyph_map_path, bytes) = read_module_resource_with_cancellation(
                    module_id,
                    module_dir,
                    path,
                    "glyph map",
                    mesh_core_icon::MAX_GLYPH_MAP_BYTES,
                    cancellation,
                )?;
                let glyphs =
                    mesh_core_icon::parse_glyph_map_bytes_with_cancellation(&bytes, cancellation)
                        .map_err(|error| {
                        format!(
                            "icon-pack '{}' font alias '{}' has an invalid glyph map '{}': {error}",
                            module_id, req.alias, path
                        )
                    })?;
                (Some(glyph_map_path), Some(std::sync::Arc::new(glyphs)))
            }
            None => (None, None),
        };

        // A mapping of the unchanged file the live registry already maps keeps
        // that handle, so renderer caches and resolved targets stay identical.
        let share_font = |bytes: mesh_core_resources::SharedBytes| {
            previous
                .and_then(|registry| {
                    let registry = registry.lock().ok()?;
                    let pack = registry.icon_pack(&section.id)?;
                    pack.font_aliases.get(&req.alias)?.prepared_font.clone()
                })
                .filter(|old| old.maps_same_file(&bytes))
                .unwrap_or(bytes)
        };
        let (font_path, bytes) = if let Some(path) = req.file.as_deref() {
            let handle = mesh_core_resources::ResourceAssetHandle::new(module_dir, path).map_err(
                |error| format!("module {module_id} declares unsafe font file '{path}': {error}"),
            )?;
            let bytes = handle
                .map_bounded_with_cancellation(
                    mesh_core_resources::DEFAULT_MAX_RESOURCE_BYTES,
                    cancellation,
                )
                .map_err(|error| {
                    format!("module {module_id} declares unreadable font file '{path}': {error}")
                })?;
            mesh_core_icon::validate_font_bytes(&bytes).map_err(|error| {
                format!(
                    "icon-pack '{}' font alias '{}' has an invalid font '{}': {error}",
                    module_id, req.alias, path
                )
            })?;
            (handle.candidate_path(), bytes)
        } else {
            let path = host_catalog
                .font_path_for_family(&req.family)
                .ok_or_else(|| {
                format!(
                    "icon-pack '{}' font alias '{}' requires installed font family '{}', but it was not found",
                    module_id, req.alias, req.family
                )
            })?;
            let bytes = map_host_resource(&path).map_err(|error| {
                format!(
                    "icon-pack '{}' font alias '{}' cannot read resolved font '{}': {error}",
                    module_id,
                    req.alias,
                    path.display()
                )
            })?;
            mesh_core_icon::validate_font_bytes(&bytes).map_err(|error| {
                format!(
                    "icon-pack '{}' font alias '{}' has an invalid resolved font '{}': {error}",
                    module_id,
                    req.alias,
                    path.display()
                )
            })?;
            (path, bytes)
        };
        if cancellation.is_cancelled() {
            return Err("resource preparation cancelled".into());
        }
        let font_fingerprint = bytes.file_fingerprint();
        let (resolved_font_path, prepared_font) = (Some(font_path), Some(share_font(bytes)));

        font_aliases.insert(
            req.alias.clone(),
            mesh_core_icon::FontAsset {
                family: req.family.clone(),
                glyph_map_path,
                resolved_font_path,
                prepared_font,
                font_fingerprint,
                prepared_glyphs,
            },
        );
    }

    let validate_mapping = |name: &str,
                            mapping: &mesh_core_module::manifest::IconMappingTarget|
     -> Result<(), String> {
        if cancellation.is_cancelled() {
            return Err("resource preparation cancelled".into());
        }
        let (alias, glyph_name) =
            mesh_core_icon::parse_target(&mapping.target).ok_or_else(|| {
                format!(
                    "icon-pack '{}' mapping '{}' has malformed target '{}'; expected pack/name",
                    module_id, name, mapping.target
                )
            })?;
        if let Some(font) = font_aliases.get(alias) {
            let glyphs = font.prepared_glyphs.as_ref().ok_or_else(|| {
                format!(
                    "icon-pack '{}' mapping '{}' references font alias '{}' without a glyph map",
                    module_id, name, alias
                )
            })?;
            if !glyphs.contains_key(glyph_name) {
                return Err(format!(
                    "icon-pack '{}' mapping '{}' references missing glyph '{}' in font alias '{}'",
                    module_id, name, glyph_name, alias
                ));
            }
        }
        Ok(())
    };
    for (name, mapping) in &section.mappings {
        validate_mapping(name, mapping)?;
    }
    for mappings in section.vocabularies.values() {
        for (name, mapping) in mappings {
            validate_mapping(name, mapping)?;
        }
    }
    let axes = mesh_core_icon::SupportedAxes {
        fill: section.axes.fill,
        weight: section.axes.weight,
        grade: section.axes.grade,
        optical_size: section.axes.optical_size,
    };
    let bindings = mesh_core_icon::IconPackBindings {
        pack_id: section.id.clone(),
        module_id: module_id.to_string(),
        mappings: section
            .mappings
            .iter()
            .map(|(name, mapping)| {
                (
                    name.clone(),
                    mesh_core_icon::IconMapping {
                        target: mapping.target.clone(),
                        multicolor: mapping.multicolor,
                    },
                )
            })
            .collect(),
        vocabularies: section
            .vocabularies
            .iter()
            .map(|(owner, mappings)| {
                (
                    owner.clone(),
                    mappings
                        .iter()
                        .map(|(name, mapping)| {
                            (
                                name.clone(),
                                mesh_core_icon::IconMapping {
                                    target: mapping.target.clone(),
                                    multicolor: mapping.multicolor,
                                },
                            )
                        })
                        .collect(),
                )
            })
            .collect(),
        axes,
        font_aliases,
    };
    if cancellation.is_cancelled() {
        return Err("resource preparation cancelled".into());
    }
    tracing::debug!(
        "prepared icon-pack '{}' (id={}, mappings={}, font_aliases={})",
        module_id,
        section.id,
        section.mappings.len(),
        section.requires.fonts.len()
    );
    Ok(bindings)
}

fn read_module_resource_with_cancellation(
    module_id: &str,
    module_dir: &Path,
    declared: &str,
    label: &str,
    max_bytes: usize,
    cancellation: &mesh_core_resources::ResourcePreparationToken,
) -> Result<(PathBuf, Vec<u8>), String> {
    let handle =
        mesh_core_resources::ResourceAssetHandle::new(module_dir, declared).map_err(|error| {
            format!("module {module_id} declares unsafe {label} '{declared}': {error}")
        })?;
    let bytes = handle
        .read_bounded_with_cancellation(max_bytes, cancellation)
        .map_err(|error| {
            format!("module {module_id} declares unreadable {label} '{declared}': {error}")
        })?;
    Ok((handle.candidate_path(), bytes))
}

fn map_host_resource(path: &Path) -> Result<mesh_core_resources::SharedBytes, String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    mesh_core_resources::SharedBytes::map_file(
        &file,
        mesh_core_resources::DEFAULT_MAX_RESOURCE_BYTES,
    )
    .map_err(|error| error.to_string())
}

/// Surface that lists every keybind; module `@mesh/keybind-help`.
const KEYBIND_HELP_SURFACE: &str = "@mesh/keybind-help";

/// The request a shell-owned key event maps to. `hints` is absent on purpose:
/// the focused component owns the hold/toggle state, so that key event
/// continues to it. `next_profile` is asked only for `switch_profile`.
fn shell_global_shortcut_request_with(
    keyboard: &mesh_core_config::KeyboardSettings,
    key: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    next_profile: impl FnOnce() -> Option<String>,
) -> Option<CoreRequest> {
    let action = mesh_core_config::keybinds::shell_action_for_key(
        &keyboard.shell_shortcuts,
        key,
        ctrl,
        shift,
        alt,
    )?;
    match action.id {
        "help" => Some(CoreRequest::ToggleSurface {
            surface_id: KEYBIND_HELP_SURFACE.into(),
        }),
        "switch_profile" => {
            next_profile().map(|profile_id| CoreRequest::SwitchProfile { profile_id })
        }
        "debug_overlay" => Some(CoreRequest::ToggleDebugOverlay),
        "debug_picker" => Some(CoreRequest::ToggleDebugElementPicker),
        _ => None,
    }
}

#[cfg(test)]
fn shell_global_shortcut_request(key: &str, ctrl: bool, shift: bool) -> Option<CoreRequest> {
    shell_global_shortcut_request_with(
        &mesh_core_config::KeyboardSettings::default(),
        key,
        ctrl,
        shift,
        false,
        || Some("next".into()),
    )
}

fn component_key_pressed_input(key: String, ctrl: bool, shift: bool, alt: bool) -> ComponentInput {
    ComponentInput::KeyPressed {
        key,
        modifiers: KeyModifiers { ctrl, shift, alt },
    }
}

fn component_key_released_input(key: String, modifiers: KeyModifiers) -> ComponentInput {
    ComponentInput::KeyReleased { key, modifiers }
}

fn update_modifiers_for_key_release(modifiers: &mut KeyModifiers, key: &str) {
    let normalized = key.to_ascii_lowercase();
    if normalized.contains("shift") {
        modifiers.shift = false;
    } else if normalized.contains("control") || normalized == "ctrl" {
        modifiers.ctrl = false;
    } else if normalized.contains("alt") {
        modifiers.alt = false;
    }
}

#[derive(Default)]
struct ThemeDetailDocuments {
    /// The document behind the `details` of the state subscribers hold. It
    /// answers that revision until the next publication, whatever facts moved
    /// since: a settings commit with no theme effect publishes no theme state.
    published: Option<mesh_core_theme::transport::PreparedDetails>,
    snapshot: Option<(
        runtime::ThemePayloadInputs,
        mesh_core_theme::transport::PreparedDetails,
    )>,
}

pub struct Shell {
    /// Core shell preferences, resolved from [`Self::settings_store`]. Kept
    /// alongside the store because most readers want only this.
    pub settings: ShellSettings,
    /// Every user decision in the shell, in one document. Shared with each
    /// component so they read the same snapshot the shell does.
    pub settings_store: Arc<SettingsStore>,
    /// Revision of the exact shared/profile settings snapshot currently
    /// visible to the shell and all mounted components.
    control_plane_revision: DurableControlPlaneRevision,
    pub theme: ThemeEngine,
    pub locale: LocaleEngine,
    pub diagnostics: DiagnosticsCollector,
    /// Atomically published graph-derived service catalog.
    pub interfaces: ResolvedServiceCatalogHandle,
    /// Host-backed service providers use the same identity and command seam
    /// as module-backed providers, even when their final action stays in the
    /// shell process.
    core_service_providers: CoreServiceRegistry,
    /// Present only in a component test harness: service calls to every
    /// interface the shell does not provide itself are answered here instead
    /// of by a backend provider.
    service_stand_ins: Option<harness::ServiceStandIns>,
    /// Immutable core-owned interface contracts and providers. Graph
    /// activation rebuilds its catalog from this baseline so a replacement
    /// cannot retain entries from an older graph generation.
    builtin_interface_catalog: mesh_core_service::ResolvedServiceCatalog,
    /// Effective grants for the current activation candidate. Runtime
    /// construction must consume this map rather than manifest declarations.
    effective_capabilities: Arc<HashMap<String, EffectiveCapabilities>>,
    /// Graph portion of the canonical authoring snapshot currently committed
    /// to runtime. Its revision remains available to runtime observers while
    /// the shell keeps its prepared runtime mirrors alongside it.
    installed_module_graph: Option<InstalledModuleGraph>,
    resource_snapshot: Arc<discovery::ResourceSnapshot>,
    resource_explanation: resource_explanation::ResourceExplanation,
    pub font_registry: mesh_core_resources::FontRegistry,
    font_renderer_revision: u64,
    resource_preparation: mesh_core_resources::ResourcePreparationCoordinator,
    composition_mode: ShellCompositionMode,
    active_profile_id: Option<String>,
    modules: HashMap<String, ModuleInstance>,
    frontend_catalog: mesh_core_frontend_runtime::catalog::FrontendCatalogHandle,
    module_dirs: Vec<PathBuf>,
    core: ShellCoreState,
    /// Last rendered snapshot sent through the authoritative theme interface.
    /// It is the baseline for deterministic revisioned token events.
    last_published_theme_snapshot: Option<Arc<mesh_core_theme::ThemeSnapshot>>,
    last_theme_change_details: Option<runtime::theme::ThemeChangeDetails>,
    theme_detail_documents: std::cell::RefCell<ThemeDetailDocuments>,
    components: Vec<ComponentRuntime>,
    /// The last render pass rendered a ready component but presented nothing.
    /// Ready render work then waits for the next deadline instead of keeping
    /// the loop at a zero wait; see `next_runtime_sleep`.
    render_stalled: bool,
    component_by_surface: HashMap<SurfaceId, usize>,
    service_delivery_index: ServiceDeliveryIndex,
    surfaces: HashMap<SurfaceId, SurfaceIntent>,
    clipboard: Box<dyn ClipboardWriter>,
    presentation_engine: PresentationEngine,
    ipc_server: Option<ipc::IpcServerHandle>,
    automation_server: Option<ipc::IpcServerHandle>,
    automation: automation::AutomationAuthority,
    file_watcher: Option<file_watch::FileWatcherHandle>,
    file_watcher_tx: Option<mpsc::UnboundedSender<ShellMessage>>,
    file_watch_set: file_watch::WatchSet,
    theme_watch: ThemeWatchState,
    settings_watch: SettingsWatchState,
    next_theme_reload_check: std::time::Instant,
    next_shell_settings_reload_check: std::time::Instant,
    next_frontend_reload_check: std::time::Instant,
    /// Next time the shell loop re-derives the hot-reload watch set. Sites
    /// that change its inputs reconcile immediately; the loop only needs a
    /// bounded catch-all.
    next_watch_reconcile: std::time::Instant,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    heap_reclaim_at: Option<std::time::Instant>,
    file_watcher_active: bool,
    debug: DebugOverlayState,
    /// Whether the last render kept surfaces on CPU canvases for the debug
    /// overlays; see `Shell::debug_overlays_need_cpu_canvas`.
    debug_cpu_canvas: bool,
    /// Generation of shell-owned state represented by debug telemetry. The
    /// publisher combines this with immutable subsystem revisions so a
    /// steady frame can reuse its serialized payload without walking the
    /// module/surface/diagnostic collections again.
    debug_snapshot_generation: u64,
    debug_snapshot_cache: Option<runtime::DebugSnapshotCache>,
    debug_overlay: DebugOverlay,
    active_key_modifiers: KeyModifiers,
    sticky_keys: runtime::StickyKeys,
    keyboard_focus_surface: Option<SurfaceId>,
    /// Accessibility publication; `None` when the presentation backend has
    /// no platform to publish to.
    accessibility: Option<accessibility::AccessibilityPublisher>,
    /// Surface that held the keyboard when the keybind help window opened; its
    /// bindings are listed first.
    keybind_help_context: Option<SurfaceId>,
    last_keybind_payload: Option<serde_json::Value>,
    /// The `(graph epoch, locale revision)` the latest `mesh.packages`
    /// snapshot was built from; its module details resolve labels and prop
    /// schemas against both.
    package_jobs: package::PackageJobs,
    packages_state_inputs: Option<(u64, u64, Option<u32>)>,
    profile_summaries: profile_summaries::ProfileSummaries,
    /// A service update was delivered since hidden surfaces last ran their
    /// effects.
    hidden_effects_pending: bool,
    installed_runtime: runtime_compat::InstalledRuntime,
    /// Set by a user's restart request; read after [`Shell::run`] returns.
    restart_requested: bool,
    /// The script each backend provider was last started with, by module id.
    /// A provider whose update is held for a newer runtime restarts from it.
    started_backend_sources: HashMap<String, String>,
    diagnostics_service: diagnostics_service::DiagnosticsServiceState,
    module_health: module_health::ModuleHealthAuthority,
    /// The surface each held key's press went to. Its repeats and release
    /// follow it there even if key routing moves while it is held.
    held_key_surfaces: HashMap<String, SurfaceId>,
    user_activation: Option<runtime::UserActivation>,
    /// Surfaces the user opened from another surface, mapped to that opener,
    /// which gets the keyboard back when they hide.
    surface_openers: HashMap<SurfaceId, SurfaceId>,
    /// Where each user-opened surface was opened from.
    surface_triggers: HashMap<SurfaceId, surface_trigger::SurfaceTrigger>,
    pending_wayland_events: VecDeque<WindowEvent>,
    /// Consumed when a popup is created; never reused for repositioning.
    pending_popup_grab: Option<PendingPopupGrab>,
    transfer_owned_keyboard_modes: HashMap<SurfaceId, mesh_core_wayland::KeyboardMode>,
    service_handlers: HashMap<String, mpsc::Sender<ServiceCommandMsg>>,
    backend_runtimes: HashMap<String, BackendRuntimeSlot>,
    idle_inhibitors: idle_inhibit::IdleInhibitors,
    backend_ingress: backend::ingress::BackendIngress,
    pending_backend_runtimes: HashMap<String, PendingBackendRuntime>,
    pending_profile_load: Option<profile::PendingProfileLoad>,
    pending_resource_preparation: Option<profile::PendingResourcePreparation>,
    pending_profile_switch: Option<profile::PendingProfileSwitch>,
    /// Providers started for the transition in flight, in either stage.
    profile_candidates: Option<profile::ProfileCandidateBackends>,
    /// The incoming profile's wallpaper, decoded while the switch prepares.
    candidate_backdrop: Option<CandidateBackdrop>,
    /// The latest switch requested while another transition or provider
    /// preparation was in flight; started once that settles.
    queued_profile_switch: Option<profile::QueuedProfileSwitch>,
    profile_handoff: Option<profile::ProfileHandoff>,
    /// Which outputs each root surface is placed on.
    output_placement: output_placement::OutputPlacementState,
    startup_timeline: Option<timeline::PhaseTimeline>,
    /// The graph loaded while resolving the startup profile, kept for the
    /// first discovery.
    startup_graph: Option<InstalledModuleGraph>,
    /// The startup wallpaper decode, joined before the first theme
    /// publication, paint or replacement of the backdrop.
    backdrop_load: Option<std::thread::JoinHandle<bool>>,
    /// The requested path can remain configured after a failed decode.
    backdrop_ready: bool,
    /// Diagnostic checks skipped at mount, waiting for the first frames.
    pending_mount_checks: Vec<Box<dyn FnOnce() + Send>>,
    switch_timeline: Option<timeline::PhaseTimeline>,
    interaction_trace: Option<timeline::InteractionTracer>,
    pending_graph_reconciliation: bool,
    /// The off-thread read of the on-disk graph a reconcile is waiting for.
    pending_graph_load: Option<profile::PendingGraphLoad>,
    /// Bumped whenever the committed graph changes, so a load that read the
    /// disk against an older commit is discarded rather than activated.
    graph_epoch: u64,
    graph_load_ticket: u64,
    /// The last candidate a reconcile tried to activate. Still differing from
    /// the committed graph means it was rejected.
    attempted_reconciliation: Option<profile::AttemptedReconciliation>,
    pending_profile_file_reconciliation: bool,
    composition_editor: profile::editor::Editor,
    active_profile_authoring: Option<(String, serde_json::Value)>,
    pending_control_plane_commit: Option<runtime::PendingControlPlaneCommit>,
    pending_profile_write: Option<runtime::PendingProfileWrite>,
    /// Durable writes waiting for the pending one, keyed by the setting they
    /// write; see `process_effects`.
    parked_durable_writes: Vec<(String, runtime::ScheduledEffect)>,
    /// `mesh.packages.switch_profile` calls waiting for their transaction's
    /// outcome: `(call id, requested profile, outcome)`.
    pending_profile_switch_calls: Vec<(
        u64,
        String,
        tokio::sync::oneshot::Receiver<types::IpcProfileSwitchResponse>,
    )>,
    /// Prepared activation surfaces remain isolated from the live presentation
    /// maps until their candidate becomes the active snapshot.
    candidate_preview: Option<Arc<profile::CandidatePreview>>,
    /// Monotonic identity of the last committed activation plan.
    activation_generation: u64,
    /// The immutable runtime snapshot swapped at activation commit.
    active_snapshot: Option<Arc<profile::ActiveSnapshot>>,
    /// Monotonic provider epochs prevent delayed output from an older runtime
    /// for the same provider id from crossing a replacement boundary.
    backend_provider_epochs: HashMap<String, u64>,
    effect_scheduler: EffectScheduler,
    backend_runtime_statuses: BackendRuntimeStatusMap,
    /// The latest provider generation that crossed an activation commit. A
    /// candidate may have an identity before commit, but it must not publish
    /// availability until it is recorded here.
    committed_provider_generations: HashMap<String, CommittedProviderGeneration>,
    backend_supervision: HashMap<String, backend::BackendSupervisionState>,
    backend_respawn: Option<backend::BackendRespawnContext>,
    retiring_backend_runtimes: Vec<BackendRuntimeTasks>,
    backend_restart_tasks: Vec<JoinHandle<()>>,
    shutdown_phase: ShellShutdownPhase,
    /// Shutdown broadcasts/unmounts are internal bounded work and remain
    /// admissible while external requests are rejected after quiescing.
    shutdown_effects_allowed: bool,
    shutdown_started: bool,
    shutdown_complete: bool,
    latest_service_state: HashMap<String, LatestServiceState>,
    /// Last committed provider health event, replayed when a consumer mounts
    /// after a graph/runtime transition.
    latest_service_health: HashMap<String, ServiceEvent>,
    /// Identity for the cached health event; kept separate from the public
    /// event payload so generation metadata does not leak into service state.
    latest_service_health_identities: HashMap<String, BackendIdentity>,
    /// Command-bound service state awaiting provider confirmation, keyed by
    /// (interface, state field). Replacing an entry makes the newer CallId the
    /// sole owner of rollback for that field.
    pending_bound_service_state: HashMap<(String, String), PendingBoundServiceState>,
    /// Historical owners let a newer failed write reveal an older still-live
    /// write, or skip over older writes that already failed.
    bound_service_state_transactions: HashMap<mesh_core_backend::CallId, PendingBoundServiceState>,
    command_throttle: HashMap<(String, String, String), CommandThrottleState>,
    pending_service_call_routes: HashMap<u64, ServiceCallRoute>,
    hover_bridge: Option<runtime::HoverBridge>,
    pending_popover_hides: HashMap<SurfaceId, std::time::Instant>,
    profiling: runtime::profiling::ProfilingRuntimeState,
    #[cfg(test)]
    replay: Option<replay_hooks::ReplayHarness>,
    wake_handle: Option<WakeHandle>,
    /// Core authority for `mesh.session-lock`.
    session_lock: session_lock::SessionLockAuthority,
    /// `(authority revision, backoff running)` last broadcast to components.
    session_lock_published: Option<(u64, bool)>,
    /// Core authority for `mesh.auth-agent`.
    auth_agent: auth_agent::AuthAgent,
    capture: capture::Capture,
    auth_agent_host: auth_agent::AuthAgentHost,
    /// Password lengths last written into protected surfaces' fields.
    secret_lengths_shown: HashMap<SurfaceId, usize>,
    /// `shell:lock` clients waiting for the compositor to confirm the lock.
    pending_lock_acks: Vec<IpcLockResponseSender>,
    /// Kept after every lifecycle guard so the shared wake handle is released
    /// only after workers have been stopped or joined, including `Drop`.
    eventfd_fd: Option<OwnedFd>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.package_jobs.cancel_all();
        self.unmount_components();
        self.backend_respawn = None;
        for task in self.backend_restart_tasks.drain(..) {
            task.abort();
        }
        self.service_handlers.clear();
        self.backend_runtimes.clear();
        self.pending_backend_runtimes.clear();
        self.candidate_preview = None;
        self.pending_profile_switch = None;
        self.profile_candidates = None;
        self.candidate_backdrop = None;
        if let Some(pending) = self.pending_control_plane_commit.take() {
            let _ = pending.worker.join();
        }
        if let Some(pending) = self.pending_profile_write.take() {
            let _ = pending.worker.join();
        }
        self.retiring_backend_runtimes.clear();
        self.ipc_server.take();
        self.file_watcher_tx = None;
        if let Some(file_watcher) = self.file_watcher.take() {
            file_watcher.stop_and_join();
        }
        self.wake_handle.take();
        self.eventfd_fd.take();
        self.shutdown_phase = ShellShutdownPhase::Stopped;
        self.shutdown_started = true;
        self.shutdown_complete = true;
    }
}

impl Shell {
    /// Return the last coherent runtime activation. The snapshot is swapped
    /// only after candidate resources, providers, components, and control
    /// plane state have crossed the activation commit boundary.
    pub fn active_snapshot(&self) -> Option<Arc<ActiveSnapshot>> {
        self.active_snapshot.clone()
    }

    /// Return the currently prepared activation candidate, if any. Candidate
    /// surfaces are always hidden and remain outside the live presentation
    /// maps until the candidate commits.
    pub fn candidate_preview(&self) -> Option<Arc<CandidatePreview>> {
        self.candidate_preview.clone()
    }

    pub fn shutdown_phase(&self) -> ShellShutdownPhase {
        self.shutdown_phase
    }

    pub(in crate::shell) fn invalidate_debug_snapshot_cache(&mut self) {
        self.debug_snapshot_generation = self.debug_snapshot_generation.saturating_add(1);
    }

    pub(in crate::shell) fn begin_shutdown(&mut self) -> bool {
        if !self.shutdown_phase.accepts_external_work() {
            return false;
        }
        self.shutdown_phase = ShellShutdownPhase::Quiescing;
        self.shutdown_started = true;
        self.core.shutting_down = true;
        tracing::info!(phase = ?self.shutdown_phase, "shell entered shutdown quiescing");
        true
    }

    pub(in crate::shell) fn advance_shutdown_phase(&mut self, phase: ShellShutdownPhase) {
        if self.shutdown_phase == phase || self.shutdown_phase.is_stopped() {
            return;
        }
        debug_assert!(phase > self.shutdown_phase);
        self.shutdown_phase = phase;
        tracing::debug!(phase = ?self.shutdown_phase, "shell shutdown phase advanced");
    }

    pub(in crate::shell) fn clear_candidate_preview(&mut self, generation: u64) {
        if self
            .candidate_preview
            .as_ref()
            .is_some_and(|preview| preview.generation() == generation)
        {
            self.candidate_preview = None;
        }
    }

    pub(in crate::shell) fn mark_candidate_backend_ready(&mut self, interface: &str) {
        let Some(preview) = self.candidate_preview.as_ref() else {
            return;
        };
        self.candidate_preview = Some(Arc::new(preview.with_backend_ready(interface)));
    }

    /// Return the live trigger-to-popup relationships retained by promoted
    /// popovers. The relationship is deliberately exposed at the shell
    /// boundary so focus, dismissal, accessibility, and debug integrations
    /// can observe the same identity after promotion instead of reconstructing
    /// it from compositor parentage.
    pub fn popover_surface_relationships(&self) -> Vec<PopoverSurfaceRelationship> {
        let mut relationships = self
            .components
            .iter()
            .flat_map(|runtime| {
                runtime
                    .targets()
                    .filter_map(|target| target.popover_relationship.clone())
            })
            .collect::<Vec<_>>();
        relationships.sort_by(|left, right| {
            left.popup_surface_id
                .cmp(&right.popup_surface_id)
                .then_with(|| left.trigger_surface_id.cmp(&right.trigger_surface_id))
                .then_with(|| left.popup_node_key.cmp(&right.popup_node_key))
        });
        relationships
    }
}

type BackendRuntimeStatusMap = HashMap<String, HashMap<String, BackendRuntimeStatusEntry>>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CommittedProviderGeneration {
    provider_id: String,
    identity: BackendIdentity,
    retired: bool,
}

#[derive(Debug, Clone)]
struct BackendRuntimeSlot {
    interface: String,
    provider_id: String,
    /// Identity carried by events from this particular runtime generation.
    /// Candidate generations use a private value until they are committed.
    event_provider_id: Arc<std::sync::RwLock<String>>,
    identity: Arc<RwLock<mesh_core_backend::BackendIdentity>>,
    generation: u64,
    command_tx: mpsc::Sender<ServiceCommandMsg>,
    settings_tx: tokio::sync::watch::Sender<serde_json::Value>,
    task: AbortHandle,
    tasks: Option<BackendRuntimeTasks>,
    observer: Option<observation::ServiceObserver>,
}

/// Retained handles for the service and event bridge tasks belonging to one
/// backend. Dropping a command sender requests the authored stop hook; these
/// handles keep the shell responsible for joining both tasks afterwards.
#[derive(Debug, Clone)]
struct BackendRuntimeTasks {
    storage: Option<mesh_core_backend::BackendStorage>,
    service: Arc<Mutex<Option<JoinHandle<()>>>>,
    bridge: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl BackendRuntimeTasks {
    fn new(service: JoinHandle<()>, bridge: JoinHandle<()>) -> Self {
        Self {
            storage: None,
            service: Arc::new(Mutex::new(Some(service))),
            bridge: Arc::new(Mutex::new(Some(bridge))),
        }
    }

    fn is_finished(&self) -> bool {
        self.service.lock().unwrap().as_ref().is_none_or(JoinHandle::is_finished)
            && self.bridge.lock().unwrap().as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn abort(&self) {
        if let Some(task) = self.service.lock().unwrap().as_ref() {
            task.abort();
        }
        if let Some(task) = self.bridge.lock().unwrap().as_ref() {
            task.abort();
        }
    }

    fn take_service(&self) -> Option<JoinHandle<()>> {
        self.service.lock().unwrap().take()
    }

    fn take_bridge(&self) -> Option<JoinHandle<()>> {
        self.bridge.lock().unwrap().take()
    }
}

impl Drop for BackendRuntimeTasks {
    fn drop(&mut self) {
        self.abort();
    }
}

#[derive(Debug, Clone)]
enum PendingBackendPurpose {
    Startup,
    ProviderSelection(PathBuf),
    SupervisedRestart,
}

#[derive(Debug, Clone)]
struct PendingBackendRuntime {
    slot: BackendRuntimeSlot,
    purpose: PendingBackendPurpose,
    staged_at: std::time::Instant,
    started: bool,
    initial_state: Option<serde_json::Value>,
}

/// Cap glibc at two malloc arenas. Work handed between the shell thread and
/// worker threads (graph reads, candidate profiles, rasterization) is freed
/// into whichever arena allocated it, and with one arena per thread that free
/// memory cannot serve the next allocation elsewhere: each profile round trip
/// kept about 15 MiB more resident while live allocations grew by about 1 MiB.
/// The mapping and trim thresholds are pinned because glibc otherwise raises
/// them to the largest mapped block it has freed, after which decoded images
/// and rasters of several megabytes come from the arenas and leave holes that
/// `malloc_trim` cannot return: two passes over every profile kept 35-54 MiB
/// more resident.
/// Call before the process starts threads; later threads share the capped
/// arenas.
pub fn configure_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only adjusts allocator tunables.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
}

const MAX_POOL_THREADS: usize = 8;

/// Size the shared worker pool. Graph loads and catalog compiles split into
/// hundreds of short jobs that allocate from the two arenas above; past eight
/// threads the pool spends its time waking and waiting for the arena locks. On
/// 24 threads that cost a quarter of the CPU time of a start and saved no wall
/// time. `RAYON_NUM_THREADS` still decides when it is set.
pub fn configure_worker_pool() {
    if std::env::var_os("RAYON_NUM_THREADS").is_some() {
        return;
    }
    let threads = std::thread::available_parallelism()
        .map_or(MAX_POOL_THREADS, |count| count.get().min(MAX_POOL_THREADS));
    if let Err(error) = rayon::ThreadPoolBuilder::new().num_threads(threads).build_global() {
        tracing::debug!("worker pool keeps its size: {error}");
    }
}

/// Keep EGL from loading vendors other than the one driving the
/// compositor's GPU (see `mesh_core_presentation::egl_vendor`). Does nothing
/// without the `gpu` feature or a reachable compositor.
///
/// # Safety
///
/// Mutates the process environment: call it before the process starts any
/// other thread.
pub unsafe fn restrict_egl_vendor() {
    #[cfg(feature = "gpu")]
    // SAFETY: forwarded from the caller.
    if let Some(vendor) =
        unsafe { mesh_core_presentation::egl_vendor::restrict_egl_vendor_to_compositor_device() }
    {
        tracing::info!(vendor = %vendor.display(), "restricted EGL to the compositor GPU's vendor");
    }
}

pub fn default_ipc_socket_path() -> PathBuf {
    if let Ok(path) = std::env::var("MESH_IPC_SOCKET") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }

    if let Some(runtime_dir) = non_empty_env_path(std::env::var_os("XDG_RUNTIME_DIR")) {
        return runtime_dir.join("mesh.sock");
    }

    fallback_ipc_socket_path()
}

fn fallback_ipc_socket_path() -> PathBuf {
    PathBuf::from("/tmp")
        .join(format!("mesh-{}", ipc::current_uid()))
        .join("mesh.sock")
}

fn non_empty_env_path(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ShellRunError {
    #[error("failed to initialize async runtime: {0}")]
    RuntimeInit(std::io::Error),

    #[error("eventfd creation failed: {0}")]
    EventfdCreate(String),

    #[error(transparent)]
    Component(#[from] ComponentError),

    #[error("failed to compile frontend module '{module_id}': {source}")]
    FrontendCompile {
        module_id: String,
        source: mesh_core_frontend::CompileFrontendError,
    },

    #[error(transparent)]
    DependencyGraph(#[from] DependencyGraphError),

    #[error(transparent)]
    CapabilityPolicy(#[from] mesh_core_capability::CapabilityPolicyError),

    #[error(transparent)]
    ModuleGraph(#[from] mesh_core_module::package::ModuleManifestError),

    #[error("locale catalog preparation failed: {0}")]
    LocaleCatalog(String),

    #[error("{message}")]
    FrontendComposition { message: String },

    #[error("missing shell surface: {0}")]
    MissingSurface(String),

    #[error(transparent)]
    Presentation(#[from] mesh_core_presentation::PresentationError),

    #[error("failed to initialize ipc socket at {path}: {source}")]
    IpcInit {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("package operation failed: {0}")]
    Package(String),

    #[error(transparent)]
    Theme(#[from] mesh_core_theme::ThemeError),

    #[error(
        "buffer allocation rejected for {requested_bytes} bytes (max {max_bytes}); surface '{surface_id}' at scale {scale:.2} would require {logical_w}x{logical_h} logical -> {physical_w}x{physical_h} physical"
    )]
    BufferAlloc {
        surface_id: String,
        logical_w: u32,
        logical_h: u32,
        physical_w: u32,
        physical_h: u32,
        scale: f32,
        requested_bytes: u64,
        max_bytes: u64,
    },
}

impl ShellRunError {
    /// Whether the error belongs to the one component being rendered, so the
    /// shell contains it there and keeps running: the component failed, or no
    /// buffer could be allocated for one of its surfaces.
    fn is_component_render_failure(&self) -> bool {
        matches!(
            self,
            Self::Component(_)
                | Self::BufferAlloc { .. }
                | Self::Presentation(mesh_core_presentation::PresentationError::BufferAlloc(_))
        )
    }
}

impl From<mesh_core_frontend_runtime::FrontendCatalogError> for ShellRunError {
    fn from(error: mesh_core_frontend_runtime::FrontendCatalogError) -> Self {
        match error {
            mesh_core_frontend_runtime::FrontendCatalogError::FrontendCompile {
                module_id,
                source,
            } => Self::FrontendCompile { module_id, source },
            mesh_core_frontend_runtime::FrontendCatalogError::FrontendComposition { message } => {
                Self::FrontendComposition { message }
            }
            error @ mesh_core_frontend_runtime::FrontendCatalogError::RuntimeHeld { .. } => {
                Self::FrontendComposition {
                    message: error.to_string(),
                }
            }
        }
    }
}

fn resolve_default_module_dirs() -> Vec<PathBuf> {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    default_discovery_paths(&workspace_root)
}

#[cfg(test)]
mod tests;

pub(super) mod editor;

use super::backend::{
    BackendLaunchCandidate, BackendRuntimeStatus,
    backend_launch_candidates_from_graph_with_capabilities,
};
use super::*;
use mesh_core_frontend_runtime::FrontendSurfaceComponent;
use mesh_core_frontend_runtime::catalog::{
    FrontendCatalog, FrontendCatalogHandle, FrontendCatalogState,
};
use mesh_core_module::package::{
    ComponentPlacement, InstalledModuleGraph, NodeSlotOverride, PackageTransaction, ProfilePaths,
    ProfileRootInstance, ShellProfile, load_authoring_snapshot_for_profile,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};

pub(super) struct PreparedProfileFrontend {
    component: FrontendSurfaceComponent,
    requests: VecDeque<SourcedRequest>,
    diagnostics: mesh_core_diagnostics::Diagnostics,
}

#[cfg(test)]
mod tests {
    use super::super::discovery::effective_profile_settings;
    use super::{CandidatePreview, CandidatePreviewSurface, Shell, update_module_prop_override};
    use mesh_core_config::SettingsStore;
    use mesh_core_module::package::ShellProfile;
    use std::sync::Arc;

    #[test]
    fn the_next_profile_wraps_and_skips_the_active_one() {
        let ids = ["a", "b", "c"].map(String::from);
        assert_eq!(super::next_in_cycle(&ids, Some("a")).as_deref(), Some("b"));
        assert_eq!(super::next_in_cycle(&ids, Some("c")).as_deref(), Some("a"));
        assert_eq!(super::next_in_cycle(&ids, None).as_deref(), Some("a"));
        assert_eq!(super::next_in_cycle(&ids, Some("gone")).as_deref(), Some("a"));
        assert_eq!(super::next_in_cycle(&ids[..1], Some("a")), None);
        assert_eq!(super::next_in_cycle(&[], None), None);
    }

    #[test]
    fn package_recovery_restores_the_published_theme_change_document() {
        let mut shell = Shell::new();
        shell.sync_theme_service_state().unwrap();
        shell.theme.update_active(|theme| {
            theme.set_token(
                "test.restore",
                mesh_core_theme::TokenValue::Number(1.0),
                mesh_core_theme::ThemeProvenance::UserOverride,
            );
        });
        shell.sync_theme_service_state().unwrap();
        let committed = shell.last_theme_change_details.clone().unwrap();
        let committed_details = committed.descriptor();
        let rollback = super::PackageRuntimeRollback::capture(&shell);
        shell.theme.update_active(|theme| {
            theme.set_token(
                "test.restore",
                mesh_core_theme::TokenValue::Number(2.0),
                mesh_core_theme::ThemeProvenance::UserOverride,
            );
        });
        shell.sync_theme_service_state().unwrap();
        let candidate_details = shell.last_theme_change_details.as_ref().unwrap().descriptor();
        assert_eq!(
            shell
                .read_theme_details(&serde_json::json!({"revision":candidate_details["revision"]}))
                ["ok"],
            true
        );
        rollback.restore(&mut shell);
        assert_eq!(shell.last_theme_change_details.as_ref().unwrap().descriptor(), committed_details);
        assert_eq!(
            shell
                .read_theme_details(&serde_json::json!({"revision":committed_details["revision"]}))
                ["ok"],
            true
        );
        assert_eq!(
            shell
                .read_theme_details(&serde_json::json!({"revision":candidate_details["revision"]}))
                ["error"],
            "stale_revision"
        );
        assert_eq!(
            shell.theme.active().token("test.restore"),
            Some(&mesh_core_theme::TokenValue::Number(1.0))
        );
    }

    #[test]
    fn profile_preferences_layer_over_shared_settings_without_mutating_them() {
        let shared = SettingsStore::from_value(
            "/tmp/shared-settings.json",
            serde_json::json!({
                "shell": { "theme": { "active": "mesh-default-light" } },
                "@test/panel": { "props": { "global": { "density": "comfortable" } } }
            }),
        )
        .unwrap();
        let profile = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "roots": {},
                "settings": {
                    "shell": { "theme": { "active": "mesh-default-dark" } },
                    "@test/panel": { "props": { "global": { "density": "compact" } } }
                }
            }"#,
        )
        .unwrap();

        let effective = effective_profile_settings(shared.clone(), Some(&profile)).unwrap();
        assert_eq!(effective.shell().theme.active, "mesh-default-dark");
        assert_eq!(
            effective.namespace("@test/panel")["props"]["global"]["density"],
            "compact"
        );
        assert_eq!(shared.shell().theme.active, "mesh-default-light");
    }

    #[test]
    fn failed_profile_recovery_restores_only_the_candidate_active_pointer() {
        let directory = tempfile::tempdir().unwrap();
        let graph_path = directory.path().join("module.json");
        std::fs::write(&graph_path, "{}").unwrap();
        let paths = mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path).unwrap();
        paths
            .save("old", &ShellProfile::new())
            .expect("save old profile");
        paths
            .save("new", &ShellProfile::new())
            .expect("save new profile");
        paths.set_active("new").unwrap();

        Shell::restore_active_profile_if_current(&paths, "new", Some("old")).unwrap();
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("old"));

        paths.set_active("old").unwrap();
        let error = Shell::restore_active_profile_if_current(&paths, "new", None).unwrap_err();
        assert!(error.contains("changed to 'old'"));
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("old"));
    }

    #[test]
    fn module_prop_updates_preserve_siblings_and_reset_sparsely() {
        let mut namespace = serde_json::json!({
            "surface": { "anchor": "top" },
            "props": { "global": { "density": "compact" } }
        });

        update_module_prop_override(
            &mut namespace,
            None,
            "blur_enabled",
            Some(serde_json::json!(false)),
        );
        assert_eq!(
            namespace["props"]["global"],
            serde_json::json!({ "density": "compact", "blur_enabled": false })
        );

        update_module_prop_override(&mut namespace, None, "blur_enabled", None);
        update_module_prop_override(&mut namespace, None, "density", None);
        assert!(namespace.get("props").is_none());
        assert_eq!(namespace["surface"]["anchor"], serde_json::json!("top"));
    }

    #[test]
    fn instance_prop_updates_preserve_global_values_and_prune_empty_scopes() {
        let mut namespace = serde_json::json!({
            "props": { "global": { "density": "compact" } }
        });
        update_module_prop_override(
            &mut namespace,
            Some("@test/panel#bottom"),
            "density",
            Some(serde_json::json!("comfortable")),
        );
        assert_eq!(
            namespace["props"]["instances"]["@test/panel#bottom"]["density"],
            "comfortable"
        );

        update_module_prop_override(&mut namespace, Some("@test/panel#bottom"), "density", None);
        assert!(namespace["props"].get("instances").is_none());
        assert_eq!(namespace["props"]["global"]["density"], "compact");
    }

    #[test]
    fn instance_surface_override_is_scoped_to_the_profile_root_key() {
        let shared = SettingsStore::from_value(
            "/tmp/shared-settings.json",
            serde_json::json!({ "@test/panel": { "surface": { "anchor": "top" } } }),
        )
        .unwrap();
        let profile = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "roots": {
                    "@test/panel#bottom": {
                        "module": "@test/panel",
                        "surface": { "anchor": "bottom" }
                    }
                }
            }"#,
        )
        .unwrap();

        let effective = effective_profile_settings(shared, Some(&profile)).unwrap();
        assert_eq!(
            effective.namespace("@test/panel#bottom")["surface"]["anchor"],
            "bottom"
        );
        assert_eq!(
            effective.namespace("@test/panel#other")["surface"]["anchor"],
            "top"
        );
    }

    #[test]
    fn candidate_preview_keeps_surfaces_hidden_until_all_backends_are_ready() {
        let preview = CandidatePreview {
            generation: 7,
            profile_id: "work".into(),
            surfaces: Arc::new(vec![CandidatePreviewSurface {
                surface_id: "@test/panel".into(),
                component_id: "@test/panel".into(),
                hidden: true,
            }]),
            required_backends: Arc::new(vec!["mesh.audio".into(), "mesh.network".into()]),
            ready_backends: Arc::new(Vec::new()),
            diagnostics: Arc::new(Vec::new()),
        };

        assert!(!preview.ready());
        assert!(
            preview
                .surfaces()
                .iter()
                .all(CandidatePreviewSurface::hidden)
        );
        let preview = preview.with_backend_ready("mesh.audio");
        assert!(!preview.ready());
        let preview = preview.with_backend_ready("mesh.network");
        assert!(preview.ready());
    }
}

/// The complete, immutable input to one live activation.
///
/// Runtime objects are deliberately not part of this value: they are
/// prepared against these snapshots and become visible only when the plan is
/// committed. Keeping the plan behind an `Arc` prevents the readiness path
/// from mutating the candidate that the commit path will publish.
pub(super) struct ActivationPlan {
    pub(super) generation: u64,
    pub(super) profile_id: String,
    pub(super) profile_revision: Option<u64>,
    pub(super) graph: InstalledModuleGraph,
    pub(super) interface_catalog: Arc<mesh_core_service::ResolvedServiceCatalog>,
    pub(super) locale: LocaleEngine,
    pub(super) settings: Arc<SettingsStore>,
    pub(super) resources: super::discovery::PreparedResourceSnapshot,
    pub(super) prepared_theme: Option<PreparedThemeState>,
    pub(super) catalog: FrontendCatalog,
    pub(super) effective_capabilities: Arc<HashMap<String, EffectiveCapabilities>>,
    pub(super) capability_failures: Vec<String>,
    pub(super) desired_surfaces: HashSet<String>,
    pub(super) root_modules: HashMap<String, String>,
    pub(super) desired_providers: HashMap<String, String>,
}

/// A frontend surface prepared for an activation candidate. Candidate
/// components are mounted and can be inspected by the coordinator, but are
/// deliberately not registered in the live component/presentation maps until
/// the candidate commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePreviewSurface {
    surface_id: String,
    component_id: String,
    hidden: bool,
}

impl CandidatePreviewSurface {
    pub fn surface_id(&self) -> &str {
        &self.surface_id
    }

    pub fn component_id(&self) -> &str {
        &self.component_id
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }
}

/// Read-only health/identity view of the prepared activation. It represents
/// shell-side hidden surfaces: no candidate surface is mapped or exposed to
/// the compositor before the active snapshot swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePreview {
    generation: u64,
    profile_id: String,
    surfaces: Arc<Vec<CandidatePreviewSurface>>,
    required_backends: Arc<Vec<String>>,
    ready_backends: Arc<Vec<String>>,
    diagnostics: Arc<Vec<String>>,
}

impl CandidatePreview {
    fn from_plan(plan: &ActivationPlan, required_backends: Vec<String>) -> Self {
        let mut surfaces = plan
            .root_modules
            .iter()
            .map(|(surface_id, component_id)| CandidatePreviewSurface {
                surface_id: surface_id.clone(),
                component_id: component_id.clone(),
                hidden: true,
            })
            .collect::<Vec<_>>();
        surfaces.sort_by(|left, right| left.surface_id.cmp(&right.surface_id));
        Self {
            generation: plan.generation,
            profile_id: plan.profile_id.clone(),
            surfaces: Arc::new(surfaces),
            required_backends: Arc::new(required_backends),
            ready_backends: Arc::new(Vec::new()),
            diagnostics: Arc::new(Vec::new()),
        }
    }

    pub(super) fn with_backend_ready(&self, interface: &str) -> Self {
        if self.ready_backends.iter().any(|ready| ready == interface) {
            return self.clone();
        }
        let mut ready_backends = (*self.ready_backends).clone();
        ready_backends.push(interface.to_string());
        Self {
            ready_backends: Arc::new(ready_backends),
            ..self.clone()
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }

    pub fn surfaces(&self) -> &[CandidatePreviewSurface] {
        self.surfaces.as_slice()
    }

    pub fn required_backends(&self) -> &[String] {
        self.required_backends.as_slice()
    }

    pub fn ready_backends(&self) -> &[String] {
        self.ready_backends.as_slice()
    }

    pub fn diagnostics(&self) -> &[String] {
        self.diagnostics.as_slice()
    }

    pub fn ready(&self) -> bool {
        self.required_backends
            .iter()
            .all(|interface| self.ready_backends.iter().any(|ready| ready == interface))
    }
}

/// Immutable runtime identity for a committed activation. All generation
/// owned mirrors are retained together so consumers cannot combine a graph
/// from one activation with providers, settings, or presentation metadata from
/// another.
pub struct ActiveSnapshot {
    generation: u64,
    profile_id: Option<String>,
    profile_revision: Option<u64>,
    plan: Arc<ActivationPlan>,
    initial_states: Arc<HashMap<String, serde_json::Value>>,
    settings: Arc<SettingsStore>,
    roots: Arc<HashMap<String, String>>,
    providers: Arc<HashMap<String, mesh_core_backend::BackendIdentity>>,
    frontend_catalog_revision: u64,
    settings_revision: u64,
    theme_revision: u64,
    locale_revision: u64,
    resource_generation: u64,
    watch_generation: u64,
    presentation_generations: Arc<HashMap<String, u64>>,
}

impl ActiveSnapshot {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn profile_id(&self) -> Option<&str> {
        self.profile_id.as_deref()
    }

    pub fn profile_revision(&self) -> Option<u64> {
        self.profile_revision
    }

    pub fn roots(&self) -> &HashMap<String, String> {
        &self.roots
    }

    pub fn graph(&self) -> &InstalledModuleGraph {
        &self.plan.graph
    }

    pub fn interface_catalog(&self) -> Arc<mesh_core_service::ResolvedServiceCatalog> {
        self.plan.interface_catalog.clone()
    }

    pub fn settings(&self) -> &SettingsStore {
        &self.settings
    }

    /// Capability grants resolved for this activation, keyed by module id.
    pub fn effective_capabilities(&self) -> &HashMap<String, EffectiveCapabilities> {
        &self.plan.effective_capabilities
    }

    pub fn providers(&self) -> &HashMap<String, mesh_core_backend::BackendIdentity> {
        &self.providers
    }

    pub fn initial_state(&self, interface: &str) -> Option<&serde_json::Value> {
        self.initial_states.get(interface)
    }

    pub fn frontend_catalog_revision(&self) -> u64 {
        self.frontend_catalog_revision
    }

    pub fn settings_revision(&self) -> u64 {
        self.settings_revision
    }

    pub fn theme_revision(&self) -> u64 {
        self.theme_revision
    }

    pub fn locale_revision(&self) -> u64 {
        self.locale_revision
    }

    pub fn resource_generation(&self) -> u64 {
        self.resource_generation
    }

    pub fn watch_generation(&self) -> u64 {
        self.watch_generation
    }

    pub fn presentation_generation(&self, surface_id: &str) -> Option<u64> {
        self.presentation_generations.get(surface_id).copied()
    }
}

/// The previous profile's surfaces after a switch commits. They stay on screen
/// until the new profile's visible surfaces have submitted a frame, then hide through
/// their exit styles and retire, so the desktop never shows a gap between the
/// two shells.
pub(super) struct ProfileHandoff {
    retiring: Vec<String>,
    incoming: HashSet<String>,
    /// A prewarmed or unconfigured surface may have painted without sending
    /// any pixels to the compositor. Count only real, visible submissions.
    submitted: HashSet<String>,
    /// Hide the old surfaces now even if a new one has not submitted.
    hide_by: std::time::Instant,
    /// Set once hidden: retire whatever is still closing by then.
    retire_by: Option<std::time::Instant>,
}

impl ProfileHandoff {
    #[cfg(test)]
    pub(super) fn retiring_only(surface_id: &str) -> Self {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        Self {
            retiring: vec![surface_id.into()],
            incoming: HashSet::new(),
            submitted: HashSet::new(),
            hide_by: deadline,
            retire_by: Some(deadline),
        }
    }

    /// The outgoing surfaces still leaving.
    pub(super) fn retiring(&self) -> &[String] {
        &self.retiring
    }

    /// Whether the outgoing surfaces still wait for the incoming ones to paint.
    pub(super) fn awaiting_incoming_paint(&self) -> bool {
        self.retire_by.is_none()
    }
}

/// Keeps the modules the incoming icon registry no longer binds resolving
/// against the outgoing one while their surfaces hand off.
fn pin_outgoing_icon_modules(
    outgoing: &mesh_core_icon::IconRegistryHandle,
    incoming: &mesh_core_icon::IconRegistryHandle,
) {
    if Arc::ptr_eq(outgoing, incoming) {
        return;
    }
    let incoming = incoming.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let modules = outgoing
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .frontend_module_ids()
        .filter(|module| incoming.frontend_bindings(module).is_none())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    drop(incoming);
    mesh_core_icon::pin_module_registries(modules, outgoing.clone());
}

/// The longest a prepared switch waits for its candidate providers once they
/// have started. A provider still starting then is adopted as it is: its
/// surfaces show the contract defaults until its first snapshot, and a later
/// failure goes through ordinary supervised recovery.
pub(in crate::shell) const CANDIDATE_READY_WAIT: std::time::Duration =
    std::time::Duration::from_millis(250);

/// Candidate-side state computed when a switch is requested, before its
/// resources are prepared, so its providers start in parallel with that work.
pub(super) struct CandidateLaunch {
    interface_catalog: Arc<mesh_core_service::ResolvedServiceCatalog>,
    effective_capabilities: Arc<HashMap<String, EffectiveCapabilities>>,
    capability_failures: Vec<(String, mesh_core_capability::CapabilityPolicyError)>,
    candidates: Vec<BackendLaunchCandidate>,
    /// Interfaces whose provider starts fresh for this candidate.
    required_backends: Vec<String>,
    /// Font registry tokens are applied once resources are prepared.
    prepared_theme: PreparedThemeState,
}

/// Providers started for the profile transition in flight. They belong to
/// whichever stage is pending and are retired when it aborts.
pub(super) struct ProfileCandidateBackends {
    pub(in crate::shell) slots: HashMap<String, BackendRuntimeSlot>,
    waiting: HashSet<String>,
    started: HashSet<String>,
    initial_states: HashMap<String, serde_json::Value>,
    started_at: std::time::Instant,
    /// The services of the profile being switched to.
    interface_catalog: Arc<mesh_core_service::ResolvedServiceCatalog>,
}

/// Event id prefix a profile candidate's bridge sends under until it commits.
pub(in crate::shell) const PROFILE_CANDIDATE_EVENT_PREFIX: &str = "@mesh/profile-candidate/";

/// How long the old profile waits for the new one's first frames.
const HANDOFF_PAINT_WAIT: std::time::Duration = std::time::Duration::from_millis(800);
/// The fade the platform stylesheet gives a retiring surface, plus a frame.
const HANDOFF_FADE: std::time::Duration = std::time::Duration::from_millis(300);
/// The longest an exit animation may hold a retiring surface.
const HANDOFF_EXIT_WAIT: std::time::Duration = std::time::Duration::from_millis(1200);

pub(super) struct PendingProfileSwitch {
    plan: Arc<ActivationPlan>,
    prepared_frontends: Vec<PreparedProfileFrontend>,
    /// Service snapshots the prepared frontends were seeded with. Kept
    /// providers keep publishing while candidates start, and those updates are
    /// delivered only to mounted components.
    seeded_services: HashMap<String, super::runtime::SeededServiceState>,
    persist_active_profile: bool,
    initial_active_profile: Option<String>,
    pointer: PointerWrite,
    profile_authoring: Option<serde_json::Value>,
    rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
    /// A package mutation stays journaled until this prepared runtime is
    /// committed. Dropping it before that point restores the package state.
    pub(in crate::shell) package_transaction: Option<PackageTransaction>,
    pub(in crate::shell) package_rollback: Option<PackageRuntimeRollback>,
    profile_switch_ack: Option<super::types::IpcProfileSwitchResponseSender>,
}

/// Progress of the durable active-profile pointer that precedes a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PointerWrite {
    Unsaved,
    /// A worker is writing it; see `Shell::profile_pointer_write_pending`.
    Writing,
    Saved,
}

/// The pointer as it was before a switch wrote it. Set on a write in flight
/// whose switch was aborted, so the pointer returns to the running profile.
pub(in crate::shell) struct PointerRestore {
    paths: ProfilePaths,
    candidate: String,
    previous: Option<String>,
}

impl PointerRestore {
    pub(in crate::shell) fn restore(self) {
        if let Err(error) = Shell::restore_active_profile_if_current(
            &self.paths,
            &self.candidate,
            self.previous.as_deref(),
        ) {
            tracing::error!(
                "failed to restore the active-profile pointer after an aborted switch: {error}"
            );
        }
    }
}

const REJECTED_RECONCILIATION_DELAY: std::time::Duration = std::time::Duration::from_secs(10);
const REJECTED_RECONCILIATION_MAX_DELAY: std::time::Duration =
    std::time::Duration::from_secs(600);

/// See [`Shell::reconciliation_was_just_rejected`].
#[derive(Debug)]
pub(super) struct AttemptedReconciliation {
    identity: u64,
    delay: std::time::Duration,
    retry_at: std::time::Instant,
    /// A reconcile was held back meanwhile. Nothing else would repeat it.
    held: bool,
}

#[cfg(test)]
impl AttemptedReconciliation {
    pub(super) fn expire_for_test(&mut self) {
        self.retry_at = std::time::Instant::now();
    }
}

/// A graph read in flight on a worker. `rerun` records a reconcile request
/// that arrived meanwhile; the finished read is then discarded and redone.
pub(super) struct PendingGraphLoad {
    pub(super) ticket: u64,
    pub(super) epoch: u64,
    pub(super) force: bool,
    pub(super) rerun: bool,
}

/// What a requested profile activation carries until its candidate commits.
struct ActivationRequest {
    profile_id: String,
    initial_active_profile: Option<String>,
    profile_authoring: Option<serde_json::Value>,
    rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
    package_transaction: Option<PackageTransaction>,
    package_rollback: Option<PackageRuntimeRollback>,
    ack: Option<super::types::IpcProfileSwitchResponseSender>,
}

impl ActivationRequest {
    /// Undo what was staged for this activation and answer its caller.
    fn reject(mut self, shell: &mut Shell, message: String) -> VecDeque<SourcedRequest> {
        self.roll_back(shell);
        shell.reject_profile_switch_with_ack(&self.profile_id, message, self.ack.take());
        VecDeque::new()
    }

    fn roll_back(&mut self, shell: &mut Shell) {
        abort_package_transaction(
            self.package_transaction.take(),
            self.package_rollback.take(),
            shell,
        );
        restore_module_config_if_present(self.rollback.take());
    }
}

/// A profile candidate being read on a worker. `epoch` and `revision` are the
/// graph and settings it is read against; a read that raced either is redone.
pub(super) struct PendingProfileLoad {
    ticket: u64,
    epoch: u64,
    revision: DurableControlPlaneRevision,
    /// The authored profile, kept to repeat the read.
    profile: ShellProfile,
    request: ActivationRequest,
}

/// Everything [`Self::load`] reads, detached from the shell so it can run on
/// a worker.
struct ProfileCandidateInputs {
    graph_path: PathBuf,
    settings_path: PathBuf,
    profile: ShellProfile,
    committed: Option<InstalledModuleGraph>,
    locale: LocaleEngine,
}

/// A candidate graph with the settings, locale and theme it resolves to.
#[derive(Debug)]
pub(super) struct LoadedProfileCandidate {
    profile: ShellProfile,
    graph: InstalledModuleGraph,
    settings: Arc<SettingsStore>,
    locale: LocaleEngine,
    prepared_theme: PreparedThemeState,
}

impl ProfileCandidateInputs {
    fn load(self) -> Result<LoadedProfileCandidate, String> {
        let graph = load_profile_graph(&self.graph_path, &self.profile, self.committed.as_ref())
            .map_err(|error| error.to_string())?;
        let profile = super::discovery::resolve_profile(&self.profile, &graph)
            .map_err(|error| error.to_string())?;
        let shared =
            SettingsStore::load_from(&self.settings_path).map_err(|error| error.to_string())?;
        let mut settings = super::discovery::effective_profile_settings(shared, Some(&profile))
            .map_err(|error| error.to_string())?;
        super::discovery::register_graph_settings_schemas(&mut settings, &graph)
            .map_err(|error| error.to_string())?;
        let locale =
            super::discovery::prepare_locale_for_settings(&self.locale, settings.shell(), &graph)
                .map_err(|error| error.to_string())?;
        let prepared_theme = prepare_candidate_theme(&settings, &graph)?;
        Ok(LoadedProfileCandidate {
            profile,
            graph,
            settings: Arc::new(settings),
            locale,
            prepared_theme,
        })
    }
}

/// Theme state is part of every activation candidate, not only when a
/// settings field changed. A graph can replace a descriptor's source, modes,
/// label, or catalog while the selected id stays the same.
fn prepare_candidate_theme(
    settings: &SettingsStore,
    graph: &InstalledModuleGraph,
) -> Result<PreparedThemeState, String> {
    prepare_theme_state_for_graph(settings.shell(), graph)
        .map_err(|error| format!("candidate theme is invalid: {error}"))
}

/// Resolve the installed graph against a candidate profile. Like every reload
/// of a running shell it is read against the committed graph, so a module
/// whose update needs a newer runtime keeps its loaded version in the
/// candidate too.
fn load_profile_graph(
    graph_path: &Path,
    profile: &ShellProfile,
    committed: Option<&InstalledModuleGraph>,
) -> Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError> {
    match committed {
        Some(committed) => mesh_core_module::package::load_authoring_snapshot_retaining(
            graph_path,
            Some(profile),
            committed,
        ),
        None => load_authoring_snapshot_for_profile(graph_path, profile),
    }
}

pub(super) struct PendingResourcePreparation {
    pub(in crate::shell) profile_id: String,
    profile: ShellProfile,
    graph: InstalledModuleGraph,
    locale: LocaleEngine,
    settings: Arc<SettingsStore>,
    pub(in crate::shell) resource_job: super::discovery::ResourcePreparationJob,
    launch: CandidateLaunch,
    /// Legacy graph activation has no durable profile pointer to update.
    /// Keeping this bit with the pending work makes the same coordinator safe
    /// for both profile and no-profile graph deltas.
    persist_active_profile: bool,
    initial_active_profile: Option<String>,
    profile_authoring: Option<serde_json::Value>,
    pub(in crate::shell) rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
    /// The package journal spans asynchronous resource preparation as well as
    /// the later runtime activation commit.
    pub(in crate::shell) package_transaction: Option<PackageTransaction>,
    pub(in crate::shell) package_rollback: Option<PackageRuntimeRollback>,
    profile_switch_ack: Option<super::types::IpcProfileSwitchResponseSender>,
}

/// A profile switch waiting for the transition in flight; see
/// `Shell::start_queued_profile_switch`.
pub(super) struct QueuedProfileSwitch {
    profile_id: String,
    ack: Option<super::types::IpcProfileSwitchResponseSender>,
}

const LEGACY_ACTIVATION_ID: &str = "@mesh/legacy-graph";

/// In-memory mirrors that package service operations update while their
/// journal is still open. Runtime candidates are prepared from those mirrors,
/// so aborting the journal must restore them along with the protected files.
pub(super) struct PackageRuntimeRollback {
    installed_module_graph: Option<InstalledModuleGraph>,
    resource_snapshot: Arc<super::discovery::ResourceSnapshot>,
    resource_explanation: super::resource_explanation::ResourceExplanation,
    font_registry: mesh_core_resources::FontRegistry,
    font_renderer_revision: u64,
    settings: ShellSettings,
    settings_store: Arc<SettingsStore>,
    control_plane_revision: DurableControlPlaneRevision,
    theme: ThemeEngine,
    locale: LocaleEngine,
    interfaces: mesh_core_service::ResolvedServiceCatalog,
    effective_capabilities: Arc<HashMap<String, EffectiveCapabilities>>,
    composition_mode: ShellCompositionMode,
    active_profile_id: Option<String>,
    frontend_catalog: FrontendCatalogState,
    module_dirs: Vec<PathBuf>,
    last_published_theme_snapshot: Option<Arc<mesh_core_theme::ThemeSnapshot>>,
    last_theme_change_details: Option<super::runtime::theme::ThemeChangeDetails>,
    theme_watch: ThemeWatchState,
}

impl PackageRuntimeRollback {
    pub(in crate::shell) fn capture(shell: &Shell) -> Self {
        Self {
            installed_module_graph: shell.installed_module_graph.clone(),
            resource_snapshot: shell.resource_snapshot.clone(),
            resource_explanation: shell.resource_explanation.clone(),
            font_registry: shell.font_registry.clone(),
            font_renderer_revision: shell.font_renderer_revision,
            settings: shell.settings.clone(),
            settings_store: shell.settings_store.clone(),
            control_plane_revision: shell.control_plane_revision,
            theme: shell.theme.clone(),
            locale: shell.locale.clone(),
            interfaces: shell.interfaces.resolved_catalog(),
            effective_capabilities: shell.effective_capabilities.clone(),
            composition_mode: shell.composition_mode.clone(),
            active_profile_id: shell.active_profile_id.clone(),
            frontend_catalog: shell.frontend_catalog.snapshot(),
            module_dirs: shell.module_dirs.clone(),
            last_published_theme_snapshot: shell.last_published_theme_snapshot.clone(),
            last_theme_change_details: shell.last_theme_change_details.clone(),
            theme_watch: shell.theme_watch.clone(),
        }
    }

    fn restore(self, shell: &mut Shell) {
        let Self {
            installed_module_graph,
            resource_snapshot,
            resource_explanation,
            font_registry,
            font_renderer_revision,
            settings,
            settings_store,
            control_plane_revision,
            theme,
            locale,
            interfaces,
            effective_capabilities,
            composition_mode,
            active_profile_id,
            frontend_catalog,
            module_dirs,
            last_published_theme_snapshot,
            last_theme_change_details,
            theme_watch,
        } = self;

        // Rebuild module instances from the journal-restored graph before
        // putting back the exact snapshots captured at package-operation
        // entry. This also returns resolved module state after an uninstall
        // removed an instance from the live map.
        shell.composition_mode = composition_mode.clone();
        shell.active_profile_id = active_profile_id.clone();
        shell.installed_module_graph = installed_module_graph.clone();
        shell.module_dirs = module_dirs;
        shell.rediscover_modules(None);
        if let Err(error) = shell.resolve_modules() {
            tracing::warn!("failed to re-resolve restored package state: {error}");
        }

        shell.installed_module_graph = installed_module_graph;
        let icon_registry = resource_snapshot.icon_registry.clone();
        shell.resource_snapshot = resource_snapshot;
        mesh_core_icon::replace_default_registry(icon_registry);
        shell.resource_explanation = resource_explanation;
        shell.font_registry = font_registry;
        shell.font_renderer_revision = font_renderer_revision;
        shell.settings = settings;
        shell.settings_store = settings_store;
        shell.control_plane_revision = control_plane_revision;
        shell.theme = theme;
        shell.locale = locale;
        shell.interfaces.replace_catalog(interfaces);
        shell.effective_capabilities = effective_capabilities;
        shell.composition_mode = composition_mode;
        shell.active_profile_id = active_profile_id;
        let current_catalog_version = shell.frontend_catalog.snapshot().version;
        shell
            .frontend_catalog
            .restore_if_current(current_catalog_version, frontend_catalog);
        shell.last_published_theme_snapshot = last_published_theme_snapshot;
        shell.last_theme_change_details = last_theme_change_details;
        shell.theme_watch = theme_watch;
    }
}

fn restore_module_config(rollback: crate::shell::module_config::ModuleConfigRollback) {
    if let Err(error) = rollback.restore() {
        tracing::error!("failed to restore graph activation decision: {error}");
    }
}

fn restore_module_config_if_present(
    rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
) {
    if let Some(rollback) = rollback {
        restore_module_config(rollback);
    }
}

pub(in crate::shell) fn abort_package_transaction(
    package_transaction: Option<PackageTransaction>,
    package_rollback: Option<PackageRuntimeRollback>,
    shell: &mut Shell,
) {
    if let Some(package_transaction) = package_transaction
        && let Err(error) = package_transaction.abort()
    {
        tracing::error!("failed to abort package transaction: {error}");
    }
    if let Some(package_rollback) = package_rollback {
        package_rollback.restore(shell);
    }
}

pub(super) fn interface_catalog_for_graph(
    base: &mesh_core_service::ResolvedServiceCatalog,
    graph: &InstalledModuleGraph,
) -> Result<mesh_core_service::ResolvedServiceCatalog, ShellRunError> {
    // Start from the immutable core catalog instead of the live
    // published snapshot. The latter may contain providers or contracts from an older
    // graph generation, which would make a rejected or disabled module
    // reachable after activation.
    let mut catalog = base.to_builder();
    for (interface, contract) in graph.interface_contracts() {
        let compiled = contract
            .compile(mesh_core_service::DeclarationProvenance::new(
                "graph", interface,
            ))
            .map_err(|error| ShellRunError::FrontendComposition {
                message: format!("candidate interface '{interface}' is invalid: {error}"),
            })?;
        catalog.replace_contract(compiled);
    }

    let mut graph_provider_modules = HashMap::<String, Vec<String>>::new();
    for provider in graph.backend_provider_contributions() {
        let interface = mesh_core_service::canonical_interface_name(&provider.interface);
        graph_provider_modules
            .entry(interface.clone())
            .or_default()
            .push(provider.module_id.clone());
        catalog.register_provider_features(&interface, &provider.module_id, &provider.features);
        catalog.register_provider(mesh_core_service::InterfaceProvider {
            interface,
            version: provider.version.clone(),
            base_module: provider.base_module.clone(),
            provider_module: provider.module_id.clone(),
            backend_name: provider
                .provider
                .clone()
                .unwrap_or_else(|| provider.module_id.clone()),
            priority: provider.priority,
        });
    }
    for (interface, provider_modules) in graph_provider_modules {
        catalog.set_graph_provider_modules(&interface, provider_modules);
        catalog.set_active_provider(
            &interface,
            graph
                .active_provider(&interface)
                .map(|provider| provider.module_id.clone()),
        );
    }
    Ok(catalog.build())
}

/// Resolve every enabled module's grants against the graph's catalog.
///
/// A module whose declarations cannot be resolved (unknown capability,
/// missing required approval) is returned as a failure and gets no grant;
/// every consumer of the grant map already fails that module closed. One
/// bad module never withholds grants from the rest.
pub(super) fn candidate_capabilities(
    graph: &InstalledModuleGraph,
    modules: &HashMap<String, ModuleInstance>,
) -> (
    Arc<HashMap<String, EffectiveCapabilities>>,
    Vec<(String, mesh_core_capability::CapabilityPolicyError)>,
) {
    let policy = graph.capability_policy();
    let mut effective = HashMap::with_capacity(modules.len());
    let mut failures = Vec::new();
    for (module_id, module) in modules {
        if !graph.module(module_id).is_some_and(|node| node.enabled) {
            continue;
        }
        match policy.resolve_in(
            graph.capability_catalog(),
            module_id,
            &module.manifest.capabilities.required,
            &module.manifest.capabilities.optional,
        ) {
            Ok(granted) => {
                effective.insert(module_id.clone(), granted);
            }
            Err(error) => failures.push((module_id.clone(), error)),
        }
    }
    failures.sort_by(|left, right| left.0.cmp(&right.0));
    (Arc::new(effective), failures)
}

fn next_in_cycle(profiles: &[String], current: Option<&str>) -> Option<String> {
    let next = match current.and_then(|current| profiles.iter().position(|id| id == current)) {
        Some(index) => profiles.get((index + 1) % profiles.len())?,
        None => profiles.first()?,
    };
    (Some(next.as_str()) != current).then(|| next.clone())
}

/// Whether `module_id`'s manifest differs between the running and candidate
/// module sets, including appearing in only one of them.
fn manifest_changed(
    current: &HashMap<String, ModuleInstance>,
    candidate: &HashMap<String, ModuleInstance>,
    module_id: &str,
) -> bool {
    let identity = |modules: &HashMap<String, ModuleInstance>| {
        modules
            .get(module_id)
            .map(|module| serde_json::to_value(&module.manifest).ok())
    };
    identity(current) != identity(candidate)
}

/// Whether any module granted in both activations received a different grant.
/// Modules present in only one side cannot back a retained runtime.
fn grants_changed(
    current: &HashMap<String, EffectiveCapabilities>,
    candidate: &HashMap<String, EffectiveCapabilities>,
) -> bool {
    current
        .iter()
        .any(|(module_id, granted)| candidate.get(module_id).is_some_and(|next| next != granted))
}

impl Shell {
    /// Route a validated installed-graph replacement through the activation
    /// coordinator. Profile mode reloads the active composition, while the
    /// migration-era no-profile mode derives the legacy root set from the
    /// candidate graph. Both modes prepare resources, frontends, interfaces,
    /// and backend providers before one commit point.
    pub(in crate::shell) fn activate_graph_candidate(
        &mut self,
        graph: InstalledModuleGraph,
    ) -> VecDeque<SourcedRequest> {
        self.activate_graph_candidate_with_package_transaction(graph, None, None)
    }

    pub(in crate::shell) fn activate_graph_candidate_with_package_transaction(
        &mut self,
        graph: InstalledModuleGraph,
        package_transaction: Option<PackageTransaction>,
        package_rollback: Option<PackageRuntimeRollback>,
    ) -> VecDeque<SourcedRequest> {
        if self.profile_transition_pending() {
            tracing::warn!("graph activation rejected while another activation is pending");
            abort_package_transaction(package_transaction, package_rollback, self);
            return VecDeque::new();
        }
        if !self.pending_backend_runtimes.is_empty() {
            tracing::warn!("graph activation rejected while a provider switch is pending");
            abort_package_transaction(package_transaction, package_rollback, self);
            return VecDeque::new();
        }

        let selection =
            super::discovery::load_configured_profile(&self.installed_module_graph_path());
        match selection {
            Ok(Some((profile_id, _))) => self.begin_profile_activation_with_package_transaction(
                &profile_id,
                None,
                package_transaction,
                package_rollback,
            ),
            Ok(None) => self.begin_legacy_graph_activation_with_package_transaction(
                graph,
                None,
                package_transaction,
                package_rollback,
            ),
            Err(error) => {
                abort_package_transaction(package_transaction, package_rollback, self);
                let message =
                    format!("configured shell graph/profile could not be activated: {error}");
                if self.installed_module_graph.is_none() {
                    self.enter_composition_recovery(message);
                } else {
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/shell",
                        "configured_composition_recovery",
                        message,
                    );
                }
                VecDeque::new()
            }
        }
    }

    fn load_profile_graph_candidate(
        &self,
        graph_path: &Path,
        profile: &ShellProfile,
    ) -> Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError> {
        load_profile_graph(graph_path, profile, self.installed_module_graph.as_ref())
    }

    /// Re-read the installed graph and activate it only when a change reaches
    /// the active composition. Source-only changes remain on the frontend
    /// reload path; module, provider, contribution, and resource deltas all
    /// enter the same activation coordinator. Modules installed or edited
    /// outside the activation closure wait for the next activation.
    pub(in crate::shell) fn reconcile_installed_graph(&mut self) -> VecDeque<SourcedRequest> {
        self.reconcile_installed_graph_inner(false)
    }

    pub(in crate::shell) fn graph_reconciliation_blocked(&self) -> bool {
        self.profile_transition_pending()
            || !self.pending_backend_runtimes.is_empty()
            || self.pending_control_plane_commit.is_some()
            || self.pending_profile_write.is_some()
    }

    fn reconcile_installed_graph_inner(&mut self, force: bool) -> VecDeque<SourcedRequest> {
        if self.graph_reconciliation_blocked() {
            self.pending_graph_reconciliation = true;
            return VecDeque::new();
        }
        self.pending_graph_reconciliation = false;
        // Reading and parsing every manifest takes hundreds of milliseconds on
        // the shipped graph, so a live shell does it on a worker. Without the
        // watcher channel (tests, headless tools) the read stays synchronous.
        if let Some(tx) = self.file_watcher_tx.clone() {
            self.request_graph_candidate_load(tx, force);
            return VecDeque::new();
        }
        let candidate = self.load_installed_module_graph_candidate();
        self.finish_graph_reconciliation(force, candidate)
    }

    fn request_graph_candidate_load(
        &mut self,
        tx: tokio::sync::mpsc::UnboundedSender<ShellMessage>,
        force: bool,
    ) {
        if let Some(pending) = self.pending_graph_load.as_mut() {
            pending.force |= force;
            pending.rerun = true;
            return;
        }
        self.graph_load_ticket += 1;
        let ticket = self.graph_load_ticket;
        self.pending_graph_load = Some(PendingGraphLoad {
            ticket,
            epoch: self.graph_epoch,
            force,
            rerun: false,
        });
        let path = self.installed_module_graph_path();
        let committed = self.installed_module_graph.clone();
        let wake = self.wake_handle.clone();
        std::thread::spawn(move || {
            let result = super::discovery::load_installed_module_graph_candidate(
                &path,
                committed.as_ref(),
            );
            let _ = tx.send(ShellMessage::GraphCandidateLoaded { ticket, result });
            if let Some(wake) = wake {
                wake.wake();
            }
        });
    }

    pub(in crate::shell) fn finish_graph_candidate_load(
        &mut self,
        ticket: u64,
        result: Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError>,
    ) -> VecDeque<SourcedRequest> {
        let Some(pending) = self.pending_graph_load.take() else {
            return VecDeque::new();
        };
        if pending.ticket != ticket {
            self.pending_graph_load = Some(pending);
            return VecDeque::new();
        }
        // Files changed while the worker read them, or the active graph moved
        // underneath it: what it read may be stale.
        if pending.rerun || pending.epoch != self.graph_epoch {
            return self.reconcile_installed_graph_inner(pending.force);
        }
        if self.graph_reconciliation_blocked() {
            self.pending_graph_reconciliation = true;
            return VecDeque::new();
        }
        self.finish_graph_reconciliation(pending.force, result)
    }

    fn finish_graph_reconciliation(
        &mut self,
        force: bool,
        candidate: Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError>,
    ) -> VecDeque<SourcedRequest> {
        let candidate = match candidate {
            Ok(candidate) => candidate,
            Err(error) => {
                let message = format!(
                    "configured shell graph/profile change was rejected; retaining active graph: {error}"
                );
                tracing::warn!("{message}");
                if self.installed_module_graph.is_none() {
                    self.enter_composition_recovery(message);
                } else {
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/shell",
                        "configured_composition_recovery",
                        message,
                    );
                }
                return VecDeque::new();
            }
        };
        let profile_unchanged = self.configured_profile_matches_authoring();
        if !force
            && profile_unchanged
            && let Some(active) = self.installed_module_graph.as_ref()
            && !active.affects_active_composition(&candidate)
        {
            // Nothing to activate, but the committed graph is what reports
            // modules waiting for a newer runtime and keeps their updates
            // from being compiled or started.
            if active.runtime_incompatibilities() != candidate.runtime_incompatibilities() {
                self.frontend_catalog.set_validation_graph(&candidate);
                if let Err(error) = self.commit_installed_module_graph(candidate) {
                    tracing::warn!("failed to commit the reloaded module graph: {error}");
                }
            }
            return VecDeque::new();
        }
        if !force && self.reconciliation_was_just_rejected(&candidate) {
            return VecDeque::new();
        }
        if let Some(active) = self.installed_module_graph.as_ref() {
            let diff = active.diff(&candidate);
            tracing::info!(
                force,
                profile_unchanged,
                added = ?diff.added_modules,
                removed = ?diff.removed_modules,
                updated = ?diff.updated_modules,
                enabled = ?diff.enabled_modules,
                disabled = ?diff.disabled_modules,
                providers = diff.provider_changes.len(),
                effects = ?diff.profile_effects,
                "reactivating the shell graph"
            );
        }
        self.activate_graph_candidate(candidate)
    }

    /// Whether this candidate was refused a moment ago. Activation prepares
    /// resources and may start providers, and a rejected candidate still
    /// differs from the committed graph, so without this every later file
    /// event would repeat all of it. The refusal can have a passing cause,
    /// such as a provider that failed to start, so it is tried again after a
    /// growing delay, without a new event if one was held back.
    fn reconciliation_was_just_rejected(&mut self, candidate: &InstalledModuleGraph) -> bool {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        candidate.content_fingerprint().hash(&mut hasher);
        self.graph_epoch.hash(&mut hasher);
        if let Ok(Some((id, profile))) =
            super::discovery::load_configured_profile(&self.installed_module_graph_path())
        {
            id.hash(&mut hasher);
            if let Ok(profile) = serde_json::to_vec(&profile) {
                profile.hash(&mut hasher);
            }
        }
        // Activation resolves the shared settings from disk as well.
        std::fs::read(&self.settings_watch.path).ok().hash(&mut hasher);
        let identity = hasher.finish();
        let now = std::time::Instant::now();
        let delay = match &mut self.attempted_reconciliation {
            Some(last) if last.identity == identity => {
                if now < last.retry_at {
                    last.held = true;
                    return true;
                }
                (last.delay * 2).min(REJECTED_RECONCILIATION_MAX_DELAY)
            }
            _ => REJECTED_RECONCILIATION_DELAY,
        };
        self.attempted_reconciliation = Some(AttemptedReconciliation {
            identity,
            delay,
            retry_at: now + delay,
            held: false,
        });
        false
    }

    /// When a reconcile held back after a rejection is due.
    pub(in crate::shell) fn rejected_reconciliation_deadline(
        &self,
    ) -> Option<std::time::Instant> {
        self.attempted_reconciliation
            .as_ref()
            .filter(|last| last.held)
            .map(|last| last.retry_at)
    }

    pub(in crate::shell) fn retry_pending_graph_reconciliation(
        &mut self,
    ) -> VecDeque<SourcedRequest> {
        if let Some(last) = self.attempted_reconciliation.as_mut()
            && last.held
            && std::time::Instant::now() >= last.retry_at
        {
            last.held = false;
            self.pending_graph_reconciliation = true;
        }
        if self.pending_control_plane_commit.is_some() || self.pending_profile_write.is_some() {
            return VecDeque::new();
        }
        if self.pending_profile_file_reconciliation && !self.profile_transition_pending() {
            self.pending_profile_file_reconciliation = false;
            if !self.configured_profile_matches_authoring() {
                self.pending_graph_reconciliation = true;
            }
        }
        // Not forced: the switch that deferred this reconciliation rewrites the
        // profile pointer itself, and replaying that write as a forced change
        // re-activated the profile just committed. Real changes still differ
        // from the committed graph or profile authoring.
        if self.pending_graph_reconciliation
            && !self.profile_transition_pending()
            && self.pending_backend_runtimes.is_empty()
        {
            self.reconcile_installed_graph_inner(false)
        } else {
            VecDeque::new()
        }
    }

    pub(in crate::shell) fn configured_profile_matches_authoring(&self) -> bool {
        match super::discovery::load_configured_profile(&self.installed_module_graph_path()) {
            // The active authoring snapshot describes the visible draft. A
            // watcher must compare disk against the draft's saved base instead.
            Ok(Some((id, profile))) if self.composition_editor.previewing() => {
                self.composition_editor.matches_preview_base(&id, &profile)
            }
            Ok(Some((id, profile))) => serde_json::to_value(profile)
                .ok()
                .is_some_and(|value| self.active_profile_authoring.as_ref() == Some(&(id, value))),
            Ok(None) => self.active_profile_authoring.is_none(),
            Err(_) => false,
        }
    }

    #[cfg(test)]
    pub(in crate::shell) fn hold_legacy_graph_candidate_for_test(
        &mut self,
        graph: InstalledModuleGraph,
    ) {
        let settings = self.settings_store.clone();
        let locale = self.prepare_locale_for_graph(&graph).unwrap();
        let resource_job = self
            .start_resource_preparation_job(&graph, &settings)
            .unwrap();
        let launch = self
            .launch_profile_candidates(
                LEGACY_ACTIVATION_ID,
                &graph,
                &settings,
                prepare_candidate_theme(&settings, &graph).unwrap(),
            )
            .unwrap();
        self.pending_resource_preparation = Some(PendingResourcePreparation {
            profile_id: LEGACY_ACTIVATION_ID.to_string(),
            profile: ShellProfile::new(),
            graph,
            locale,
            settings,
            resource_job,
            launch,
            persist_active_profile: false,
            initial_active_profile: None,
            profile_authoring: None,
            rollback: None,
            package_transaction: None,
            package_rollback: None,
            profile_switch_ack: None,
        });
    }

    #[cfg(test)]
    pub(in crate::shell) fn hold_profile_candidate_for_test(&mut self, profile_id: &str) {
        let graph_path = self.installed_module_graph_path();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();
        let initial_active_profile = paths.active_profile_id().unwrap();
        let profile = paths.load(profile_id).unwrap();
        let profile_authoring = Some(serde_json::to_value(&profile).unwrap());
        let graph = load_authoring_snapshot_for_profile(&graph_path, &profile).unwrap();
        let profile = super::discovery::resolve_profile(&profile, &graph).unwrap();
        let shared = SettingsStore::load().unwrap();
        let mut settings =
            super::discovery::effective_profile_settings(shared, Some(&profile)).unwrap();
        super::discovery::register_graph_settings_schemas(&mut settings, &graph).unwrap();
        let settings = Arc::new(settings);
        let locale = super::discovery::prepare_locale_for_settings(
            &self.locale,
            settings.shell(),
            &graph,
        )
        .unwrap();
        let resource_job = self
            .start_resource_preparation_job(&graph, &settings)
            .unwrap();
        let launch = self
            .launch_profile_candidates(
                profile_id,
                &graph,
                &settings,
                prepare_candidate_theme(&settings, &graph).unwrap(),
            )
            .unwrap();
        self.pending_resource_preparation = Some(PendingResourcePreparation {
            profile_id: profile_id.to_string(),
            profile,
            graph,
            locale,
            settings,
            resource_job,
            launch,
            persist_active_profile: true,
            initial_active_profile,
            profile_authoring,
            rollback: None,
            package_transaction: None,
            package_rollback: None,
            profile_switch_ack: None,
        });
    }

    pub(in crate::shell) fn begin_legacy_graph_activation(
        &mut self,
        graph: InstalledModuleGraph,
        rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
    ) -> VecDeque<SourcedRequest> {
        self.begin_legacy_graph_activation_with_package_transaction(graph, rollback, None, None)
    }

    pub(in crate::shell) fn begin_legacy_graph_activation_with_package_transaction(
        &mut self,
        graph: InstalledModuleGraph,
        mut rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
        package_transaction: Option<PackageTransaction>,
        package_rollback: Option<PackageRuntimeRollback>,
    ) -> VecDeque<SourcedRequest> {
        if let Some(reason) = self.activation_blocker() {
            abort_package_transaction(package_transaction, package_rollback, self);
            if let Some(rollback) = rollback {
                restore_module_config(rollback);
            }
            self.reject_profile_switch(LEGACY_ACTIVATION_ID, reason.into());
            return VecDeque::new();
        }
        let initial_active_profile =
            match ProfilePaths::from_root_graph(&self.installed_module_graph_path())
                .and_then(|paths| paths.active_profile_id())
            {
                Ok(profile) => profile,
                Err(error) => {
                    abort_package_transaction(package_transaction, package_rollback, self);
                    if let Some(rollback) = rollback {
                        restore_module_config(rollback);
                    }
                    self.reject_profile_switch(LEGACY_ACTIVATION_ID, error.to_string());
                    return VecDeque::new();
                }
            };
        let settings = self.settings_store.clone();
        let locale = match self.prepare_locale_for_graph(&graph) {
            Ok(locale) => locale,
            Err(error) => {
                abort_package_transaction(package_transaction, package_rollback, self);
                if let Some(rollback) = rollback.take() {
                    restore_module_config(rollback);
                }
                self.reject_profile_switch(LEGACY_ACTIVATION_ID, error.to_string());
                return VecDeque::new();
            }
        };
        let resource_job = match self.start_resource_preparation_job(&graph, &settings) {
            Ok(job) => job,
            Err(error) => {
                abort_package_transaction(package_transaction, package_rollback, self);
                if let Some(rollback) = rollback {
                    restore_module_config(rollback);
                }
                self.reject_profile_switch(LEGACY_ACTIVATION_ID, error.to_string());
                return VecDeque::new();
            }
        };
        let launch = match prepare_candidate_theme(&settings, &graph).and_then(|theme| {
            self.launch_profile_candidates(LEGACY_ACTIVATION_ID, &graph, &settings, theme)
        }) {
            Ok(launch) => launch,
            Err(error) => {
                resource_job.cancel();
                abort_package_transaction(package_transaction, package_rollback, self);
                if let Some(rollback) = rollback {
                    restore_module_config(rollback);
                }
                self.reject_profile_switch(LEGACY_ACTIVATION_ID, error);
                return VecDeque::new();
            }
        };
        self.pending_resource_preparation = Some(PendingResourcePreparation {
            profile_id: LEGACY_ACTIVATION_ID.to_string(),
            profile: ShellProfile::new(),
            graph,
            locale,
            settings,
            resource_job,
            launch,
            persist_active_profile: false,
            initial_active_profile,
            profile_authoring: None,
            rollback: rollback.take(),
            package_transaction,
            package_rollback,
            profile_switch_ack: None,
        });
        self.poll_pending_resource_preparation()
    }

    pub(in crate::shell) fn begin_profile_activation(
        &mut self,
        profile_id: &str,
        rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
    ) -> VecDeque<SourcedRequest> {
        self.begin_profile_activation_with_package_transaction(profile_id, rollback, None, None)
    }

    pub(in crate::shell) fn begin_profile_activation_with_package_transaction(
        &mut self,
        profile_id: &str,
        rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
        package_transaction: Option<PackageTransaction>,
        package_rollback: Option<PackageRuntimeRollback>,
    ) -> VecDeque<SourcedRequest> {
        self.begin_profile_activation_with_package_transaction_and_ack(
            profile_id,
            rollback,
            package_transaction,
            package_rollback,
            None,
        )
    }

    fn begin_profile_activation_with_package_transaction_and_ack(
        &mut self,
        profile_id: &str,
        rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
        package_transaction: Option<PackageTransaction>,
        package_rollback: Option<PackageRuntimeRollback>,
        ack: Option<super::types::IpcProfileSwitchResponseSender>,
    ) -> VecDeque<SourcedRequest> {
        let mut request = ActivationRequest {
            profile_id: profile_id.to_string(),
            initial_active_profile: None,
            profile_authoring: None,
            rollback,
            package_transaction,
            package_rollback,
            ack,
        };
        if let Some(reason) = self.activation_blocker() {
            return request.reject(self, reason.into());
        }
        let stored = ProfilePaths::from_root_graph(&self.installed_module_graph_path())
            .and_then(|paths| Ok((paths.active_profile_id()?, paths.load(profile_id)?)));
        let (initial_active_profile, profile) = match stored {
            Ok(stored) => stored,
            Err(error) => return request.reject(self, error.to_string()),
        };
        let profile = self.composition_editor.candidate(profile_id).unwrap_or(profile);
        request.initial_active_profile = initial_active_profile;
        request.profile_authoring = serde_json::to_value(&profile).ok();
        self.load_profile_candidate(profile, request)
    }

    /// Reads the candidate on a worker, since graph, settings, locale and
    /// theme take tens of milliseconds on the shipped library. Without the
    /// message channel (tests, headless tools) the read stays synchronous.
    fn load_profile_candidate(
        &mut self,
        profile: ShellProfile,
        request: ActivationRequest,
    ) -> VecDeque<SourcedRequest> {
        let inputs = ProfileCandidateInputs {
            graph_path: self.installed_module_graph_path(),
            settings_path: mesh_core_config::default_settings_path(),
            profile: profile.clone(),
            committed: self.installed_module_graph.clone(),
            locale: self.locale.clone(),
        };
        let Some(tx) = self.file_watcher_tx.clone() else {
            return match inputs.load() {
                Ok(candidate) => self.stage_profile_candidate(request, candidate),
                Err(error) => request.reject(self, error),
            };
        };
        self.graph_load_ticket += 1;
        let ticket = self.graph_load_ticket;
        self.pending_profile_load = Some(PendingProfileLoad {
            ticket,
            epoch: self.graph_epoch,
            revision: self.control_plane_revision,
            profile,
            request,
        });
        let wake = self.wake_handle.clone();
        std::thread::spawn(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inputs.load().map(Box::new)))
                    .unwrap_or_else(|_| Err("profile candidate worker panicked".into()));
            let _ = tx.send(ShellMessage::ProfileCandidateLoaded { ticket, result });
            if let Some(wake) = wake {
                wake.wake();
            }
        });
        VecDeque::new()
    }

    pub(in crate::shell) fn finish_profile_candidate_load(
        &mut self,
        ticket: u64,
        result: Result<Box<LoadedProfileCandidate>, String>,
    ) -> VecDeque<SourcedRequest> {
        let Some(pending) = self
            .pending_profile_load
            .take_if(|pending| pending.ticket == ticket)
        else {
            return VecDeque::new();
        };
        if pending.epoch != self.graph_epoch || pending.revision != self.control_plane_revision {
            return self.load_profile_candidate(pending.profile, pending.request);
        }
        match result {
            Ok(candidate) => self.stage_profile_candidate(pending.request, *candidate),
            Err(error) => pending.request.reject(self, error),
        }
    }

    /// Starts resource preparation and the candidate's providers.
    fn stage_profile_candidate(
        &mut self,
        request: ActivationRequest,
        candidate: LoadedProfileCandidate,
    ) -> VecDeque<SourcedRequest> {
        let LoadedProfileCandidate {
            profile,
            graph,
            settings,
            locale,
            prepared_theme,
        } = candidate;
        self.mark_switch("candidate loaded");
        let resource_job = match self.start_resource_preparation_job(&graph, &settings) {
            Ok(job) => job,
            Err(error) => return request.reject(self, error.to_string()),
        };
        self.start_candidate_backdrop(&settings);
        let launch = match self.launch_profile_candidates(
            &request.profile_id,
            &graph,
            &settings,
            prepared_theme,
        ) {
            Ok(launch) => launch,
            Err(error) => {
                resource_job.cancel();
                self.candidate_backdrop = None;
                return request.reject(self, error);
            }
        };
        let ActivationRequest {
            profile_id,
            initial_active_profile,
            profile_authoring,
            rollback,
            package_transaction,
            package_rollback,
            ack,
        } = request;
        self.pending_resource_preparation = Some(PendingResourcePreparation {
            profile_id,
            profile,
            graph,
            locale,
            settings,
            resource_job,
            launch,
            persist_active_profile: true,
            initial_active_profile,
            profile_authoring,
            rollback,
            package_transaction,
            package_rollback,
            profile_switch_ack: ack,
        });
        self.poll_pending_resource_preparation()
    }

    /// Drops a candidate read in flight, returning the id it was for and its
    /// unanswered caller.
    pub(in crate::shell) fn cancel_profile_candidate_load(
        &mut self,
    ) -> Option<(String, Option<super::types::IpcProfileSwitchResponseSender>)> {
        let mut request = self.pending_profile_load.take()?.request;
        request.roll_back(self);
        Some((request.profile_id, request.ack))
    }

    /// Resolves the candidate's providers and grants, and starts every
    /// provider that is not kept from the running profile, so they initialize
    /// while the candidate's resources, catalog and surfaces are prepared.
    fn launch_profile_candidates(
        &mut self,
        profile_id: &str,
        graph: &InstalledModuleGraph,
        settings: &SettingsStore,
        prepared_theme: PreparedThemeState,
    ) -> Result<CandidateLaunch, String> {
        let interface_catalog = Arc::new(
            interface_catalog_for_graph(&self.builtin_interface_catalog, graph)
                .map_err(|error| error.to_string())?,
        );
        // The candidate graph's manifests, not the running ones: a module.json
        // edit must reach grants and backend launches.
        let candidate_modules = super::discovery::graph_module_instances(graph, &self.modules);
        let (effective_capabilities, capability_failures) =
            candidate_capabilities(graph, &candidate_modules);
        let (candidates, statuses) = backend_launch_candidates_from_graph_with_capabilities(
            graph,
            &candidate_modules,
            settings,
            interface_catalog.as_ref(),
            &effective_capabilities,
        );
        if let Some(status) = statuses.iter().find(|status| {
            !matches!(
                status.status,
                "optional_backend_unavailable" | "optional_backend_inactive"
            )
        }) {
            return Err(status.message.clone());
        }
        let current_configs = self
            .installed_module_graph
            .as_ref()
            .map(|current_graph| {
                let current_interface_catalog = self.interfaces.snapshot();
                let (current, _) = backend_launch_candidates_from_graph_with_capabilities(
                    current_graph,
                    &self.modules,
                    &self.settings_store,
                    current_interface_catalog.as_ref(),
                    &self.effective_capabilities,
                );
                current
                    .into_iter()
                    .map(|candidate| {
                        (
                            candidate.interface,
                            (candidate.module_id, candidate.settings),
                        )
                    })
                    .collect::<HashMap<_, _>>()
            })
            .unwrap_or_default();
        let mut changed = candidates
            .iter()
            .filter(|candidate| {
                let running_matches = self
                    .backend_runtimes
                    .get(&candidate.interface)
                    .is_some_and(|running| running.provider_id == candidate.module_id);
                // The ambient `__shell` context is not provider configuration:
                // a kept runtime receives the new one after commit.
                let config_matches = current_configs.get(&candidate.interface).is_some_and(
                    |(provider_id, settings)| {
                        provider_id == &candidate.module_id
                            && same_authored_settings(settings, &candidate.settings)
                    },
                );
                let grant_matches = self.effective_capabilities.get(&candidate.module_id)
                    == effective_capabilities.get(&candidate.module_id);
                let manifest_matches =
                    !manifest_changed(&self.modules, &candidate_modules, &candidate.module_id);
                !(running_matches && config_matches && grant_matches && manifest_matches)
            })
            .cloned()
            .collect::<Vec<_>>();
        // The ambient context lacks the font registry tokens and the profile's
        // sound theme until commit hands every runtime the committed one.
        let locale = mesh_core_config::resolve_shell_locale_settings(settings.shell())
            .i18n
            .locale;
        for candidate in &mut changed {
            self.apply_ambient_settings(candidate, &prepared_theme.engine, &locale);
            self.hold_backend_source(graph, candidate)
                .map_err(|status| status.message)?;
        }
        let required_backends = changed
            .iter()
            .map(|candidate| candidate.interface.clone())
            .collect::<Vec<_>>();
        // A harness that leaves host-backed providers unspawned has no runtime
        // for the candidates to prepare, so the switch commits without them.
        #[cfg(test)]
        let backends_suppressed = self
            .replay
            .as_ref()
            .is_some_and(|replay| replay.suppress_backends);
        #[cfg(not(test))]
        let backends_suppressed = false;
        let mut started = 0;
        if !changed.is_empty() && !backends_suppressed {
            let Some(ctx) = self.backend_respawn.clone() else {
                return Err(
                    "backend runtime is unavailable while candidate providers need preparation"
                        .into(),
                );
            };
            let generation = self.activation_generation.saturating_add(1);
            let event_prefix = format!("{PROFILE_CANDIDATE_EVENT_PREFIX}{profile_id}");
            let mut backends = ProfileCandidateBackends {
                slots: HashMap::new(),
                waiting: HashSet::new(),
                started: HashSet::new(),
                initial_states: HashMap::new(),
                started_at: std::time::Instant::now(),
                interface_catalog: Arc::clone(&interface_catalog),
            };
            for candidate in changed {
                let interface = candidate.interface.clone();
                let event_provider_id =
                    format!("{event_prefix}/{}/{}", interface, candidate.module_id);
                let identity = self.next_backend_identity(&interface, generation);
                let slot = self.start_backend_candidate_with_event_id(
                    &ctx.handle,
                    ctx.tx.clone(),
                    candidate,
                    ctx.wake.clone(),
                    event_provider_id,
                    identity,
                );
                backends.waiting.insert(interface.clone());
                backends.slots.insert(interface, slot);
            }
            started = backends.slots.len();
            self.profile_candidates = Some(backends);
        }
        self.mark_switch(&format!("{started} candidate backends started"));
        Ok(CandidateLaunch {
            interface_catalog,
            effective_capabilities,
            capability_failures,
            candidates,
            required_backends,
            prepared_theme,
        })
    }

    /// Why a new activation cannot be staged now. Staging replaces the pending
    /// preparation and its candidate providers, so starting over one would lose
    /// its rollback and never answer its caller.
    fn activation_blocker(&self) -> Option<&'static str> {
        if self.profile_transition_pending() {
            Some("another activation is already being prepared")
        } else if !self.pending_backend_runtimes.is_empty() {
            Some("a provider switch is already being prepared")
        } else {
            None
        }
    }

    pub(in crate::shell) fn profile_transition_pending(&self) -> bool {
        self.pending_profile_load.is_some()
            || self.pending_resource_preparation.is_some()
            || self.pending_profile_switch.is_some()
    }

    pub(in crate::shell) fn profile_candidate_is_pending_at_identity(
        &self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
    ) -> bool {
        self.profile_candidates
            .as_ref()
            .and_then(|backends| backends.slots.get(interface))
            .is_some_and(|slot| {
                *slot
                    .event_provider_id
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    == provider_id
                    && *slot
                        .identity
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        == identity
            })
    }

    /// Apply `(root_instance, slot, nodes)` edits to one profile in a single
    /// revision-checked write; `None` resets that slot to its defaults. The
    /// edits are validated together, so either all of them persist or none.
    pub(in crate::shell) fn apply_node_slot_edits(
        &mut self,
        profile_id: &str,
        edits: Vec<(String, String, Option<serde_json::Value>)>,
        expected_generation: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.edit_composition(profile_id, expected_generation, |profile| {
            apply_slot_changes(profile, edits)
        })
    }

    pub(in crate::shell) fn apply_root_edits(
        &mut self,
        profile_id: &str,
        roots: serde_json::Value,
        expected_generation: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let changes: Vec<RootEdit> = serde_json::from_value(roots)
            .map_err(|error| ShellRunError::Package(format!("invalid_roots: {error}")))?;
        let graph = self
            .installed_module_graph
            .clone()
            .ok_or_else(|| ShellRunError::Package("no installed module graph".into()))?;
        self.edit_composition(profile_id, expected_generation, |profile| {
            apply_root_changes(profile, &graph, changes)
        })
    }

    fn edit_composition(
        &mut self,
        profile_id: &str,
        expected_generation: &str,
        edit: impl FnOnce(&mut ShellProfile) -> Result<(), ShellRunError>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if self.graph_reconciliation_blocked() || self.composition_editor.previewing() {
            return Err(ShellRunError::Package(
                "composition edit during activation or preview".into(),
            ));
        }
        let graph_path = self.installed_module_graph_path();
        let paths = ProfilePaths::from_root_graph(&graph_path)?;
        let mut profile = paths.load(profile_id)?;
        let expected_revision = profile.revision;
        let generation = profile_generation(&profile)?;
        if generation != expected_generation {
            return Err(ShellRunError::Package(format!(
                "node_edit_generation_conflict: expected {expected_generation}, current {generation}"
            )));
        }

        edit(&mut profile)?;
        profile.validate()?;
        let candidate = self.load_profile_graph_candidate(&graph_path, &profile)?;
        let previous_catalog = self.frontend_catalog.snapshot().catalog;
        FrontendCatalog::from_modules_reusing(
            &super::discovery::graph_module_instances(&candidate, &self.modules),
            Some(&candidate),
            Some(&previous_catalog),
        )?;

        let apply_switch = self.active_profile_id.as_deref() == Some(profile_id);
        if self.file_watcher_tx.is_some() {
            let write_profile_id = profile_id.to_string();
            self.start_profile_write(
                super::types::ProfileWriteOperation::NodeSlot {
                    profile_id: write_profile_id.clone(),
                    apply_switch,
                },
                move || {
                    paths
                        .save_if_revision(&write_profile_id, &profile, expected_revision)
                        .map(|_| super::types::DurableProfileWriteResult::Complete)
                        .map_err(|error| error.to_string())
                },
            )?;
            return Ok(VecDeque::new());
        }
        paths.save_if_revision(profile_id, &profile, expected_revision)?;
        if apply_switch {
            return Ok(self.apply_switch_profile(profile_id));
        }
        Ok(VecDeque::new())
    }

    pub(in crate::shell) fn sync_composition_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let mode = self.composition_mode.service_name();
        let recovery_reason = self.composition_mode.recovery_reason().map(str::to_owned);
        let Some(profile_id) = self.active_profile_id.clone() else {
            return self.broadcast_service_event(ServiceEvent::Updated {
                service: "mesh.composition".into(),
                source_module: "@mesh/shell".into(),
                payload: serde_json::json!({
                    "mode": mode,
                    "recovery_reason": recovery_reason,
                    "profile_id": "",
                    "generation": "",
                    "previewing": false,
                    "can_undo": false,
                    "can_redo": false,
                    "roots": [],
                    "slots": [],
                    "palette": [],
                }),
            });
        };
        let paths = ProfilePaths::from_root_graph(&self.installed_module_graph_path())?;
        let profile_delta = match self.composition_editor.visible(&profile_id) {
            Some(draft) => draft.clone(),
            None => paths.load(&profile_id)?,
        };
        let generation = profile_generation(&profile_delta)?;
        let graph = self.load_installed_module_graph_cached()?.clone();
        let profile = graph.resolve_composition(&profile_delta)?.to_profile();
        let catalog = self.frontend_catalog.snapshot().catalog;
        let mut roots = Vec::new();
        let mut slots = Vec::new();
        let mut palette = Vec::new();

        for (root_instance, root) in &profile.roots {
            roots.push(super::profile_summaries::describe_root(
                &profile,
                &self.settings_store,
                &graph,
                root_instance,
                root,
            ));
            if !root.is_active() {
                continue;
            }
            let Some(host) = catalog.modules.get(&root.module) else {
                continue;
            };
            for descriptor in customizable_slots(&host.compiled.component) {
                let Some(point) = descriptor.extension_point.as_deref() else {
                    continue;
                };
                let slot_name = descriptor.name.as_deref().unwrap_or_default();
                let hosted = host.compiled.manifest.hosted_extension_points.get(point);
                let defaults = hosted
                    .and_then(|hosted| hosted.slots.get(slot_name))
                    .map(|slot| slot.defaults.clone())
                    .unwrap_or_default();
                let effective = catalog
                    .node_slot_placement(root_instance, slot_name)
                    .map(|slot| serde_json::to_value(&slot.nodes))
                    .transpose()
                    .map_err(|error| ShellRunError::Package(error.to_string()))?
                    .unwrap_or_else(|| {
                        serde_json::Value::Array(
                            defaults
                                .iter()
                                .enumerate()
                                .map(|(index, reference)| {
                                    serde_json::json!({
                                        "id": format!("default-{index}"),
                                        "use": reference,
                                        "props": {},
                                    })
                                })
                                .collect(),
                        )
                    });
                slots.push(serde_json::json!({
                    "root_instance": root_instance,
                    "name": slot_name,
                    "contract": point,
                    "layout": hosted.and_then(|hosted| hosted.layout.clone()).unwrap_or_else(|| "row".into()),
                    "max": hosted.and_then(|hosted| hosted.max),
                    "defaults": defaults,
                    "nodes": effective,
                    "overridden": catalog.node_slot_placement(root_instance, slot_name).is_some(),
                }));
                for contribution in catalog.extension_point_contributions_for(&root.module, point) {
                    let compiled = catalog
                        .contribution_entry(
                            &contribution.source_module_id,
                            &contribution.contribution_id,
                        )
                        .expect("resolved contribution is compiled");
                    let props_schema = mesh_core_component::props_settings_schema(
                        compiled.component.props.as_ref(),
                    )
                    .map(|schema| {
                        let (schema, resolutions) = {
                            let translator = self
                                .locale
                                .module_translator(&contribution.source_module_id);
                            translator.resolve_json(
                                &schema,
                                &format!(
                                    "mesh.composition.palette.{}.props_schema",
                                    contribution.contribution_id
                                ),
                            )
                        };
                        for resolution in resolutions {
                            super::record_localized_miss(&mut self.diagnostics, &resolution, None);
                        }
                        schema
                    });
                    palette.push(serde_json::json!({
                        "contract": point,
                        "use": format!("{}:{}", contribution.source_module_id, contribution.contribution_id),
                        "module": contribution.source_module_id,
                        "id": contribution.contribution_id,
                        "props_schema": props_schema,
                    }));
                }
            }
        }
        palette.sort_by(|left, right| left["use"].as_str().cmp(&right["use"].as_str()));
        palette.dedup_by(|left, right| left["use"] == right["use"]);
        let (can_undo, can_redo) = self.composition_editor.availability(&profile_id, &generation);

        self.broadcast_service_event(ServiceEvent::Updated {
            service: "mesh.composition".into(),
            source_module: "@mesh/shell".into(),
            payload: serde_json::json!({
                "mode": mode,
                "recovery_reason": recovery_reason,
                "profile_id": profile_id,
                "generation": generation,
                "previewing": self.composition_editor.previewing(),
                "can_undo": can_undo,
                "can_redo": can_redo,
                "roots": roots,
                "slots": slots,
                "palette": palette,
            }),
        })
    }

    pub(in crate::shell) fn apply_provider_setting(
        &mut self,
        module_id: &str,
        field: &str,
        value: serde_json::Value,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let graph = self.load_installed_module_graph_cached()?;
        // Contribution indexes contain only enabled modules. Inactive providers
        // still own their settings, but cannot publish or execute by being edited.
        let schema = graph.module(module_id)
            .filter(|node| node.kind == mesh_core_module::package::ModuleKind::Backend)
            .and_then(|node| node.manifest.mesh.contributes.settings.as_ref())
            .filter(|settings| settings.namespace == module_id)
            .and_then(|owner| {
                let schema = &owner.schema;
                let fields = if schema.get("type").and_then(|kind| kind.as_str()) == Some("object")
                {
                    schema.get("properties")?
                } else {
                    schema
                };
                fields.get(field)
            })
            .ok_or_else(|| {
                ShellRunError::Package(format!(
                    "{module_id} has no declared provider setting '{field}'"
                ))
            })?;
        if !matches!(
            value,
            serde_json::Value::Bool(_)
                | serde_json::Value::Number(_)
                | serde_json::Value::String(_)
                | serde_json::Value::Object(_)
        ) {
            return Err(ShellRunError::Package(
                "provider setting must be a scalar or an object".into(),
            ));
        }
        let mut diagnostics = Vec::new();
        let value = mesh_core_config::validate_json_schema(
            module_id,
            field,
            schema,
            &value,
            &mut diagnostics,
        );
        if let Some(issue) = diagnostics.first() {
            return Err(ShellRunError::Package(format!(
                "{module_id}.{field}: {}",
                issue.message
            )));
        }
        // The field is replaced whole, so an object setting can also lose keys.
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            if let Some(profile) = profile {
                let namespace = profile.settings.entry(module_id.to_owned()).or_default();
                if !namespace.is_object() {
                    *namespace = serde_json::json!({});
                }
                if let Some(fields) = namespace.as_object_mut() {
                    fields.insert(field.to_owned(), value);
                }
            } else {
                shared.set_namespace_field(module_id, field, value);
            }
            Ok(())
        })?;
        self.commit_control_plane_settings(candidate, None, None, false, false)
    }

    pub(in crate::shell) fn apply_set_module_prop(
        &mut self,
        module_id: &str,
        instance_id: Option<&str>,
        prop: &str,
        value: Option<serde_json::Value>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let catalog = self.frontend_catalog.snapshot();
        let definition = catalog
            .catalog
            .module(module_id)
            .and_then(|entry| entry.compiled.component.props.as_ref())
            .and_then(|block| {
                block
                    .props
                    .iter()
                    .find(|definition| definition.name == prop)
            })
            .filter(|definition| definition.expose)
            .cloned()
            .ok_or_else(|| ShellRunError::FrontendComposition {
                message: format!(
                    "module '{module_id}' does not expose a configurable prop named '{prop}'"
                ),
            })?;

        if let Some(instance_id) = instance_id
            && !self.components.iter().any(|runtime| {
                runtime.surface_id == instance_id && runtime.component.id() == module_id
            })
        {
            return Err(ShellRunError::FrontendComposition {
                message: format!("'{instance_id}' is not a live instance of module '{module_id}'"),
            });
        }

        let settings_path = instance_id
            .map(|id| format!("props.instances.{id}"))
            .unwrap_or_else(|| "props.global".to_string());

        let normalized_value = if let Some(value) = value.as_ref() {
            let parsed = mesh_core_component::json_to_prop_value_ref(value).map_err(|error| {
                ShellRunError::FrontendComposition {
                    message: format!(
                        "setting {module_id}.{settings_path}.{prop} must be a string, number, or boolean: {error}"
                    ),
                }
            })?;
            let normalized = mesh_core_component::normalize_prop_value(&definition, parsed)
                .map_err(|error| ShellRunError::FrontendComposition {
                    message: format!("invalid setting {module_id}.{settings_path}.{prop}: {error}"),
                })?;
            Some(mesh_core_component::prop_value_to_json(&normalized))
        } else {
            None
        };

        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            if let Some(profile) = profile {
                let namespace = profile
                    .settings
                    .entry(module_id.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                update_module_prop_override(namespace, instance_id, prop, normalized_value.clone());
                if namespace.as_object().is_some_and(serde_json::Map::is_empty) {
                    profile.settings.remove(module_id);
                }
            } else {
                let mut namespace = shared.namespace(module_id);
                update_module_prop_override(
                    &mut namespace,
                    instance_id,
                    prop,
                    normalized_value.clone(),
                );
                shared.set_namespace(module_id, namespace);
            }
            Ok(())
        })?;
        self.commit_control_plane_settings(candidate, None, None, false, false)
    }

    /// Write one `shell.layout` preference to the shared settings
    /// (`scope = "global"`) or to the active profile (`scope = "profile"`).
    /// `None` removes that layer's entry, so the layer below decides.
    pub(in crate::shell) fn apply_layout_preference(
        &mut self,
        key: &str,
        value: Option<&str>,
        scope: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let rejected = |message: String| ShellRunError::Package(message);
        let allowed = match key {
            "dock_side" => mesh_core_config::DOCK_SIDES,
            "banner_position" => mesh_core_config::BANNER_POSITIONS,
            _ => {
                return Err(rejected(format!(
                    "unknown layout preference '{key}'; known preferences: dock_side, banner_position"
                )));
            }
        };
        let value = value
            .map(|value| {
                allowed
                    .iter()
                    .copied()
                    .find(|candidate| *candidate == value.trim())
                    .ok_or_else(|| {
                        rejected(format!("shell.layout.{key} must be one of: {}", allowed.join(", ")))
                    })
            })
            .transpose()?;
        self.write_shell_preference("layout", key, value.map(Into::into), scope)
    }

    /// Write one `shell.outputs` preference (`primary`, a connector name, or
    /// `mode`), with the scopes of [`Self::apply_layout_preference`]; `None`
    /// writes the shared settings. An empty `primary` removes it.
    pub(in crate::shell) fn apply_output_preference(
        &mut self,
        key: &str,
        value: Option<&str>,
        scope: Option<&str>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let scope = scope.unwrap_or("global");
        let rejected = |message: String| ShellRunError::Package(message);
        let value = match (key, value.map(str::trim)) {
            (_, None) => None,
            ("mode", Some(value)) => Some(
                mesh_core_config::canonical_output_mode(value)
                    .ok_or_else(|| {
                        rejected(format!(
                            "shell.outputs.mode must be one of: {}",
                            mesh_core_config::OUTPUT_MODES.join(", ")
                        ))
                    })?
                    .to_string(),
            ),
            ("primary", Some("")) => None,
            ("primary", Some(value)) => Some(value.to_string()),
            _ => {
                return Err(rejected(format!(
                    "unknown output preference '{key}'; known preferences: primary, mode"
                )));
            }
        };
        self.write_shell_preference("outputs", key, value.map(Into::into), scope)
    }

    /// Write `shell.motion.reduced`, with the scopes of
    /// [`Self::apply_output_preference`]; `None` removes that layer's entry.
    pub(in crate::shell) fn apply_reduced_motion(
        &mut self,
        enabled: Option<bool>,
        scope: Option<&str>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.write_shell_preference(
            "motion",
            "reduced",
            enabled.map(Into::into),
            scope.unwrap_or("global"),
        )
    }

    pub(in crate::shell) fn write_shell_preference(
        &mut self,
        section: &str,
        key: &str,
        value: Option<serde_json::Value>,
        scope: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let rejected = |message: String| ShellRunError::Package(message);
        let to_profile = match scope {
            "global" => false,
            "profile" => true,
            other => {
                return Err(rejected(format!(
                    "{section} preference scope must be \"global\" or \"profile\", not \"{other}\""
                )));
            }
        };
        if to_profile && self.active_profile_id.is_none() {
            return Err(rejected(format!(
                "no shell profile is active; set the {section} preference with scope \"global\""
            )));
        }
        let write = |shell: &mut serde_json::Value| {
            if !shell.is_object() {
                *shell = serde_json::json!({});
            }
            let Some(fields) = shell.as_object_mut() else {
                return;
            };
            match &value {
                Some(value) => {
                    let entries = fields
                        .entry(section)
                        .or_insert_with(|| serde_json::json!({}));
                    if !entries.is_object() {
                        *entries = serde_json::json!({});
                    }
                    if let Some(entries) = entries.as_object_mut() {
                        entries.insert(key.to_owned(), value.clone());
                    }
                }
                None => {
                    let emptied = fields
                        .get_mut(section)
                        .and_then(serde_json::Value::as_object_mut)
                        .is_some_and(|entries| {
                            entries.remove(key);
                            entries.is_empty()
                        });
                    if emptied {
                        fields.remove(section);
                    }
                }
            }
        };
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            match profile.filter(|_| to_profile) {
                Some(profile) => {
                    write(
                        profile
                            .settings
                            .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                            .or_insert_with(|| serde_json::json!({})),
                    );
                    if profile
                        .settings
                        .get(mesh_core_config::SHELL_NAMESPACE)
                        .and_then(serde_json::Value::as_object)
                        .is_some_and(serde_json::Map::is_empty)
                    {
                        profile.settings.remove(mesh_core_config::SHELL_NAMESPACE);
                    }
                }
                None => {
                    let mut shell = shared.namespace(mesh_core_config::SHELL_NAMESPACE);
                    write(&mut shell);
                    shared.set_namespace(mesh_core_config::SHELL_NAMESPACE, shell);
                }
            }
            Ok(())
        })?;
        self.commit_control_plane_settings(candidate, None, None, false, false)
    }

    /// The installed profile after the active one (or after the queued
    /// switch target), in id order and wrapping around; the first profile
    /// when none is active. `None` when no other
    /// profile exists.
    pub(in crate::shell) fn next_profile_id(&self) -> Option<String> {
        let profiles = ProfilePaths::from_root_graph(&self.installed_module_graph_path())
            .and_then(|paths| paths.list())
            .inspect_err(|error| tracing::warn!("failed to list shell profiles: {error}"))
            .ok()?;
        next_in_cycle(&profiles, self.profile_cycle_origin())
    }

    pub(in crate::shell) fn apply_switch_profile(
        &mut self,
        profile_id: &str,
    ) -> VecDeque<SourcedRequest> {
        self.apply_switch_profile_with_ack(profile_id, None)
    }

    pub(in crate::shell) fn apply_switch_profile_with_ack(
        &mut self,
        profile_id: &str,
        profile_switch_ack: Option<super::types::IpcProfileSwitchResponseSender>,
    ) -> VecDeque<SourcedRequest> {
        self.switch_timeline = Some(super::timeline::PhaseTimeline::start(format!(
            "switch to {profile_id}"
        )));
        if let Some(queued) = self.queued_profile_switch.take() {
            self.supersede_profile_switch(&queued.profile_id, profile_id, queued.ack);
        }
        if self.profile_switch_must_wait() {
            tracing::info!(profile_id, "profile switch queued behind the transition in flight");
            self.queued_profile_switch = Some(QueuedProfileSwitch {
                profile_id: profile_id.to_string(),
                ack: profile_switch_ack,
            });
            return VecDeque::new();
        }
        if let Some((pending, ack)) = self.cancel_profile_candidate_load() {
            self.supersede_profile_switch(&pending, profile_id, ack);
        } else if let Some(pending) = self.pending_resource_preparation.take() {
            pending.resource_job.cancel();
            self.retire_profile_candidates();
            restore_module_config_if_present(pending.rollback);
            abort_package_transaction(pending.package_transaction, pending.package_rollback, self);
            self.supersede_profile_switch(
                &pending.profile_id,
                profile_id,
                pending.profile_switch_ack,
            );
        }
        self.begin_profile_activation_with_package_transaction_and_ack(
            profile_id,
            None,
            None,
            None,
            profile_switch_ack,
        )
    }

    /// A switch cannot start while a durable control-plane write, a prepared
    /// profile candidate or a provider switch is in flight; it waits for them
    /// in `queued_profile_switch`. Reading the candidate and preparing its
    /// resources are cancelled instead, stopping the candidate providers
    /// started with them.
    pub(in crate::shell) fn profile_switch_must_wait(&self) -> bool {
        self.pending_profile_write.is_some()
            || self.pending_control_plane_commit.is_some()
            || self.pending_profile_switch.is_some()
            || !self.pending_backend_runtimes.is_empty()
    }

    /// Start the latest queued switch once the transition it waited for has
    /// committed or aborted.
    pub(in crate::shell) fn start_queued_profile_switch(&mut self) -> VecDeque<SourcedRequest> {
        if self.queued_profile_switch.is_none() || self.profile_switch_must_wait() {
            return VecDeque::new();
        }
        let Some(queued) = self.queued_profile_switch.take() else {
            return VecDeque::new();
        };
        self.apply_switch_profile_with_ack(&queued.profile_id, queued.ack)
    }

    /// The profile a relative ("next") switch counts from: the queued target
    /// when one is waiting, so repeated requests keep advancing.
    fn profile_cycle_origin(&self) -> Option<&str> {
        self.queued_profile_switch
            .as_ref()
            .map(|queued| queued.profile_id.as_str())
            .or(self.active_profile_id.as_deref())
    }

    fn supersede_profile_switch(
        &mut self,
        profile_id: &str,
        superseded_by: &str,
        response: Option<super::types::IpcProfileSwitchResponseSender>,
    ) {
        self.composition_editor.rejected(profile_id);
        tracing::info!(profile_id, superseded_by, "profile switch superseded");
        if let Some(response) = response {
            let _ = response.send(super::types::IpcProfileSwitchResponse::Superseded {
                profile_id: profile_id.to_string(),
                generation: self.activation_generation,
                superseded_by: superseded_by.to_string(),
            });
        }
    }

    pub(in crate::shell) fn poll_pending_resource_preparation(
        &mut self,
    ) -> VecDeque<SourcedRequest> {
        let Some(pending) = self.pending_resource_preparation.take() else {
            return VecDeque::new();
        };
        let PendingResourcePreparation {
            profile_id,
            profile,
            graph,
            locale,
            settings,
            mut resource_job,
            launch,
            persist_active_profile,
            initial_active_profile,
            profile_authoring,
            rollback,
            package_transaction,
            package_rollback,
            profile_switch_ack,
        } = pending;
        let Some(result) = resource_job.try_wait() else {
            self.pending_resource_preparation = Some(PendingResourcePreparation {
                profile_id,
                profile,
                graph,
                locale,
                settings,
                resource_job,
                launch,
                persist_active_profile,
                initial_active_profile,
                profile_authoring,
                rollback,
                package_transaction,
                package_rollback,
                profile_switch_ack,
            });
            return VecDeque::new();
        };
        match result {
            Ok(resources)
                if resources
                    .resource_lease
                    .as_ref()
                    .is_some_and(mesh_core_resources::ResourcePreparationLease::is_current) =>
            {
                self.continue_profile_switch(
                    profile_id,
                    profile,
                    graph,
                    locale,
                    settings,
                    resources,
                    launch,
                    persist_active_profile,
                    initial_active_profile,
                    profile_authoring,
                    rollback,
                    package_transaction,
                    package_rollback,
                    profile_switch_ack,
                )
            }
            Ok(_) => {
                resource_job.retire();
                self.retire_profile_candidates();
                abort_package_transaction(package_transaction, package_rollback, self);
                if let Some(rollback) = rollback {
                    let _ = rollback.restore();
                }
                self.reject_profile_switch_with_ack(
                    &profile_id,
                    "candidate resources were superseded".into(),
                    profile_switch_ack,
                );
                VecDeque::new()
            }
            Err(error) => {
                resource_job.retire();
                self.retire_profile_candidates();
                abort_package_transaction(package_transaction, package_rollback, self);
                if let Some(rollback) = rollback {
                    let _ = rollback.restore();
                }
                self.reject_profile_switch_with_ack(
                    &profile_id,
                    format!("candidate resources are invalid: {error}"),
                    profile_switch_ack,
                );
                VecDeque::new()
            }
        }
    }

    fn continue_profile_switch(
        &mut self,
        profile_id: String,
        profile: ShellProfile,
        graph: InstalledModuleGraph,
        locale: LocaleEngine,
        settings: Arc<SettingsStore>,
        resources: super::discovery::PreparedResourceSnapshot,
        launch: CandidateLaunch,
        persist_active_profile: bool,
        initial_active_profile: Option<String>,
        profile_authoring: Option<serde_json::Value>,
        mut rollback: Option<crate::shell::module_config::ModuleConfigRollback>,
        mut package_transaction: Option<PackageTransaction>,
        mut package_rollback: Option<PackageRuntimeRollback>,
        mut profile_switch_ack: Option<super::types::IpcProfileSwitchResponseSender>,
    ) -> VecDeque<SourcedRequest> {
        macro_rules! reject_candidate {
            ($message:expr) => {{
                self.retire_profile_candidates();
                if let Some(rollback) = rollback.take() {
                    let _ = rollback.restore();
                }
                abort_package_transaction(
                    package_transaction.take(),
                    package_rollback.take(),
                    self,
                );
                self.reject_profile_switch_with_ack(
                    &profile_id,
                    $message.into(),
                    profile_switch_ack.take(),
                );
                return VecDeque::new();
            }};
        }
        self.mark_switch("resources prepared");
        let CandidateLaunch {
            interface_catalog,
            effective_capabilities,
            capability_failures,
            candidates,
            required_backends,
            prepared_theme,
        } = launch;
        // Surfaces still leaving from the previous switch must not count as
        // already mounted for this one.
        let handoff_effects = self.finish_profile_handoff();
        self.enqueue_effects(handoff_effects);
        // The candidate graph's manifests, not the running ones: a module.json
        // edit must reach the compiled catalog, grants and backend launches.
        let candidate_modules = super::discovery::graph_module_instances(&graph, &self.modules);
        self.record_capability_failure_diagnostics(&capability_failures);
        let previous_catalog = self.frontend_catalog.snapshot().catalog;
        let catalog = match FrontendCatalog::from_modules_reusing(
            &candidate_modules,
            Some(&graph),
            Some(&previous_catalog),
        ) {
            Ok(catalog) => catalog,
            Err(error) => {
                reject_candidate!(error.to_string());
            }
        };
        self.mark_switch("frontend catalog compiled");
        // Candidate components initialize before the catalog is published, so
        // their handle must already carry the candidate graph: it is what
        // resolves their declared Luau libraries.
        let temporary_catalog = FrontendCatalogHandle::default();
        temporary_catalog.replace_with_graph(catalog.clone(), None, &graph);
        let entries = catalog.mountable_roots();
        let mut profile = profile;
        if !persist_active_profile {
            for entry in catalog.top_level_surfaces() {
                let module_id = entry.compiled.manifest.package.id.clone();
                profile.roots.insert(
                    entry.compiled.surface_id().to_string(),
                    ProfileRootInstance {
                        module: module_id,
                        entrypoint: "main".into(),
                        active: Some(true),
                        surface: None,
                        role: None,
                    },
                );
            }
        }
        let desired_surfaces = profile
            .roots
            .iter()
            .filter(|(_, root)| root.is_active())
            .map(|(instance_id, _)| instance_id.clone())
            .collect::<HashSet<_>>();
        let root_modules = profile
            .roots
            .iter()
            .filter(|(_, root)| root.is_active())
            .map(|(instance_id, root)| (instance_id.clone(), root.module.clone()))
            .collect::<HashMap<_, _>>();
        if let Some((_, error)) = capability_failures
            .iter()
            .find(|(id, _)| root_modules.values().any(|root| root == id))
        {
            reject_candidate!(error.to_string());
        }
        let existing_surface_modules = self
            .components
            .iter()
            .map(|runtime| {
                (
                    runtime.surface_id.clone(),
                    runtime.component.id().to_string(),
                )
            })
            .collect::<HashMap<_, _>>();
        // A retained surface's script runtimes hold the grants they were
        // created with, so any change to a grant they may use re-mounts them.
        let retained_grants_changed =
            grants_changed(&self.effective_capabilities, &effective_capabilities);
        let mut prepared_frontends = Vec::new();
        let seeded_services = self.service_state_marks();
        for (instance_id, root) in profile.roots.iter().filter(|(_, root)| root.is_active()) {
            // A retained surface keeps the manifest it was built from, including
            // its `mesh.surface` placement, so a changed manifest re-mounts it.
            if !retained_grants_changed
                && existing_surface_modules
                    .get(instance_id)
                    .is_some_and(|module_id| module_id == &root.module)
                && !manifest_changed(&self.modules, &candidate_modules, &root.module)
            {
                continue;
            }
            if !entries.contains_key(&root.module)
                && self.skip_failed_frontend_root(&catalog, instance_id, &root.module)
            {
                continue;
            }
            let Some(entry) = entries.get(&root.module) else {
                reject_candidate!(format!(
                    "profile root {instance_id} has no mountable frontend or component entrypoint"
                ));
            };
            let mut component = FrontendSurfaceComponent::new(
                entry.compiled.clone(),
                entry.module_dir.clone(),
                temporary_catalog.clone(),
                interface_catalog.clone(),
                settings.clone(),
            )
            .with_effective_capabilities(effective_capabilities.clone())
            .with_instance_id(instance_id)
            .with_locale_snapshot(locale.snapshot())
            .with_deferred_declared_icon_diagnostics();
            let diagnostics = self
                .diagnostics
                .detached_instance(root.module.clone(), instance_id.clone());
            let origin = EffectOrigin {
                module_id: root.module.clone(),
                runtime_id: instance_id.clone(),
            };
            let mut requests = match component.mount(ComponentContext {
                component_id: root.module.clone(),
                surface_id: instance_id.clone(),
                diagnostics: diagnostics.clone(),
            }) {
                Ok(requests) => origin.attribute(requests).collect::<VecDeque<_>>(),
                Err(error) => {
                    reject_candidate!(error.to_string());
                }
            };
            if let Err(error) = component.locale_changed(&locale) {
                reject_candidate!(error.to_string());
            }
            match self.seed_frontend_services(&mut component) {
                Ok(next) => requests.extend(origin.attribute(next)),
                Err(error) => {
                    reject_candidate!(error.to_string());
                }
            }
            prepared_frontends.push(PreparedProfileFrontend {
                component,
                requests,
                diagnostics,
            });
        }

        self.mark_switch(&format!("{} frontends mounted", prepared_frontends.len()));
        let mut prepared_theme = prepared_theme;
        prepared_theme.engine.update_active(|active| {
            super::discovery::apply_font_registry_tokens(active, &resources.font_registry);
        });
        let desired_providers = candidates
            .iter()
            .map(|candidate| (candidate.interface.clone(), candidate.module_id.clone()))
            .collect::<HashMap<_, _>>();
        let plan = Arc::new(ActivationPlan {
            generation: self.activation_generation.saturating_add(1),
            profile_id: profile_id.clone(),
            profile_revision: persist_active_profile.then_some(profile.revision),
            graph,
            interface_catalog,
            locale,
            settings,
            resources,
            prepared_theme: Some(prepared_theme),
            catalog,
            effective_capabilities,
            capability_failures: capability_failures.into_iter().map(|(id, _)| id).collect(),
            desired_surfaces,
            root_modules,
            desired_providers,
        });
        let mut candidate_preview = CandidatePreview::from_plan(&plan, required_backends);
        if let Some(backends) = self.profile_candidates.as_ref() {
            for interface in backends.slots.keys() {
                if !backends.waiting.contains(interface) {
                    candidate_preview = candidate_preview.with_backend_ready(interface);
                }
            }
        }
        let pending = PendingProfileSwitch {
            plan,
            prepared_frontends,
            seeded_services,
            persist_active_profile,
            initial_active_profile,
            pointer: PointerWrite::Unsaved,
            profile_authoring,
            rollback: rollback.take(),
            package_transaction: package_transaction.take(),
            package_rollback: package_rollback.take(),
            profile_switch_ack: profile_switch_ack.take(),
        };
        self.candidate_preview = Some(Arc::new(candidate_preview));
        self.pending_profile_switch = Some(pending);
        // Readiness reported while this turn mounted is still queued, so a
        // provider still waiting is only adopted unready after the loop has
        // drained it.
        if self
            .profile_candidates
            .as_ref()
            .is_none_or(|backends| backends.waiting.is_empty())
        {
            return self.commit_pending_profile_switch();
        }
        tracing::info!(
            profile_id,
            "profile candidate prepared; waiting for backend readiness"
        );
        VecDeque::new()
    }

    pub(in crate::shell) fn handle_profile_backend_lifecycle_at_identity(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        status: BackendRuntimeStatus,
    ) -> bool {
        if !self.profile_candidate_is_pending_at_identity(interface, provider_id, identity) {
            return false;
        }
        let Some(backends) = self.profile_candidates.as_mut() else {
            return false;
        };
        let needs_initial_state =
            Self::service_requires_initial_state_in(&backends.interface_catalog, interface);
        let candidate_module_id = backends
            .slots
            .get(interface)
            .map(|slot| slot.provider_id.clone())
            .expect("profile candidate was checked above");
        let has_current_runtime = self.backend_runtimes.contains_key(interface);
        if status == BackendRuntimeStatus::Running {
            backends.started.insert(interface.to_string());
            if !needs_initial_state || backends.initial_states.contains_key(interface) {
                backends.waiting.remove(interface);
            }
            self.mark_switch(&format!(
                "candidate {interface} ({candidate_module_id}) running"
            ));
            self.mark_candidate_backend_ready(interface);
            let requests = self.commit_profile_switch_when_all_ready();
            self.enqueue_effects(requests);
        } else if matches!(
            status,
            BackendRuntimeStatus::InitFailed
                | BackendRuntimeStatus::Failed
                | BackendRuntimeStatus::Stopped
        ) {
            self.abort_profile_transition(format!(
                "provider {provider_id} failed to initialize for {interface}"
            ));
            if !has_current_runtime {
                self.update_module_runtime_lifecycle(
                    &candidate_module_id,
                    BackendRuntimeStatus::Failed,
                    "profile candidate failed to initialize",
                );
            }
        }
        true
    }

    pub(in crate::shell) fn capture_profile_backend_update_at_identity(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        event: &ServiceEvent,
    ) -> bool {
        if !self.profile_candidate_is_pending_at_identity(interface, provider_id, identity) {
            return false;
        }
        let Some((actual_provider_id, interface_catalog)) =
            self.profile_candidates.as_ref().and_then(|backends| {
                let slot = backends.slots.get(interface)?;
                Some((slot.provider_id.clone(), Arc::clone(&backends.interface_catalog)))
            })
        else {
            return false;
        };
        let ServiceEvent::Updated { payload, .. } = self.normalize_service_event(event.clone()) else {
            return true;
        };
        if !self.validate_service_state_shape_in(
            &interface_catalog,
            interface,
            &actual_provider_id,
            &payload,
        ) {
            let has_current_runtime = self.backend_runtimes.contains_key(interface);
            self.abort_profile_transition(format!(
                "provider {actual_provider_id} emitted an invalid initial service snapshot for {interface}"
            ));
            if !has_current_runtime {
                self.update_module_runtime_lifecycle(
                    &actual_provider_id,
                    BackendRuntimeStatus::Failed,
                    "provider emitted an invalid initial service snapshot",
                );
            }
            return true;
        }
        let Some(backends) = self.profile_candidates.as_mut() else {
            return true;
        };
        let first = backends
            .initial_states
            .insert(interface.to_string(), payload)
            .is_none();
        if backends.started.contains(interface) {
            backends.waiting.remove(interface);
        }
        if first {
            self.mark_switch(&format!(
                "candidate {interface} ({actual_provider_id}) snapshot"
            ));
        }
        let requests = self.commit_profile_switch_when_all_ready();
        self.enqueue_effects(requests);
        tracing::debug!(interface, provider_id, "buffered prepared profile snapshot");
        true
    }

    /// Commits the prepared switch once its frontends are mounted and every
    /// candidate provider is ready, or once [`CANDIDATE_READY_WAIT`] has passed
    /// since they started.
    pub(in crate::shell) fn commit_profile_switch_when_ready(
        &mut self,
    ) -> VecDeque<SourcedRequest> {
        if self.pending_profile_switch.is_none() {
            return VecDeque::new();
        }
        let ready = self.profile_candidates.as_ref().is_none_or(|backends| {
            backends.waiting.is_empty() || backends.started_at.elapsed() >= CANDIDATE_READY_WAIT
        });
        if !ready {
            return VecDeque::new();
        }
        self.commit_pending_profile_switch()
    }

    /// Commits the prepared switch only once every candidate provider is
    /// ready. Message handlers use this rather than the deadline, so a batch
    /// drained in one turn is fully counted before the loop adopts
    /// providers that are still starting.
    fn commit_profile_switch_when_all_ready(&mut self) -> VecDeque<SourcedRequest> {
        let ready = self.pending_profile_switch.is_some()
            && self
                .profile_candidates
                .as_ref()
                .is_none_or(|backends| backends.waiting.is_empty());
        if !ready {
            return VecDeque::new();
        }
        self.commit_pending_profile_switch()
    }

    /// When a prepared switch stops waiting for its candidate providers.
    pub(in crate::shell) fn profile_candidate_deadline(&self) -> Option<std::time::Instant> {
        self.pending_profile_switch.as_ref()?;
        if self.durable_write_pending() {
            return None;
        }
        let backends = self.profile_candidates.as_ref()?;
        (!backends.waiting.is_empty()).then(|| backends.started_at + CANDIDATE_READY_WAIT)
    }

    /// Whether the commit must wait for the active-profile pointer, starting
    /// its write if needed. The write syncs the file and its directory, which
    /// takes over a second on a busy disk, so a live shell does it on a
    /// worker and commits from [`Self::finish_profile_pointer_write`].
    /// Settings writes wait behind it like behind any durable write. Package
    /// activations write the pointer through their own journal instead.
    fn profile_pointer_write_pending(&mut self) -> bool {
        let Some(pending) = self.pending_profile_switch.as_ref() else {
            return false;
        };
        if !pending.persist_active_profile
            || pending.pointer == PointerWrite::Saved
            || pending.package_transaction.is_some()
            || pending.initial_active_profile.as_deref() == Some(&pending.plan.profile_id)
            || self.file_watcher_tx.is_none()
        {
            return false;
        }
        if self.durable_write_pending() {
            return true;
        }
        let expected = pending.initial_active_profile.clone();
        let profile_id = pending.plan.profile_id.clone();
        let Ok(paths) = ProfilePaths::from_root_graph(&self.installed_module_graph_path()) else {
            return false;
        };
        let started = self.start_profile_write(ProfileWriteOperation::ActiveProfile, move || {
            paths
                .set_active_if_current(expected.as_deref(), &profile_id)
                .map(DurableProfileWriteResult::ActiveProfile)
                .map_err(|error| error.to_string())
        });
        if started.is_ok()
            && let Some(pending) = self.pending_profile_switch.as_mut()
        {
            pending.pointer = PointerWrite::Writing;
            self.mark_candidate_backends_ready();
        }
        started.is_ok()
    }

    fn mark_candidate_backends_ready(&mut self) {
        let Some(backends) = self.profile_candidates.as_ref() else {
            return;
        };
        let label = format!(
            "{} of {} candidate backends ready",
            backends.slots.len() - backends.waiting.len(),
            backends.slots.len()
        );
        self.mark_switch(&label);
    }

    /// Commits the switch whose pointer is now durable, or aborts it when the
    /// pointer could not be written or another writer changed it.
    pub(in crate::shell) fn finish_profile_pointer_write(
        &mut self,
        result: Result<DurableProfileWriteResult, String>,
    ) -> VecDeque<SourcedRequest> {
        let Some(mut pending) = self
            .pending_profile_switch
            .take_if(|pending| pending.pointer == PointerWrite::Writing)
        else {
            return VecDeque::new();
        };
        let failure = match result {
            Ok(DurableProfileWriteResult::ActiveProfile(true)) => {
                pending.pointer = PointerWrite::Saved;
                self.pending_profile_switch = Some(pending);
                return self.commit_pending_profile_switch();
            }
            Ok(_) => {
                self.pending_graph_reconciliation = true;
                "active profile changed while preparing candidate".into()
            }
            Err(error) => error,
        };
        self.abort_profile_candidate(pending, failure);
        VecDeque::new()
    }

    fn commit_pending_profile_switch(&mut self) -> VecDeque<SourcedRequest> {
        if self.profile_pointer_write_pending() {
            return VecDeque::new();
        }
        let Some(mut pending) = self.pending_profile_switch.take() else {
            return VecDeque::new();
        };
        if pending.pointer != PointerWrite::Saved {
            self.mark_candidate_backends_ready();
        }
        let mut backends = self.profile_candidates.take();
        let plan = pending.plan.clone();
        let paths = match ProfilePaths::from_root_graph(&self.installed_module_graph_path()) {
            Ok(paths) => paths,
            Err(error) => {
                self.abort_profile_candidate(pending, error.to_string());
                return VecDeque::new();
            }
        };
        // Capture and update the durable active-profile pointer only for a
        // profile activation. Legacy graph activation uses this same commit
        // boundary but has no profile pointer to mutate.
        let current_active = match paths.active_profile_id() {
            Ok(current) => current,
            Err(error) => {
                self.abort_profile_candidate(pending, error.to_string());
                return VecDeque::new();
            }
        };
        let previous_active = pending.initial_active_profile.clone();
        let expected_active = if pending.pointer == PointerWrite::Saved {
            Some(&plan.profile_id)
        } else {
            previous_active.as_ref()
        };
        if current_active.as_ref() != expected_active {
            self.pending_graph_reconciliation = true;
            self.abort_profile_candidate(
                pending,
                "active profile changed while preparing candidate".into(),
            );
            return VecDeque::new();
        }
        if pending.persist_active_profile && current_active.as_deref() != Some(&plan.profile_id) {
            let result = match pending.package_transaction.as_mut() {
                Some(transaction) => transaction.set_active_profile_if_current(
                    &paths,
                    previous_active.as_deref(),
                    &plan.profile_id,
                ),
                None => paths.set_active_if_current(previous_active.as_deref(), &plan.profile_id),
            };
            match result {
                Ok(true) => {}
                Ok(false) => {
                    self.pending_graph_reconciliation = true;
                    self.abort_profile_candidate(
                        pending,
                        "active profile changed while preparing candidate".into(),
                    );
                    return VecDeque::new();
                }
                Err(error) => {
                    self.abort_profile_candidate(pending, error.to_string());
                    return VecDeque::new();
                }
            }
        }
        self.mark_switch("profile pointer saved");
        let outgoing_theme = Arc::new(self.theme.active().clone());
        let outgoing_icons = self.resource_snapshot.icon_registry.clone();
        if let Err(error) = self.commit_resource_snapshot_for_settings(
            &plan.resources,
            plan.settings.shell().icons.default_pack.clone(),
            false,
        ) {
            if pending.persist_active_profile
                && pending.package_transaction.is_none()
                && let Err(restore_error) = Self::restore_active_profile_if_current(
                    &paths,
                    &plan.profile_id,
                    previous_active.as_deref(),
                )
            {
                tracing::error!(
                    "failed to restore previous active-profile pointer after an aborted \
                     profile switch; the durable pointer may now name a profile the running \
                     shell never adopted: {restore_error}"
                );
            }
            self.abort_profile_candidate(pending, error.to_string());
            return VecDeque::new();
        }

        // The journal is the durable half of this activation. Commit it only
        // after every candidate is prepared and the active-profile pointer
        // has been updated, but before publishing any replacement runtime
        // objects. A crash after this point reopens the same committed graph;
        // every failure before it drops the transaction and restores disk.
        if let Some(package_transaction) = pending.package_transaction.take() {
            if let Err(error) = package_transaction.commit() {
                if pending.persist_active_profile
                    && let Err(restore_error) = Self::restore_active_profile_if_current(
                        &paths,
                        &plan.profile_id,
                        previous_active.as_deref(),
                    )
                {
                    tracing::error!(
                        "failed to restore previous active-profile pointer after package \
                         transaction abort; the durable pointer may now name a profile the \
                         running shell never adopted: {restore_error}"
                    );
                }
                self.abort_profile_candidate(pending, error.to_string());
                return VecDeque::new();
            }
        }

        self.mark_switch("resource snapshot adopted");
        let mut next_modules = super::discovery::graph_module_instances(&plan.graph, &self.modules);
        for module_id in plan.effective_capabilities.keys() {
            if self
                .diagnostics
                .resolve_lifecycle_error(module_id, "capability_resolution_failed")
                && next_modules
                    .get(module_id)
                    .is_some_and(|module| module.state == ModuleState::Errored)
                && let Some(fresh) =
                    super::discovery::graph_module_instances(&plan.graph, &HashMap::new())
                        .remove(module_id)
            {
                next_modules.insert(module_id.clone(), fresh);
            }
        }
        self.modules = next_modules;
        self.sync_module_graph_health(&plan.graph);
        self.mark_capability_failed_modules(plan.capability_failures.iter().map(String::as_str));
        self.diagnostics
            .resolve_lifecycle_error("@mesh/shell", "profile_switch_rejected");
        self.frontend_catalog
            .replace_with_graph(plan.catalog.clone(), None, &plan.graph);
        let mut mount_checks = Vec::new();
        for prepared in &mut pending.prepared_frontends {
            prepared
                .component
                .adopt_frontend_catalog(self.frontend_catalog.clone());
            if let Some(check) = prepared.component.take_deferred_declared_icon_check() {
                mount_checks.push(Box::new(move || check.run()) as Box<dyn FnOnce() + Send>);
            }
        }
        self.pending_mount_checks.extend(mount_checks);
        let (slots, started, initial_states) = match backends.take() {
            Some(backends) => (backends.slots, backends.started, backends.initial_states),
            None => Default::default(),
        };
        let initial_states = Arc::new(initial_states);
        // All fallible candidate work is complete. From this point on the
        // coordinator only swaps prepared values and retires old runtime
        // objects. The immutable ActiveSnapshot is published after those
        // swaps, before any newly committed state can emit follow-up work.
        self.interfaces
            .publish_snapshot(Arc::clone(&plan.interface_catalog));
        self.effective_capabilities = plan.effective_capabilities.clone();
        self.clear_candidate_preview(plan.generation);
        let prepared_surfaces = pending
            .prepared_frontends
            .iter()
            .map(|prepared| prepared.component.surface_id().to_string())
            .collect::<HashSet<_>>();
        let mut retired_effects = self.finish_profile_handoff();
        let mut handed_off = Vec::new();
        for index in (0..self.components.len()).rev() {
            // An instance on another output belongs to its root: it stays
            // with a retained root, goes with a re-mounted one (output
            // placement mounts the replacement's), and leaves with a dropped
            // one.
            let surface_id = self.components[index]
                .output_root
                .clone()
                .unwrap_or_else(|| self.components[index].surface_id.to_string());
            let surface_id = &surface_id;
            if self.components[index].output_root.is_some()
                && plan.desired_surfaces.contains(surface_id)
                && !prepared_surfaces.contains(surface_id)
            {
                continue;
            }
            if prepared_surfaces.contains(surface_id) {
                // The new instance takes this surface id, so it cannot overlap.
                retired_effects.extend(self.retire_component(index, "profile replacement"));
            } else if !plan.desired_surfaces.contains(surface_id) {
                handed_off.push(self.components[index].surface_id.clone());
                self.components[index].pinned_theme = Some(outgoing_theme.clone());
            }
        }
        if !handed_off.is_empty() {
            pin_outgoing_icon_modules(&outgoing_icons, &plan.resources.snapshot.icon_registry);
            self.profile_handoff = Some(ProfileHandoff {
                retiring: handed_off,
                incoming: prepared_surfaces,
                submitted: HashSet::new(),
                hide_by: std::time::Instant::now() + HANDOFF_PAINT_WAIT,
                retire_by: None,
            });
        }
        let mut requests = retired_effects;
        for mut prepared in pending.prepared_frontends {
            requests.extend(prepared.requests);
            self.diagnostics.attach(prepared.diagnostics);
            let origin = EffectOrigin {
                module_id: prepared.component.id().to_string(),
                runtime_id: prepared.component.surface_id().to_string(),
            };
            match self.seed_frontend_services_since(&mut prepared.component, &pending.seeded_services)
            {
                Ok(next) => requests.extend(origin.attribute(next)),
                Err(error) => tracing::warn!(
                    surface = prepared.component.surface_id(),
                    "failed to deliver service updates published during the profile switch: {error}"
                ),
            }
            self.register_mounted_component(Box::new(prepared.component));
        }
        self.mark_switch("frontend instances adopted");
        let mut prepared_states = Vec::new();

        let obsolete = self
            .backend_runtimes
            .keys()
            .filter(|interface| !plan.desired_providers.contains_key(*interface))
            .cloned()
            .collect::<Vec<_>>();
        for interface in obsolete {
            self.stop_backend_runtime(&interface);
        }
        for (interface, slot) in slots {
            let initial_state = initial_states.get(&interface).cloned();
            let provider_id = slot.provider_id.clone();
            let identity = *slot
                .identity
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *slot
                .event_provider_id
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = slot.provider_id.clone();
            self.backend_supervision.remove(&interface);
            self.replace_backend_runtime(interface.clone(), slot);
            if let Some(module) = self.modules.get_mut(&provider_id) {
                module.clear_quarantine();
            }
            // A provider adopted while still starting reports readiness, or
            // failure into supervised recovery, as the active runtime. The
            // status its predecessor left under the same module id would
            // otherwise be retagged to this incarnation and reject it.
            if !started.contains(&interface) {
                if let Some(providers) = self.backend_runtime_statuses.get_mut(&interface) {
                    if providers
                        .get(&provider_id)
                        .is_some_and(|entry| entry.identity != identity)
                    {
                        providers.remove(&provider_id);
                    }
                }
            } else {
                self.note_backend_running(&interface);
                self.record_backend_runtime_status_at_identity(
                    interface.clone(),
                    provider_id.clone(),
                    identity,
                    BackendRuntimeStatus::Running,
                    "backend runtime ready".to_string(),
                );
            }
            if let Some(payload) = initial_state {
                prepared_states.push((interface, provider_id, payload));
            }
        }
        self.mark_switch("providers adopted");
        self.retag_backend_runtimes_for_activation(plan.generation);

        let old_locale = self.settings.i18n.clone();
        let old_locale_catalog_revision = self.locale.catalog_snapshot().revision();
        let settings = mesh_core_config::resolve_shell_locale_settings(plan.settings.shell());
        // Every activation carries a prepared theme state. This is intentional
        // even when the selected id is unchanged: graph replacement can alter
        // descriptor modes, source content, ownership, or the catalog itself.
        let theme_changed = plan.prepared_theme.is_some();
        let prepared_theme = plan
            .prepared_theme
            .clone()
            .map(|prepared| (prepared.engine, prepared.watch));
        let locale_changed = old_locale.locale != settings.i18n.locale
            || old_locale.fallback_locale != settings.i18n.fallback_locale
            || old_locale.policy != settings.i18n.policy
            || old_locale_catalog_revision != plan.locale.catalog_snapshot().revision();
        let superseded_settings = self.control_plane_revision.shared > plan.settings.revision();
        let control_plane = super::runtime::ControlPlaneSettingsCommit {
            store: (*plan.settings).clone(),
            revision: DurableControlPlaneRevision::new(
                plan.settings.revision(),
                plan.profile_revision,
            ),
            profile_authoring: None,
        };
        // The settings, theme and locale states published below describe the
        // graph and profile being committed.
        self.installed_module_graph = Some(plan.graph.clone());
        self.graph_epoch += 1;
        self.composition_editor.activated(&plan.profile_id, pending.profile_authoring.as_ref());
        self.active_profile_authoring = pending
            .profile_authoring
            .take()
            .map(|value| (plan.profile_id.clone(), value));
        if pending.persist_active_profile {
            self.active_profile_id = Some(plan.profile_id.clone());
            self.composition_mode = ShellCompositionMode::ConfiguredProfile {
                id: plan.profile_id.clone(),
            };
        } else {
            self.active_profile_id = None;
            self.composition_mode = ShellCompositionMode::LegacyNoProfile;
        }

        match self.apply_control_plane_batch(
            control_plane,
            prepared_theme,
            Some(plan.locale.clone()),
            theme_changed,
            locale_changed,
        ) {
            Ok(effects) => requests.extend(effects),
            Err(error) => {
                tracing::warn!("profile control-plane refresh failed after commit: {error}");
                self.diagnostics.record_lifecycle_error(
                    "@mesh/shell",
                    "profile_post_commit_control_plane_refresh_failed",
                    format!(
                        "profile '{}' committed but its settings/theme/locale effect batch \
                         failed: {error}",
                        plan.profile_id
                    ),
                );
            }
        }

        // A settings write that landed after this candidate was read is on
        // disk but not in the snapshot just committed.
        if superseded_settings {
            self.settings_watch.modified_at = None;
            self.next_shell_settings_reload_check = std::time::Instant::now();
        }

        // Reconcile the active watch inputs after the graph and mounted
        // surfaces have been swapped. The resulting generation is part of the
        // same immutable snapshot exposed to observers.
        self.mark_switch("settings and theme published");
        self.reconcile_file_watcher();
        self.mark_switch("watch inputs reconciled");
        let providers = self
            .backend_runtimes
            .iter()
            .map(|(interface, slot)| {
                (
                    interface.clone(),
                    *slot
                        .identity
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                )
            })
            .collect::<HashMap<_, _>>();
        let presentation_generations = plan
            .desired_surfaces
            .iter()
            .map(|surface_id| (surface_id.clone(), plan.generation))
            .collect::<HashMap<_, _>>();
        self.activation_generation = plan.generation;
        self.active_snapshot = Some(Arc::new(ActiveSnapshot {
            generation: plan.generation,
            profile_id: pending
                .persist_active_profile
                .then(|| plan.profile_id.clone()),
            profile_revision: plan.profile_revision,
            plan: plan.clone(),
            initial_states: initial_states.clone(),
            settings: plan.settings.clone(),
            roots: Arc::new(plan.root_modules.clone()),
            providers: Arc::new(providers),
            frontend_catalog_revision: self.frontend_catalog.snapshot().version,
            settings_revision: plan.settings.revision(),
            theme_revision: self.theme.active_snapshot().revision,
            locale_revision: self.locale.revision(),
            resource_generation: plan.resources.generation,
            watch_generation: self.file_watch_set.generation,
            presentation_generations: Arc::new(presentation_generations),
        }));
        if let Some(response) = pending.profile_switch_ack.take() {
            let _ = response.send(super::types::IpcProfileSwitchResponse::Committed {
                profile_id: plan.profile_id.clone(),
                generation: plan.generation,
            });
        }
        for (interface, provider_id, payload) in prepared_states {
            let event = ServiceEvent::Updated {
                service: interface,
                source_module: provider_id,
                payload,
            };
            if self.record_shell_service_state(&event) {
                match self.deliver_service_event(&event) {
                    Ok(next) => requests.extend(next),
                    Err(error) => {
                        tracing::warn!("failed to deliver prepared profile service state: {error}")
                    }
                }
            }
        }
        self.mark_switch("provider snapshots delivered");
        if let Ok(next) = self.sync_composition_service_state() {
            requests.extend(next);
        }
        match self.sync_packages_service_state() {
            Ok(next) => requests.extend(next),
            Err(error) => tracing::warn!("failed to publish package state: {error}"),
        }
        self.mark_switch("profile details published");
        self.sync_frontend_catalog_components();
        self.refresh_backend_ambient_context();
        tracing::info!(profile_id = plan.profile_id, "switched shell profile live");
        // The compositor cannot receive a frame until this synchronous
        // commit returns. Decoding the backdrop must not spend its timeout.
        if let Some(handoff) = self.profile_handoff.as_mut() {
            handoff.hide_by = std::time::Instant::now() + HANDOFF_PAINT_WAIT;
        }
        self.mark_switch("committed");
        requests
    }

    pub(in crate::shell) fn note_profile_frame(&mut self, index: usize) {
        let Some(handoff) = self.profile_handoff.as_mut() else { return };
        let runtime = &self.components[index];
        let root = runtime.output_root.as_ref().unwrap_or(&runtime.surface_id);
        if handoff.awaiting_incoming_paint()
            && handoff.incoming.contains(root)
            && handoff.submitted.insert(runtime.surface_id.clone())
        {
            self.mark_switch(&format!("submitted {}", runtime.surface_id));
        }
    }

    /// Advances the hand-off from the previous profile's surfaces; see
    /// [`ProfileHandoff`].
    pub(in crate::shell) fn advance_profile_handoff(&mut self) -> VecDeque<SourcedRequest> {
        let Some(handoff) = self.profile_handoff.as_ref() else {
            return VecDeque::new();
        };
        let now = std::time::Instant::now();
        let mut requests = VecDeque::new();
        match handoff.retire_by {
            None => {
                let incoming_painted = self.components.iter().all(|runtime| {
                    let root = runtime.output_root.as_ref().unwrap_or(&runtime.surface_id);
                    !handoff.incoming.contains(root)
                        || !self.surface_is_effectively_visible(&runtime.surface_id)
                        || handoff.submitted.contains(&runtime.surface_id)
                });
                if !incoming_painted && now < handoff.hide_by {
                    return requests;
                }
                let retiring = handoff.retiring.clone();
                self.mark_switch(if incoming_painted {
                    "incoming surfaces painted"
                } else {
                    "incoming paint deadline reached"
                });
                if self.settings.motion.reduced {
                    requests.extend(self.finish_profile_handoff());
                    if let Some(mut timeline) = self.switch_timeline.take() {
                        timeline.mark("previous profile retired");
                    }
                    return requests;
                }
                for surface_id in retiring {
                    if !self.surface_is_effectively_visible(&surface_id) {
                        continue;
                    }
                    // Fade through the platform's `.mesh-profile-exiting` rule
                    // even when the module's root has no exit transition.
                    if let Some(runtime) = self
                        .components
                        .iter_mut()
                        .find(|runtime| runtime.surface_id == surface_id)
                    {
                        runtime.component.set_keyboard_mode_override(None);
                        runtime.component.set_profile_exiting();
                        runtime.component.set_surface_exiting(true);
                    }
                    if self.keyboard_focus_surface.as_deref() == Some(surface_id.as_str()) {
                        self.keyboard_focus_surface = None;
                    }
                    let until = now + HANDOFF_FADE;
                    self.core
                        .surfaces
                        .entry(surface_id)
                        .and_modify(|state| {
                            state.visible = true;
                            state.closing_until = Some(until);
                        })
                        .or_insert(super::types::SurfaceState {
                            visible: true,
                            closing_until: Some(until),
                        });
                }
                if let Some(handoff) = self.profile_handoff.as_mut() {
                    handoff.retire_by = Some(now + HANDOFF_EXIT_WAIT);
                }
            }
            Some(retire_by) => {
                let closing = handoff.retiring.iter().any(|surface_id| {
                    self.core
                        .surfaces
                        .get(surface_id)
                        .is_some_and(|state| state.visible || state.closing_until.is_some())
                });
                if !closing || now >= retire_by {
                    requests.extend(self.finish_profile_handoff());
                    if let Some(mut timeline) = self.switch_timeline.take() {
                        timeline.mark("previous profile retired");
                    }
                }
            }
        }
        requests
    }

    /// When the hand-off next needs a turn, if one is running.
    pub(in crate::shell) fn profile_handoff_deadline(&self) -> Option<std::time::Instant> {
        self.profile_handoff
            .as_ref()
            .map(|handoff| handoff.retire_by.unwrap_or(handoff.hide_by))
    }

    /// Retires every surface still waiting in a hand-off.
    pub(in crate::shell) fn finish_profile_handoff(&mut self) -> VecDeque<SourcedRequest> {
        let Some(handoff) = self.profile_handoff.take() else {
            return VecDeque::new();
        };
        mesh_core_icon::clear_module_registry_pins();
        let mut requests = VecDeque::new();
        for surface_id in handoff.retiring {
            if let Some(index) = self
                .components
                .iter()
                .position(|runtime| runtime.surface_id == surface_id)
            {
                requests.extend(self.retire_component(index, "profile replacement"));
            }
        }
        requests
    }

    /// Aborts the transition in flight, prepared or still preparing resources.
    pub(in crate::shell) fn abort_profile_transition(&mut self, message: String) {
        if let Some(pending) = self.pending_profile_switch.take() {
            self.abort_profile_candidate(pending, message);
        } else if let Some((profile_id, ack)) = self.cancel_profile_candidate_load() {
            self.reject_profile_switch_with_ack(&profile_id, message, ack);
        } else if let Some(pending) = self.pending_resource_preparation.take() {
            pending.resource_job.cancel();
            self.retire_profile_candidates();
            restore_module_config_if_present(pending.rollback);
            abort_package_transaction(pending.package_transaction, pending.package_rollback, self);
            self.reject_profile_switch_with_ack(
                &pending.profile_id,
                message,
                pending.profile_switch_ack,
            );
        }
    }

    /// Stops the providers started for a transition that will not commit.
    pub(in crate::shell) fn retire_profile_candidates(&mut self) {
        self.candidate_backdrop = None;
        if let Some(backends) = self.profile_candidates.take() {
            for slot in backends.slots.into_values() {
                self.retire_backend_runtime_slot(slot);
            }
        }
    }

    pub(in crate::shell) fn abort_profile_candidate(
        &mut self,
        pending: PendingProfileSwitch,
        message: String,
    ) {
        let profile_id = pending.plan.profile_id.clone();
        let response = pending.profile_switch_ack;
        if pending.pointer == PointerWrite::Writing
            && let Ok(paths) = ProfilePaths::from_root_graph(&self.installed_module_graph_path())
            && let Some(write) = self.pending_profile_write.as_mut()
        {
            write.restore_pointer = Some(PointerRestore {
                paths,
                candidate: profile_id.clone(),
                previous: pending.initial_active_profile,
            });
        }
        self.clear_candidate_preview(pending.plan.generation);
        if let Some(lease) = pending.plan.resources.resource_lease.as_ref() {
            lease.retire();
        }
        self.retire_profile_candidates();
        restore_module_config_if_present(pending.rollback);
        abort_package_transaction(pending.package_transaction, pending.package_rollback, self);
        self.reject_profile_switch_with_ack(&profile_id, message, response);
    }

    fn restore_active_profile_if_current(
        paths: &ProfilePaths,
        candidate_profile_id: &str,
        previous_profile_id: Option<&str>,
    ) -> Result<(), String> {
        let current = paths
            .active_profile_id()
            .map_err(|error| error.to_string())?;
        if current.as_deref() == previous_profile_id {
            return Ok(());
        }
        match current {
            Some(current) if current == candidate_profile_id => paths
                .restore_active(previous_profile_id)
                .map_err(|error| error.to_string()),
            Some(current) => Err(format!(
                "active profile pointer changed to '{current}' during recovery; refusing to overwrite it"
            )),
            None => Err(
                "active profile pointer disappeared during recovery; refusing to overwrite it"
                    .into(),
            ),
        }
    }

    fn reject_profile_switch(&mut self, profile_id: &str, message: String) {
        self.composition_editor.rejected(profile_id);
        tracing::warn!(profile_id, "profile switch rejected: {message}");
        self.diagnostics.record_lifecycle_error(
            "@mesh/shell",
            "profile_switch_rejected",
            format!("profile {profile_id}: {message}"),
        );
    }

    fn reject_profile_switch_with_ack(
        &mut self,
        profile_id: &str,
        message: String,
        response: Option<super::types::IpcProfileSwitchResponseSender>,
    ) {
        self.reject_profile_switch(profile_id, message.clone());
        if let Some(response) = response {
            let _ = response.send(super::types::IpcProfileSwitchResponse::Rejected {
                profile_id: profile_id.to_string(),
                generation: self.activation_generation,
                reason: message,
            });
        }
    }
}

/// Whether two provider settings agree on everything but the shell's ambient
/// context.
fn same_authored_settings(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    let fields = |settings| {
        serde_json::Value::as_object(settings)
            .into_iter()
            .flatten()
            .filter(|(name, _)| *name != "__shell")
    };
    fields(left).eq(fields(right))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RootEdit {
    instance: String,
    active: bool,
    anchor: Option<String>,
}

fn apply_root_changes(
    profile: &mut ShellProfile,
    graph: &InstalledModuleGraph,
    changes: Vec<RootEdit>,
) -> Result<(), ShellRunError> {
    if changes.is_empty() || changes.len() > 128 {
        return Err(ShellRunError::Package(
            "expected 1 to 128 root edits".into(),
        ));
    }
    let inherited = mesh_core_module::package::inherited_roots(
        profile,
        graph.modules().into_iter().map(|node| &*node.manifest),
    )?;
    let mut seen = HashSet::new();
    for RootEdit {
        instance,
        active,
        anchor,
    } in changes
    {
        let (module, _) = instance
            .rsplit_once('#')
            .ok_or_else(|| ShellRunError::Package(format!("invalid instance {instance}")))?;
        if !seen.insert(instance.clone())
            || !graph
                .module(module)
                .is_some_and(|m| m.kind.is_mountable_root())
        {
            return Err(ShellRunError::Package(format!(
                "invalid or duplicate UI root {instance}"
            )));
        }
        if !active {
            if anchor.is_some() {
                return Err(ShellRunError::Package("cannot place a removed root".into()));
            }
            if inherited.contains_key(&instance) {
                profile.set_root_active(&instance, false, &inherited)?;
            } else if profile.roots.remove(&instance).is_none() {
                return Err(ShellRunError::Package(format!("unknown root {instance}")));
            } else {
                profile.node_slots.remove(&instance);
            }
            continue;
        }
        let root = profile
            .roots
            .entry(instance.clone())
            .or_insert_with(|| ProfileRootInstance {
                module: module.to_owned(),
                entrypoint: "main".into(),
                active: None,
                surface: None,
                role: None,
            });
        root.active = Some(true);
        if let Some(edge) = anchor {
            let edge = mesh_core_module::manifest::canonical_surface_edge(&edge)
                .ok_or_else(|| ShellRunError::Package(format!("invalid anchor for {instance}")))?;
            root.surface.get_or_insert_default().anchor = Some(edge.to_owned());
        }
    }
    Ok(())
}

fn apply_slot_changes(
    profile: &mut ShellProfile,
    edits: Vec<(String, String, Option<serde_json::Value>)>,
) -> Result<(), ShellRunError> {
    if edits.is_empty() {
        return Err(ShellRunError::Package(
            "invalid_node_slots: no slot edits".into(),
        ));
    }
    let mut edited = HashSet::new();
    for (root_instance, slot, nodes) in edits {
        if !edited.insert((root_instance.clone(), slot.clone())) {
            return Err(ShellRunError::Package(format!(
                "invalid_node_slots: {root_instance}:{slot} is edited twice"
            )));
        }
        match nodes {
            Some(nodes) => {
                let nodes: Vec<ComponentPlacement> =
                    serde_json::from_value(nodes).map_err(|error| {
                        ShellRunError::Package(format!("invalid_node_props: {error}"))
                    })?;
                profile
                    .node_slots
                    .entry(root_instance)
                    .or_default()
                    .insert(slot, NodeSlotOverride { nodes });
            }
            None => {
                if let Some(slots) = profile.node_slots.get_mut(&root_instance) {
                    slots.remove(&slot);
                    if slots.is_empty() {
                        profile.node_slots.remove(&root_instance);
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn profile_generation(
    profile: &mesh_core_module::package::ShellProfile,
) -> Result<String, ShellRunError> {
    let bytes = serde_json::to_vec(profile).map_err(|error| {
        ShellRunError::Package(format!("profile serialization failed: {error}"))
    })?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(format!("{:016x}", hasher.finish()))
}

fn customizable_slots(
    component: &mesh_core_component::ComponentFile,
) -> Vec<&mesh_core_component::template::SlotNode> {
    fn visit<'a>(
        nodes: &'a [mesh_core_component::template::TemplateNode],
        out: &mut Vec<&'a mesh_core_component::template::SlotNode>,
    ) {
        use mesh_core_component::template::TemplateNode;
        for node in nodes {
            match node {
                TemplateNode::Slot(slot) if slot.customizable => out.push(slot),
                TemplateNode::Slot(slot) => visit(&slot.children, out),
                TemplateNode::Element(node) => visit(&node.children, out),
                TemplateNode::Component(node) => visit(&node.children, out),
                TemplateNode::If(node) => {
                    visit(&node.then_children, out);
                    visit(&node.else_children, out);
                }
                TemplateNode::For(node) => visit(&node.children, out),
                _ => {}
            }
        }
    }
    let mut slots = Vec::new();
    if let Some(template) = &component.template {
        visit(&template.root, &mut slots);
    }
    slots
}

fn update_module_prop_override(
    namespace: &mut serde_json::Value,
    instance_id: Option<&str>,
    prop: &str,
    value: Option<serde_json::Value>,
) {
    if !namespace.is_object() {
        *namespace = serde_json::json!({});
    }
    let namespace_object = namespace.as_object_mut().expect("object established above");
    let props = namespace_object
        .entry("props".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !props.is_object() {
        *props = serde_json::json!({});
    }
    let props_object = props.as_object_mut().expect("object established above");
    if let Some(instance_id) = instance_id {
        let instances = props_object
            .entry("instances".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !instances.is_object() {
            *instances = serde_json::json!({});
        }
        let instances_object = instances.as_object_mut().expect("object established above");
        let instance = instances_object
            .entry(instance_id.to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !instance.is_object() {
            *instance = serde_json::json!({});
        }
        let instance_object = instance.as_object_mut().expect("object established above");
        match value {
            Some(value) => {
                instance_object.insert(prop.to_string(), value);
            }
            None => {
                instance_object.remove(prop);
            }
        }
        if instance_object.is_empty() {
            instances_object.remove(instance_id);
        }
        if instances_object.is_empty() {
            props_object.remove("instances");
        }
    } else {
        let global = props_object
            .entry("global".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !global.is_object() {
            *global = serde_json::json!({});
        }
        let global_object = global.as_object_mut().expect("object established above");
        match value {
            Some(value) => {
                global_object.insert(prop.to_string(), value);
            }
            None => {
                global_object.remove(prop);
            }
        }
        if global_object.is_empty() {
            props_object.remove("global");
        }
    }
    if props_object.is_empty() {
        namespace_object.remove("props");
    }
}

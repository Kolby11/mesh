use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use mesh_core_diagnostics::{DiagnosticCategory, DiagnosticSourceSpan};
use mesh_core_frontend::{
    CompiledFrontendModule, CompiledFrontendRevision, FrontendDiagnosticCategory,
    compile_frontend_entrypoint, compile_frontend_module,
};
use mesh_core_module::Manifest;
use mesh_core_module::ModuleType;
use mesh_core_module::lifecycle::ModuleInstance;
use mesh_core_module::package::{InstalledModuleGraph, NodeSlotOverride};
use rayon::prelude::*;

use crate::slot_props_fingerprint;
use crate::{
    FrontendCatalogError, compiled_interface_imports, validate_interface_import_declarations,
};

#[derive(Debug, Clone, Default)]
pub struct FrontendCatalog {
    pub modules: HashMap<String, FrontendCatalogEntry>,
    pub dependency_forks: std::collections::BTreeMap<String, String>,
    /// Source/indexing failures are kept with the catalog generation instead
    /// of aborting unrelated module compilation. The shell reports these as
    /// scoped diagnostics while graph construction remains authoritative.
    pub diagnostics: Vec<FrontendCatalogDiagnostic>,
    /// Contributions each host renders, keyed by
    /// [`extension_point_key`]`(host module id, point contract name)`.
    ///
    /// The core matches hosts to contributions by contract only; no module id
    /// appears in this file.
    pub extension_point_contributions: HashMap<String, Vec<ResolvedExtensionPointContribution>>,
    /// Compiled contribution components, keyed by [`contribution_entry_key`].
    /// Each is an alternate root of its *contributing* module, so it runs with
    /// that module's VM, capabilities, and settings namespace.
    pub extension_point_entries: HashMap<String, SharedCompiledFrontendModule>,
    /// Sparse effective placement overrides, keyed by root instance then slot.
    pub node_slot_placements:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, NodeSlotOverride>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontendCatalogDiagnostic {
    pub module_id: String,
    pub contribution_id: Option<String>,
    pub source_path: PathBuf,
    pub source_file: Option<PathBuf>,
    pub category: DiagnosticCategory,
    pub source_span: Option<DiagnosticSourceSpan>,
    pub message: String,
}

impl FrontendCatalogDiagnostic {
    fn module(module_id: &str, source_path: PathBuf, error: &FrontendCatalogError) -> Self {
        let (category, source_file, source_span) = diagnostic_metadata(error);
        Self {
            module_id: module_id.to_string(),
            contribution_id: None,
            source_path,
            source_file,
            category,
            source_span,
            message: error.to_string(),
        }
    }

    fn contribution(
        module_id: &str,
        contribution_id: &str,
        source_path: PathBuf,
        error: &FrontendCatalogError,
    ) -> Self {
        let (category, source_file, source_span) = diagnostic_metadata(error);
        Self {
            module_id: module_id.to_string(),
            contribution_id: Some(contribution_id.to_string()),
            source_path,
            source_file,
            category,
            source_span,
            message: error.to_string(),
        }
    }
}

fn diagnostic_metadata(
    error: &FrontendCatalogError,
) -> (
    DiagnosticCategory,
    Option<PathBuf>,
    Option<DiagnosticSourceSpan>,
) {
    match error {
        FrontendCatalogError::FrontendCompile { source, .. } => (
            frontend_diagnostic_category(source.category()),
            source.source_path().map(Path::to_path_buf),
            source
                .source_span()
                .map(|span| DiagnosticSourceSpan::new(span.start, span.end)),
        ),
        FrontendCatalogError::FrontendComposition { .. } => {
            (DiagnosticCategory::Validation, None, None)
        }
        FrontendCatalogError::RuntimeHeld { .. } => (DiagnosticCategory::Compatibility, None, None),
    }
}

fn frontend_diagnostic_category(category: FrontendDiagnosticCategory) -> DiagnosticCategory {
    match category {
        FrontendDiagnosticCategory::Module => DiagnosticCategory::Compilation,
        FrontendDiagnosticCategory::Source => DiagnosticCategory::Source,
        FrontendDiagnosticCategory::Syntax => DiagnosticCategory::Parse,
        FrontendDiagnosticCategory::Template => DiagnosticCategory::Template,
        FrontendDiagnosticCategory::Style => DiagnosticCategory::Style,
        FrontendDiagnosticCategory::Props => DiagnosticCategory::Props,
        FrontendDiagnosticCategory::Semantics => DiagnosticCategory::Semantics,
        FrontendDiagnosticCategory::I18n => DiagnosticCategory::I18n,
        FrontendDiagnosticCategory::Import => DiagnosticCategory::Import,
        FrontendDiagnosticCategory::Validation => DiagnosticCategory::Validation,
    }
}

/// Index key for the contributions one host renders at one extension point.
pub fn extension_point_key(host_module_id: &str, point: &str) -> String {
    format!("{host_module_id}\u{1}{point}")
}

/// Index key for one contribution's compiled component.
pub fn contribution_entry_key(source_module_id: &str, contribution_id: &str) -> String {
    format!("{source_module_id}\u{1}{contribution_id}")
}

fn validate_placement_props(
    reference: &str,
    props: &serde_json::Map<String, serde_json::Value>,
    compiled: &CompiledFrontendModule,
) -> Result<(), FrontendCatalogError> {
    validate_compiled_props(reference, props, compiled, "invalid_node_props")
        .map_err(|message| FrontendCatalogError::FrontendComposition { message })
}

fn validate_contribution_props(
    reference: &str,
    props: &serde_json::Map<String, serde_json::Value>,
    compiled: &CompiledFrontendModule,
) -> Result<(), String> {
    validate_compiled_props(reference, props, compiled, "invalid_contribution_props")
}

fn validate_compiled_props(
    reference: &str,
    props: &serde_json::Map<String, serde_json::Value>,
    compiled: &CompiledFrontendModule,
    diagnostic: &str,
) -> Result<(), String> {
    let public_props = compiled.public_prop_schema();
    let raw_props = compiled
        .component
        .props
        .as_ref()
        .map(|block| block.props.as_slice())
        .unwrap_or_default();
    for (name, value) in props {
        let definition = public_props
            .iter()
            .find(|definition| definition.name == *name);
        if let Some(definition) = definition {
            let value = mesh_core_component::json_to_prop_value_ref(value).map_err(|_| {
                format!("{diagnostic}: contribution '{reference}' prop '{name}' must be scalar")
            })?;
            mesh_core_component::validate_prop_value(definition, &value)
                .map_err(|error| format!("{diagnostic}: {error}"))?;
            continue;
        }

        if raw_props
            .iter()
            .any(|definition| definition.name == *name && !definition.expose)
        {
            return Err(format!(
                "{diagnostic}: contribution '{reference}' prop '{name}' is private"
            ));
        }
        return Err(format!(
            "{diagnostic}: contribution '{reference}' has no public prop '{name}'"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct FrontendCatalogEntry {
    pub module_dir: PathBuf,
    /// The immutable compiled source is shared by every surface instance and
    /// catalog generation that still references it. A source reload replaces
    /// this pointer atomically with the next catalog snapshot.
    pub compiled: SharedCompiledFrontendModule,
}

fn manifest_fingerprint(manifest: &mesh_core_module::Manifest) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // A manifest is normalized before it reaches the shell and always
    // serializable. Hash its canonical data instead of relying on pointer or
    // `Debug` identity, so edits to entrypoints/import declarations invalidate
    // the cached compilation.
    serde_json::to_vec(manifest)
        .expect("normalized module manifests serialize")
        .hash(&mut hasher);
    hasher.finish()
}

fn source_fingerprint(paths: &[PathBuf]) -> Option<u64> {
    let mut paths = paths.to_vec();
    paths.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for path in paths {
        path.hash(&mut hasher);
        let metadata = std::fs::symlink_metadata(&path).ok()?;
        if metadata.file_type().is_symlink() {
            return None;
        }
        std::fs::read(&path).ok()?.hash(&mut hasher);
    }
    Some(hasher.finish())
}

fn compile_catalog_entry_from_parts(
    module_id: &str,
    manifest: &Manifest,
    module_dir: &Path,
) -> Result<FrontendCatalogEntry, FrontendCatalogError> {
    let mut compiled = compile_frontend_module(manifest, module_dir).map_err(|source| {
        FrontendCatalogError::FrontendCompile {
            module_id: module_id.to_string(),
            source,
        }
    })?;
    validate_interface_import_declarations(module_id, &compiled, manifest)?;
    // Contributions are indexed independently below, but their entry files
    // still belong to the host's watch set. This lets a later source edit
    // retry a contribution that was previously rejected without reparsing the
    // whole graph or silently losing hot reload coverage.
    for contributions in manifest.extension_point_contributions.values() {
        for contribution in contributions {
            if let Ok(path) = mesh_core_module::package::resolve_contained_module_file(
                module_dir,
                &contribution.entry,
                "frontend contribution entry",
            ) {
                if !compiled.watched_paths.contains(&path) {
                    if let Ok(bytes) = std::fs::read(&path) {
                        compiled.source_bytes.insert(path.clone(), bytes);
                    }
                    compiled.watched_paths.push(path);
                }
            }
        }
    }
    Ok(FrontendCatalogEntry {
        module_dir: module_dir.to_path_buf(),
        compiled: compiled.into(),
    })
}

fn compile_catalog_entry(
    module_id: &str,
    module: &ModuleInstance,
) -> Result<FrontendCatalogEntry, FrontendCatalogError> {
    compile_catalog_entry_from_parts(module_id, &module.manifest, &module.path)
}

/// Compile one extension point contribution as an alternate root of its
/// contributing module.
fn compile_contribution_entry(
    module_id: &str,
    module: &ModuleInstance,
    entry: &str,
) -> Result<SharedCompiledFrontendModule, FrontendCatalogError> {
    compile_contribution_entry_from_parts(module_id, &module.manifest, &module.path, entry)
}

fn compile_contribution_entry_from_parts(
    module_id: &str,
    manifest: &Manifest,
    module_dir: &Path,
    entry: &str,
) -> Result<SharedCompiledFrontendModule, FrontendCatalogError> {
    let compiled = compile_frontend_entrypoint(manifest, module_dir, entry).map_err(|source| {
        FrontendCatalogError::FrontendCompile {
            module_id: module_id.to_string(),
            source,
        }
    })?;
    validate_interface_import_declarations(module_id, &compiled, manifest)?;
    Ok(compiled.into())
}

/// Source reloads do not rebuild the installed graph. Keep their compiler
/// boundary aligned with graph-backed catalog construction by still enforcing
/// that every interface imported by a root is declared by its owning module.
/// Availability and provider/version compatibility remain graph validation
/// responsibilities; the graph has already validated the unchanged manifest
/// before this source-only path is entered.
/// Copy-on-write handle for a compiled frontend module.
///
/// Production code treats compiled source as immutable and cloning this handle
/// only increments an `Arc` count. `DerefMut` is deliberately copy-on-write to
/// retain the concise fixture setup used by component tests.
#[derive(Debug, Clone)]
pub struct SharedCompiledFrontendModule {
    compiled: CompiledFrontendRevision,
    /// Captured when the immutable compilation was created. A graph rebuild
    /// compares it with the current files before retaining this snapshot.
    source_fingerprint: Option<u64>,
}

impl From<CompiledFrontendModule> for SharedCompiledFrontendModule {
    fn from(compiled: CompiledFrontendModule) -> Self {
        let source_fingerprint = (|| {
            if compiled.watched_paths.len() != compiled.source_bytes.len() {
                return None;
            }
            let mut paths = compiled.watched_paths.clone();
            paths.sort();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for path in paths {
                path.hash(&mut hasher);
                compiled.source_bytes.get(&path)?.hash(&mut hasher);
            }
            Some(hasher.finish())
        })();
        Self {
            compiled: CompiledFrontendRevision::from_module(compiled),
            source_fingerprint,
        }
    }
}

impl Deref for SharedCompiledFrontendModule {
    type Target = CompiledFrontendModule;

    fn deref(&self) -> &Self::Target {
        self.compiled.as_module()
    }
}

impl DerefMut for SharedCompiledFrontendModule {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.compiled.make_mut()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedExtensionPointContribution {
    pub source_module_id: String,
    pub contribution_id: String,
    pub order: i64,
    pub props_fingerprint: u64,
    pub props: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct FrontendCatalogHandle {
    state: Arc<RwLock<FrontendCatalogState>>,
}

#[derive(Debug, Clone)]
pub struct FrontendCatalogState {
    pub version: u64,
    pub catalog: Arc<FrontendCatalog>,
    pub changed_modules: Arc<HashSet<String>>,
    pub affected_modules: Arc<HashSet<String>>,
    /// The graph used to validate source-only reloads. Keeping it in the
    /// published state prevents a reload from validating against a different
    /// graph generation than the catalog it replaces.
    pub validation_graph: Option<Arc<InstalledModuleGraph>>,
}

impl Default for FrontendCatalogHandle {
    fn default() -> Self {
        Self::from(FrontendCatalog::default())
    }
}

impl From<FrontendCatalog> for FrontendCatalogHandle {
    fn from(catalog: FrontendCatalog) -> Self {
        Self::from(Arc::new(catalog))
    }
}

impl From<Arc<FrontendCatalog>> for FrontendCatalogHandle {
    fn from(catalog: Arc<FrontendCatalog>) -> Self {
        Self {
            state: Arc::new(RwLock::new(FrontendCatalogState {
                version: 0,
                catalog,
                changed_modules: Arc::new(HashSet::new()),
                affected_modules: Arc::new(HashSet::new()),
                validation_graph: None,
            })),
        }
    }
}

impl FrontendCatalogHandle {
    pub fn snapshot(&self) -> FrontendCatalogState {
        self.state.read().unwrap().clone()
    }

    /// Atomically publish one catalog generation. The returned state can be
    /// restored if the caller fails before any component adopts the update.
    pub fn replace(
        &self,
        catalog: FrontendCatalog,
        changed_module: Option<&str>,
    ) -> FrontendCatalogState {
        self.publish(catalog, changed_module, None)
    }

    /// Publish a catalog together with the graph that authorized its
    /// interface imports. Graph-backed replacements use this as one state
    /// transition so later source-only reloads retain the same validation
    /// context.
    pub fn replace_with_graph(
        &self,
        catalog: FrontendCatalog,
        changed_module: Option<&str>,
        graph: &InstalledModuleGraph,
    ) -> FrontendCatalogState {
        self.publish(catalog, changed_module, Some(Arc::new(graph.clone())))
    }

    /// Validate later source reloads against `graph` while keeping the
    /// published catalog. For a graph commit that activates nothing but
    /// changes which modules are held for a newer runtime.
    pub fn set_validation_graph(&self, graph: &InstalledModuleGraph) {
        self.state.write().unwrap().validation_graph = Some(Arc::new(graph.clone()));
    }

    fn publish(
        &self,
        catalog: FrontendCatalog,
        changed_module: Option<&str>,
        validation_graph: Option<Arc<InstalledModuleGraph>>,
    ) -> FrontendCatalogState {
        let mut state = self.state.write().unwrap();
        let previous = state.clone();
        let catalog = Arc::new(catalog);
        let (changed_modules, affected_modules) =
            catalog_changes(&state.catalog, &catalog, changed_module.as_slice());
        let validation_graph = validation_graph.or_else(|| state.validation_graph.clone());
        *state = FrontendCatalogState {
            version: state.version.wrapping_add(1),
            catalog,
            changed_modules: Arc::new(changed_modules),
            affected_modules: Arc::new(affected_modules),
            validation_graph,
        };
        previous
    }

    fn publish_if_current(
        &self,
        expected_version: u64,
        catalog: FrontendCatalog,
        changed: &[&str],
    ) -> Option<FrontendCatalogState> {
        let mut state = self.state.write().unwrap();
        if state.version != expected_version {
            return None;
        }
        let catalog = Arc::new(catalog);
        let (changed_modules, affected_modules) =
            catalog_changes(&state.catalog, &catalog, changed);
        *state = FrontendCatalogState {
            version: state.version.wrapping_add(1),
            catalog,
            changed_modules: Arc::new(changed_modules),
            affected_modules: Arc::new(affected_modules),
            validation_graph: state.validation_graph.clone(),
        };
        Some(state.clone())
    }

    /// Restore a previously published catalog only while the generation that
    /// was published from it is still current. A reload can fail after the
    /// candidate has been published, so an unconditional restore could erase
    /// a newer replacement that completed in the meantime.
    pub fn restore_if_current(&self, expected_version: u64, state: FrontendCatalogState) -> bool {
        let mut current = self.state.write().unwrap();
        if current.version != expected_version {
            return false;
        }
        // The restored content gets a fresh version: reusing the old one would
        // let a later publication collide with the version a stale rollback
        // is still waiting on.
        let version = current.version.wrapping_add(1);
        *current = FrontendCatalogState { version, ..state };
        true
    }

    /// Compile every active root owned by one module before publishing the
    /// replacement generation. Primary and contribution entries therefore
    /// cannot be observed from different source revisions.
    pub fn reload_module(
        &self,
        module_id: &str,
        manifest: &Manifest,
        module_dir: &Path,
    ) -> Result<(FrontendCatalogState, FrontendCatalogState), FrontendCatalogError> {
        // Another publication can land while this source is compiling. The
        // reload is rebased on the newer state rather than overwriting it.
        loop {
            let previous = self.snapshot();
            let (catalog, recompiled_imports) = previous.catalog.reload_module(
                module_id,
                manifest,
                module_dir,
                previous.validation_graph.as_deref(),
            )?;
            let changed = std::iter::once(module_id)
                .chain(recompiled_imports.iter().map(String::as_str))
                .collect::<Vec<_>>();
            if let Some(published) = self.publish_if_current(previous.version, catalog, &changed)
            {
                return Ok((previous, published));
            }
        }
    }
}

fn catalog_changes(
    previous: &FrontendCatalog,
    next: &FrontendCatalog,
    changed_modules: &[&str],
) -> (HashSet<String>, HashSet<String>) {
    let mut changed = changed_modules
        .iter()
        .map(|module_id| module_id.to_string())
        .collect::<HashSet<_>>();

    for module_id in previous.modules.keys().chain(next.modules.keys()) {
        if previous.modules.contains_key(module_id) != next.modules.contains_key(module_id) {
            changed.insert(module_id.clone());
        }
    }
    if previous.dependency_forks != next.dependency_forks {
        changed.extend(previous.modules.keys().chain(next.modules.keys()).cloned());
    }

    let mut changed_extension_points = HashSet::new();
    for key in previous
        .extension_point_contributions
        .keys()
        .chain(next.extension_point_contributions.keys())
    {
        if previous.extension_point_contributions.get(key)
            != next.extension_point_contributions.get(key)
        {
            changed_extension_points.insert(key.clone());
            for catalog in [previous, next] {
                if let Some(contributions) = catalog.extension_point_contributions.get(key) {
                    for contribution in contributions {
                        changed.insert(contribution.source_module_id.clone());
                    }
                }
            }
        }
    }

    // Use one graph spanning both catalog generations. Keeping removed edges
    // in the union is intentional: a root that was present in either
    // generation must be invalidated when a dependency or contribution is
    // removed, otherwise an instance can retain the old tree.
    let graph = FrontendDependencyGraph::from_catalogs(previous, next);
    let affected = graph.affected_modules(&changed, &changed_extension_points);

    (changed, affected)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FrontendRoot {
    Primary {
        module_id: String,
    },
    Contribution {
        source_module_id: String,
        contribution_id: String,
    },
}

/// Reverse ownership and import edges for every compiled frontend root.
///
/// Primary roots and extension-point contributions share this graph so a
/// dependency used only by a contribution can invalidate the host surface that
/// renders it. The graph deliberately records root consumers separately from
/// importers: a contribution is owned by its source module but consumed by one
/// or more host modules.
#[derive(Debug, Clone, Default)]
struct FrontendDependencyGraph {
    reverse_dependencies: HashMap<String, HashSet<FrontendRoot>>,
    owned_roots: HashMap<String, HashSet<FrontendRoot>>,
    root_consumers: HashMap<FrontendRoot, HashSet<String>>,
}

impl FrontendDependencyGraph {
    fn from_catalogs(previous: &FrontendCatalog, next: &FrontendCatalog) -> Self {
        let mut graph = Self::default();
        graph.extend_catalog(previous);
        graph.extend_catalog(next);
        graph
    }

    fn extend_catalog(&mut self, catalog: &FrontendCatalog) {
        for (module_id, entry) in &catalog.modules {
            self.register_root(
                module_id,
                FrontendRoot::Primary {
                    module_id: module_id.clone(),
                },
                &entry.compiled,
            );
        }

        for (entry_key, compiled) in &catalog.extension_point_entries {
            let Some((source_module_id, contribution_id)) = entry_key.split_once('\u{1}') else {
                continue;
            };
            self.register_root(
                source_module_id,
                FrontendRoot::Contribution {
                    source_module_id: source_module_id.to_string(),
                    contribution_id: contribution_id.to_string(),
                },
                compiled,
            );
        }

        for (point_key, contributions) in &catalog.extension_point_contributions {
            let Some((host_module_id, _)) = point_key.split_once('\u{1}') else {
                continue;
            };
            for contribution in contributions {
                let root = FrontendRoot::Contribution {
                    source_module_id: contribution.source_module_id.clone(),
                    contribution_id: contribution.contribution_id.clone(),
                };
                if self.root_consumers.contains_key(&root) {
                    self.root_consumers
                        .entry(root)
                        .or_default()
                        .insert(host_module_id.to_string());
                }
            }
        }
    }

    fn register_root(
        &mut self,
        owner_module_id: &str,
        root: FrontendRoot,
        compiled: &SharedCompiledFrontendModule,
    ) {
        self.owned_roots
            .entry(owner_module_id.to_string())
            .or_default()
            .insert(root.clone());
        self.root_consumers
            .entry(root.clone())
            .or_default()
            .insert(owner_module_id.to_string());
        for dependency in compiled.imported_module_ids() {
            self.reverse_dependencies
                .entry(dependency.to_string())
                .or_default()
                .insert(root.clone());
        }
    }

    fn affected_modules(
        &self,
        changed_modules: &HashSet<String>,
        changed_extension_points: &HashSet<String>,
    ) -> HashSet<String> {
        let mut affected = changed_modules.clone();
        let mut pending = VecDeque::from_iter(changed_modules.iter().cloned());

        for point_key in changed_extension_points {
            if let Some((host_module_id, _)) = point_key.split_once('\u{1}')
                && affected.insert(host_module_id.to_string())
            {
                pending.push_back(host_module_id.to_string());
            }
        }

        let mut visited_roots = HashSet::new();
        while let Some(module_id) = pending.pop_front() {
            let mut roots = HashSet::new();
            if let Some(owned) = self.owned_roots.get(&module_id) {
                roots.extend(owned.iter().cloned());
            }
            if let Some(importers) = self.reverse_dependencies.get(&module_id) {
                roots.extend(importers.iter().cloned());
            }

            for root in roots {
                if !visited_roots.insert(root.clone()) {
                    continue;
                }
                if let Some(consumers) = self.root_consumers.get(&root) {
                    for consumer in consumers {
                        if affected.insert(consumer.clone()) {
                            pending.push_back(consumer.clone());
                        }
                    }
                }
            }
        }

        affected
    }
}

impl FrontendCatalog {
    fn reload_module(
        &self,
        module_id: &str,
        manifest: &Manifest,
        module_dir: &Path,
        validation_graph: Option<&InstalledModuleGraph>,
    ) -> Result<(Self, Vec<String>), FrontendCatalogError> {
        let held = |module_id: &str| {
            validation_graph.is_some_and(|graph| graph.runtime_hold(module_id).is_some())
        };
        if held(module_id) {
            return Err(FrontendCatalogError::RuntimeHeld {
                module_id: module_id.to_string(),
            });
        }
        let mut next = self.clone();
        let primary = compile_catalog_entry_from_parts(module_id, manifest, module_dir)?;
        for target_module_id in primary.compiled.module_component_imports.values() {
            next.validate_component_module_import(&primary.compiled.manifest, target_module_id)
                .map_err(|message| FrontendCatalogError::FrontendComposition { message })?;
        }
        for component_tag in primary.compiled.referenced_component_tags() {
            if primary.compiled.has_local_component(None, &component_tag) {
                continue;
            }
            if primary
                .compiled
                .module_component_imports
                .contains_key(&component_tag)
            {
                continue;
            }
            return Err(FrontendCatalogError::FrontendComposition {
                message: format!(
                    "module '{module_id}' references <{component_tag}> but no explicit component import was compiled for that tag"
                ),
            });
        }
        if let Some(graph) = validation_graph {
            next.validate_interface_imports(module_id, &primary.compiled, graph)
                .map_err(|message| FrontendCatalogError::FrontendComposition { message })?;
        }
        let primary_compiled = primary.compiled.clone();
        next.modules.insert(module_id.to_string(), primary);
        // Ahead of the prop checks: one edit can add a prop to an imported
        // component and pass it here.
        let mut recompiled_imports = next.recompile_changed_imports(module_id, &held)?;
        next.validate_imported_component_props(module_id, &primary_compiled)?;

        // A mounted host owns the reload transaction for every contribution
        // it renders, even when those roots belong to another module. Also
        // include roots owned by the reloaded module that are consumed by a
        // different host, so one source revision never mixes old and new
        // contribution compilations.
        let owner_prefix = format!("{module_id}\u{1}");
        let mut contribution_keys = next
            .extension_point_entries
            .keys()
            .filter(|key| key.starts_with(&owner_prefix))
            .cloned()
            .collect::<HashSet<_>>();
        for (point_key, contributions) in &next.extension_point_contributions {
            let Some((host_module_id, _)) = point_key.split_once('\u{1}') else {
                continue;
            };
            if host_module_id != module_id {
                continue;
            }
            contribution_keys.extend(contributions.iter().map(|contribution| {
                contribution_entry_key(
                    &contribution.source_module_id,
                    &contribution.contribution_id,
                )
            }));
        }
        if let Some(graph) = validation_graph {
            for ((host_module_id, _), contributions) in graph.all_extension_point_contributions() {
                if host_module_id == module_id
                    || contributions
                        .iter()
                        .any(|contribution| contribution.source_module_id == module_id)
                {
                    contribution_keys.extend(contributions.iter().map(|contribution| {
                        contribution_entry_key(
                            &contribution.source_module_id,
                            &contribution.contribution_id,
                        )
                    }));
                }
            }
        }
        let mut contribution_keys = contribution_keys.into_iter().collect::<Vec<_>>();
        contribution_keys.sort();
        for key in &contribution_keys {
            let (source_module_id, contribution_id) = key
                .split_once('\u{1}')
                .ok_or_else(|| FrontendCatalogError::FrontendComposition {
                    message: format!(
                        "invalid contribution catalog key '{key}' while reloading module '{module_id}'"
                    ),
                })?;
            let source = next.modules.get(source_module_id).ok_or_else(|| {
                FrontendCatalogError::FrontendComposition {
                    message: format!(
                        "contribution '{source_module_id}:{contribution_id}' has no compiled source module"
                    ),
                }
            })?;
            let (source_manifest, source_module_dir) = if source_module_id == module_id {
                (manifest, module_dir)
            } else {
                (&source.compiled.manifest, source.module_dir.as_path())
            };
            let contribution = source_manifest
                .extension_point_contributions
                .values()
                .flat_map(Vec::as_slice)
                .find(|contribution| contribution.id == contribution_id)
                .ok_or_else(|| FrontendCatalogError::FrontendComposition {
                    message: format!(
                        "contribution '{source_module_id}:{contribution_id}' is missing from the module manifest"
                    ),
                })?;
            let compiled = compile_contribution_entry_from_parts(
                source_module_id,
                source_manifest,
                source_module_dir,
                &contribution.entry,
            )?;
            if let Some(graph) = validation_graph {
                next.validate_interface_imports(source_module_id, &compiled, graph)
                    .map_err(|message| FrontendCatalogError::FrontendComposition { message })?;
            }
            validate_contribution_props(
                &format!("{source_module_id}:{contribution_id}"),
                &contribution.props,
                &compiled,
            )
            .map_err(|message| FrontendCatalogError::FrontendComposition { message })?;
            next.extension_point_entries.insert(key.clone(), compiled);
        }

        recompiled_imports.extend(next.recompile_changed_imports(module_id, &held)?);
        recompiled_imports.sort();
        recompiled_imports.dedup();
        for key in &contribution_keys {
            if let Some((source_module_id, _)) = key.split_once('\u{1}') {
                next.validate_imported_component_props(
                    source_module_id,
                    &next.extension_point_entries[key],
                )?;
            }
        }
        next.validate_node_slot_placements()?;
        Ok((next, recompiled_imports))
    }

    /// Recompiles the component modules the host renders through imports
    /// (its own, its contributions', transitively) whose sources changed on
    /// disk, and returns their ids. Those modules are often not mounted
    /// anywhere, so nothing else would pick their edits up.
    fn recompile_changed_imports(
        &mut self,
        host_module_id: &str,
        held: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<String>, FrontendCatalogError> {
        let mut recompiled = Vec::new();
        let mut visited = HashSet::from([host_module_id.to_string()]);
        let mut pending = self.direct_imports_of_host(host_module_id);
        while let Some(module_id) = pending.pop() {
            if !visited.insert(module_id.clone()) {
                continue;
            }
            let Some(entry) = self.modules.get(&module_id) else {
                continue;
            };
            // A held module's source on disk is the update this binary
            // cannot run; its compiled version stays.
            let unchanged = held(&module_id)
                || entry.compiled.source_fingerprint.is_some_and(|fingerprint| {
                    source_fingerprint(&entry.compiled.watched_paths) == Some(fingerprint)
                });
            if !unchanged {
                let manifest = entry.compiled.manifest.clone();
                let module_dir = entry.module_dir.clone();
                let fresh = compile_catalog_entry_from_parts(&module_id, &manifest, &module_dir)?;
                self.modules.insert(module_id.clone(), fresh);
                recompiled.push(module_id.clone());
            }
            pending.extend(self.resolved_imports(&self.modules[&module_id].compiled));
        }
        recompiled.sort();
        Ok(recompiled)
    }

    fn direct_imports_of_host(&self, host_module_id: &str) -> Vec<String> {
        let mut imports = self
            .modules
            .get(host_module_id)
            .map(|entry| self.resolved_imports(&entry.compiled))
            .unwrap_or_default();
        for compiled in self.contribution_entries_for_host(host_module_id) {
            imports.extend(self.resolved_imports(compiled));
        }
        imports
    }

    fn resolved_imports(&self, compiled: &CompiledFrontendModule) -> Vec<String> {
        compiled
            .imported_module_ids()
            .map(|module_id| {
                self.dependency_forks
                    .get(module_id)
                    .cloned()
                    .unwrap_or_else(|| module_id.to_string())
            })
            .collect()
    }

    /// Modules the host renders through imports, transitively.
    fn imported_module_closure(&self, host_module_id: &str) -> Vec<String> {
        let mut visited = HashSet::from([host_module_id.to_string()]);
        let mut closure = Vec::new();
        let mut pending = self.direct_imports_of_host(host_module_id);
        while let Some(module_id) = pending.pop() {
            if !visited.insert(module_id.clone()) {
                continue;
            }
            if let Some(entry) = self.modules.get(&module_id) {
                pending.extend(self.resolved_imports(&entry.compiled));
                closure.push(module_id);
            }
        }
        closure
    }

    pub fn module(&self, module_id: &str) -> Option<&FrontendCatalogEntry> {
        self.modules.get(module_id)
    }

    #[cfg(test)]
    pub fn diagnostics(&self) -> &[FrontendCatalogDiagnostic] {
        &self.diagnostics
    }

    pub fn from_modules(
        modules: &HashMap<String, ModuleInstance>,
        graph: Option<&InstalledModuleGraph>,
    ) -> Result<Self, FrontendCatalogError> {
        Self::from_modules_reusing(modules, graph, None)
    }

    /// Rebuild graph-derived indexes while retaining compiled frontend sources
    /// whose normalized manifest and complete `.mesh` source set are unchanged.
    ///
    /// Module activation and deactivation change graph state far more often
    /// than authoring source. Revalidating the assembled catalog is necessary
    /// (enabled slot contributions and interface availability can change), but
    /// reparsing every independent frontend module is not.
    pub fn from_modules_reusing(
        modules: &HashMap<String, ModuleInstance>,
        graph: Option<&InstalledModuleGraph>,
        previous: Option<&FrontendCatalog>,
    ) -> Result<Self, FrontendCatalogError> {
        let mut module_ids: Vec<String> = modules.keys().cloned().collect();
        module_ids.sort();

        let frontend_modules: Vec<_> = module_ids
            .iter()
            .filter_map(|module_id| {
                let module = modules.get(module_id)?;
                if !mesh_core_frontend::is_frontend_module(&module.manifest) {
                    return None;
                }
                // A graph-backed catalog is an activation boundary, including
                // for shipped modules such as the debug inspector.
                if let Some(graph) = graph
                    && !graph
                        .module(module_id)
                        .is_some_and(|entry| entry.enabled && entry.kind.is_mountable_root())
                {
                    return None;
                }
                Some((module_id, module))
            })
            .collect();
        let compiled_results = frontend_modules
            .par_iter()
            .map(|(module_id, module)| {
                let current_manifest_fingerprint = manifest_fingerprint(&module.manifest);
                let previous_entry = previous.and_then(|catalog| catalog.modules.get(*module_id));
                if graph.is_some_and(|graph| graph.runtime_hold(module_id).is_some()) {
                    let held = previous_entry.cloned().ok_or_else(|| {
                        FrontendCatalogError::RuntimeHeld {
                            module_id: (*module_id).clone(),
                        }
                    });
                    return ((*module_id).clone(), module.path.clone(), held);
                }
                if let Some(entry) = previous_entry
                    && entry.module_dir == module.path
                    && manifest_fingerprint(&entry.compiled.manifest)
                        == current_manifest_fingerprint
                    && entry
                        .compiled
                        .source_fingerprint
                        .is_some_and(|fingerprint| {
                            source_fingerprint(&entry.compiled.watched_paths) == Some(fingerprint)
                        })
                {
                    return ((*module_id).clone(), module.path.clone(), Ok(entry.clone()));
                }

                (
                    (*module_id).clone(),
                    module.path.clone(),
                    compile_catalog_entry(module_id, module),
                )
            })
            .collect::<Vec<_>>();

        let mut diagnostics = Vec::new();
        let compiled_entries = compiled_results
            .into_iter()
            .filter_map(|(module_id, module_path, result)| match result {
                Ok(entry) => Some((module_id, entry)),
                Err(error) => {
                    diagnostics.push(FrontendCatalogDiagnostic::module(
                        &module_id,
                        module_path,
                        &error,
                    ));
                    None
                }
            })
            .collect::<Vec<_>>();

        let mut catalog = Self {
            modules: compiled_entries.into_iter().collect(),
            dependency_forks: graph
                .map(|graph| graph.dependency_forks().clone())
                .unwrap_or_default(),
            diagnostics,
            extension_point_contributions: HashMap::new(),
            extension_point_entries: HashMap::new(),
            node_slot_placements: graph
                .map(|graph| graph.node_slot_overrides().clone())
                .unwrap_or_default(),
        };

        catalog.isolate_invalid_modules(graph);

        // Host↔contribution matching is the graph's job: it owns the contract
        // declarations, the version check, and the enabled set. The catalog only
        // compiles what the graph resolved, so no module id is named here.
        let module_instances: HashMap<&str, &ModuleInstance> = frontend_modules
            .iter()
            .map(|(module_id, module)| (module_id.as_str(), *module))
            .collect();
        if let Some(graph) = graph {
            for ((host_module_id, point), contributions) in
                graph.all_extension_point_contributions()
            {
                if !catalog.modules.contains_key(host_module_id) {
                    continue;
                }
                let mut resolved = Vec::with_capacity(contributions.len());
                for contribution in contributions {
                    let Some(module) = module_instances.get(contribution.source_module_id.as_str())
                    else {
                        continue;
                    };
                    if !catalog.modules.contains_key(&contribution.source_module_id) {
                        continue;
                    }
                    let entry_key = contribution_entry_key(
                        &contribution.source_module_id,
                        &contribution.contribution_id,
                    );
                    if !catalog.extension_point_entries.contains_key(&entry_key) {
                        // Reuse an unchanged compilation across graph-only
                        // rebuilds, on the same terms as the primary entry.
                        let entry_path = mesh_core_module::package::resolve_contained_module_file(
                            &module.path,
                            &contribution.entry,
                            "frontend contribution entry",
                        )
                        .ok();
                        let held = graph
                            .runtime_hold(&contribution.source_module_id)
                            .is_some();
                        let reused = previous
                            .and_then(|catalog| catalog.extension_point_entries.get(&entry_key))
                            .filter(|compiled| {
                                held || entry_path
                                    .as_ref()
                                    .is_some_and(|path| compiled.source_path == *path)
                                    && manifest_fingerprint(&compiled.manifest)
                                        == manifest_fingerprint(&module.manifest)
                                    && compiled.source_fingerprint.is_some_and(|fingerprint| {
                                        source_fingerprint(&compiled.watched_paths)
                                            == Some(fingerprint)
                                    })
                            })
                            .cloned();
                        let compiled = match reused {
                            Some(compiled) => compiled,
                            None if held => {
                                catalog.diagnostics.push(FrontendCatalogDiagnostic::contribution(
                                    &contribution.source_module_id,
                                    &contribution.contribution_id,
                                    entry_path
                                        .clone()
                                        .unwrap_or_else(|| module.path.join(&contribution.entry)),
                                    &FrontendCatalogError::RuntimeHeld {
                                        module_id: contribution.source_module_id.clone(),
                                    },
                                ));
                                continue;
                            }
                            None => match compile_contribution_entry(
                                &contribution.source_module_id,
                                module,
                                &contribution.entry,
                            ) {
                                Ok(compiled) => compiled,
                                Err(error) => {
                                    catalog.diagnostics.push(
                                        FrontendCatalogDiagnostic::contribution(
                                            &contribution.source_module_id,
                                            &contribution.contribution_id,
                                            entry_path.clone().unwrap_or_else(|| {
                                                module.path.join(&contribution.entry)
                                            }),
                                            &error,
                                        ),
                                    );
                                    continue;
                                }
                            },
                        };
                        if let Err(message) = catalog.validate_interface_imports(
                            &contribution.source_module_id,
                            &compiled,
                            graph,
                        ) {
                            let error = FrontendCatalogError::FrontendComposition { message };
                            catalog
                                .diagnostics
                                .push(FrontendCatalogDiagnostic::contribution(
                                    &contribution.source_module_id,
                                    &contribution.contribution_id,
                                    entry_path
                                        .clone()
                                        .unwrap_or_else(|| module.path.join(&contribution.entry)),
                                    &error,
                                ));
                            continue;
                        }
                        if let Err(message) = validate_contribution_props(
                            &format!(
                                "{}:{}",
                                contribution.source_module_id, contribution.contribution_id
                            ),
                            &contribution.props,
                            &compiled,
                        ) {
                            let error = FrontendCatalogError::FrontendComposition { message };
                            catalog
                                .diagnostics
                                .push(FrontendCatalogDiagnostic::contribution(
                                    &contribution.source_module_id,
                                    &contribution.contribution_id,
                                    entry_path
                                        .clone()
                                        .unwrap_or_else(|| module.path.join(&contribution.entry)),
                                    &error,
                                ));
                            continue;
                        }
                        if let Err(error) = catalog.validate_imported_component_props(
                            &contribution.source_module_id,
                            &compiled,
                        ) {
                            catalog
                                .diagnostics
                                .push(FrontendCatalogDiagnostic::contribution(
                                    &contribution.source_module_id,
                                    &contribution.contribution_id,
                                    entry_path
                                        .clone()
                                        .unwrap_or_else(|| module.path.join(&contribution.entry)),
                                    &error,
                                ));
                            continue;
                        }
                        catalog
                            .extension_point_entries
                            .insert(entry_key.clone(), compiled);
                    }
                    let props = contribution.props.clone();
                    resolved.push(ResolvedExtensionPointContribution {
                        source_module_id: contribution.source_module_id.clone(),
                        contribution_id: contribution.contribution_id.clone(),
                        order: contribution.order,
                        props_fingerprint: slot_props_fingerprint(&props),
                        props,
                    });
                }
                if !resolved.is_empty() {
                    catalog
                        .extension_point_contributions
                        .insert(extension_point_key(host_module_id, point), resolved);
                }
            }
        }

        catalog.diagnostics.sort_by(|left, right| {
            left.module_id
                .cmp(&right.module_id)
                .then_with(|| left.contribution_id.cmp(&right.contribution_id))
                .then_with(|| left.source_path.cmp(&right.source_path))
                .then_with(|| left.message.cmp(&right.message))
        });
        for diagnostic in &catalog.diagnostics {
            tracing::warn!(
                module_id = %diagnostic.module_id,
                contribution_id = ?diagnostic.contribution_id,
                source_path = %diagnostic.source_path.display(),
                error = %diagnostic.message,
                "frontend source indexing skipped an invalid entry"
            );
        }

        catalog.validate_node_slot_placements()?;

        Ok(catalog)
    }

    fn validate_node_slot_placements(&self) -> Result<(), FrontendCatalogError> {
        fn find_slot<'a>(
            nodes: &'a [mesh_core_component::template::TemplateNode],
            name: &str,
        ) -> Option<&'a mesh_core_component::template::SlotNode> {
            use mesh_core_component::template::TemplateNode;
            for node in nodes {
                let found = match node {
                    TemplateNode::Slot(slot)
                        if slot.customizable && slot.name.as_deref() == Some(name) =>
                    {
                        Some(slot)
                    }
                    TemplateNode::Element(node) => find_slot(&node.children, name),
                    TemplateNode::Component(node) => find_slot(&node.children, name),
                    TemplateNode::If(node) => find_slot(&node.then_children, name)
                        .or_else(|| find_slot(&node.else_children, name)),
                    TemplateNode::For(node) => find_slot(&node.children, name),
                    TemplateNode::Slot(node) => find_slot(&node.children, name),
                    _ => None,
                };
                if found.is_some() {
                    return found;
                }
            }
            None
        }

        for (root_instance, slots) in &self.node_slot_placements {
            let module_id = root_instance.split('#').next().unwrap_or(root_instance);
            let host = self.modules.get(module_id).ok_or_else(|| {
                FrontendCatalogError::FrontendComposition {
                    message: format!(
                        "unknown_node_slot: root instance '{root_instance}' has no compiled module"
                    ),
                }
            })?;
            let roots = host
                .compiled
                .component
                .template
                .as_ref()
                .map(|template| template.root.as_slice())
                .unwrap_or_default();
            for (slot_name, over) in slots {
                let slot = find_slot(roots, slot_name).ok_or_else(|| {
                    FrontendCatalogError::FrontendComposition {
                        message: format!(
                            "unknown_node_slot: '{root_instance}' has no customizable slot '{slot_name}'"
                        ),
                    }
                })?;
                let point = slot.extension_point.as_deref().ok_or_else(|| {
                    FrontendCatalogError::FrontendComposition {
                        message: format!(
                            "node_slot_not_customizable: slot '{slot_name}' has no contract"
                        ),
                    }
                })?;
                let compatible = self.extension_point_contributions_for(module_id, point);
                if let Some(max) = host
                    .compiled
                    .manifest
                    .hosted_extension_points
                    .get(point)
                    .and_then(|hosted| hosted.max)
                    && over.nodes.len() > max as usize
                {
                    return Err(FrontendCatalogError::FrontendComposition {
                        message: format!(
                            "node_slot_cardinality: slot '{slot_name}' accepts at most {max} nodes"
                        ),
                    });
                }
                for node in &over.nodes {
                    let Some((source, contribution_id)) = node.contribution.rsplit_once(':') else {
                        return Err(FrontendCatalogError::FrontendComposition {
                            message: format!(
                                "node_contribution_incompatible: invalid reference '{}'",
                                node.contribution
                            ),
                        });
                    };
                    let contribution = compatible.iter().find(|entry| {
                        entry.source_module_id == source && entry.contribution_id == contribution_id
                    });
                    let Some(contribution) = contribution else {
                        return Err(FrontendCatalogError::FrontendComposition {
                            message: format!(
                                "node_contribution_incompatible: '{}' does not satisfy '{point}'",
                                node.contribution
                            ),
                        });
                    };
                    let compiled = self
                        .contribution_entry(
                            &contribution.source_module_id,
                            &contribution.contribution_id,
                        )
                        .expect("resolved contributions are compiled");
                    validate_placement_props(&node.contribution, &node.props, compiled)?;
                }
            }
        }
        Ok(())
    }

    pub fn extension_point_contributions_for(
        &self,
        host_module_id: &str,
        point: &str,
    ) -> &[ResolvedExtensionPointContribution] {
        self.extension_point_contributions
            .get(&extension_point_key(host_module_id, point))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Compiled contribution roots belonging to `module_id`.
    ///
    /// A contribution's own local components and component imports live in its
    /// own compilation, not in the module's primary entry, so alias resolution
    /// inside a contribution must look here too.
    pub fn contribution_entries_for(
        &self,
        module_id: &str,
    ) -> impl Iterator<Item = &SharedCompiledFrontendModule> {
        let prefix = format!("{module_id}\u{1}");
        self.extension_point_entries
            .iter()
            .filter(move |(key, _)| key.starts_with(&prefix))
            .map(|(_, compiled)| compiled)
    }

    /// Compiled contribution roots rendered by one host module. Contributions
    /// may come from a different module than the host, so this is distinct
    /// from [`Self::contribution_entries_for`], which indexes roots by their
    /// source module for alias resolution.
    pub fn contribution_entries_for_host(
        &self,
        host_module_id: &str,
    ) -> Vec<&SharedCompiledFrontendModule> {
        let prefix = format!("{host_module_id}\u{1}");
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::new();
        let mut point_keys: Vec<_> = self
            .extension_point_contributions
            .keys()
            .filter(|point_key| point_key.starts_with(&prefix))
            .collect();
        point_keys.sort_unstable();
        for point_key in point_keys {
            let contributions = &self.extension_point_contributions[point_key];
            for contribution in contributions {
                let key = contribution_entry_key(
                    &contribution.source_module_id,
                    &contribution.contribution_id,
                );
                if seen.insert(key.clone())
                    && let Some(compiled) = self.extension_point_entries.get(&key)
                {
                    entries.push(compiled);
                }
            }
        }
        entries
    }

    /// Every source path used by a mounted host, including contribution roots
    /// owned by other modules. The host must poll these paths because a
    /// contributor may not have a mounted primary surface of its own.
    pub fn watched_source_paths_for_host(
        &self,
        host_module_id: &str,
        validation_graph: Option<&InstalledModuleGraph>,
    ) -> Vec<PathBuf> {
        let mut paths = self
            .modules
            .get(host_module_id)
            .map(|entry| entry.compiled.watched_paths.clone())
            .unwrap_or_default();
        for compiled in self.contribution_entries_for_host(host_module_id) {
            for path in &compiled.watched_paths {
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
        }
        for module_id in self.imported_module_closure(host_module_id) {
            for path in &self.modules[&module_id].compiled.watched_paths {
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
        }
        // Keep rejected contributions in the watch set as well. The resolved
        // metadata is retained even when a root failed compilation or
        // validation, so the next edit can retry it without a graph restart.
        let host_prefix = format!("{host_module_id}\u{1}");
        for (point_key, contributions) in &self.extension_point_contributions {
            if !point_key.starts_with(&host_prefix) {
                continue;
            }
            for contribution in contributions {
                let Some(source) = self.modules.get(&contribution.source_module_id) else {
                    continue;
                };
                let Some(declaration) = source
                    .compiled
                    .manifest
                    .extension_point_contributions
                    .values()
                    .flat_map(Vec::as_slice)
                    .find(|entry| entry.id == contribution.contribution_id)
                else {
                    continue;
                };
                if let Ok(path) = mesh_core_module::package::resolve_contained_module_file(
                    &source.module_dir,
                    &declaration.entry,
                    "frontend contribution entry",
                ) && !paths.contains(&path)
                {
                    paths.push(path);
                }
            }
        }
        if let Some(graph) = validation_graph {
            for ((graph_host_module_id, _), contributions) in
                graph.all_extension_point_contributions()
            {
                if graph_host_module_id != host_module_id {
                    continue;
                }
                for contribution in contributions {
                    let module_dir = self
                        .modules
                        .get(&contribution.source_module_id)
                        .map(|source| source.module_dir.clone())
                        .or_else(|| {
                            graph
                                .module(&contribution.source_module_id)
                                .and_then(|source| source.manifest_path.parent())
                                .map(Path::to_path_buf)
                        });
                    let Some(module_dir) = module_dir else {
                        continue;
                    };
                    if let Ok(path) = mesh_core_module::package::resolve_contained_module_file(
                        &module_dir,
                        &contribution.entry,
                        "frontend contribution entry",
                    ) && !paths.contains(&path)
                    {
                        paths.push(path);
                    }
                }
            }
        }
        paths
    }

    pub fn contribution_entry(
        &self,
        source_module_id: &str,
        contribution_id: &str,
    ) -> Option<&SharedCompiledFrontendModule> {
        self.extension_point_entries
            .get(&contribution_entry_key(source_module_id, contribution_id))
    }

    pub fn node_slot_placement(
        &self,
        root_instance: &str,
        slot_name: &str,
    ) -> Option<&NodeSlotOverride> {
        self.node_slot_placements
            .get(root_instance)
            .and_then(|slots| slots.get(slot_name))
    }

    pub fn top_level_surfaces(&self) -> Vec<FrontendCatalogEntry> {
        let mut entries: Vec<FrontendCatalogEntry> = self
            .modules
            .values()
            .filter(|entry| entry.compiled.manifest.package.module_type == ModuleType::Surface)
            .cloned()
            .collect();
        entries.sort_by(|left, right| {
            left.compiled
                .manifest
                .package
                .id
                .cmp(&right.compiled.manifest.package.id)
        });
        entries
    }

    /// Entries a profile may mount as a root instance: surface frontends and
    /// component modules, which share one UI component model.
    pub fn mountable_roots(&self) -> HashMap<String, FrontendCatalogEntry> {
        self.modules
            .values()
            .filter(|entry| {
                matches!(
                    entry.compiled.manifest.package.module_type,
                    ModuleType::Surface | ModuleType::Component
                )
            })
            .map(|entry| (entry.compiled.manifest.package.id.clone(), entry.clone()))
            .collect()
    }

    pub fn top_level_surfaces_filtered(
        &self,
        enabled_frontends: Option<&std::collections::HashSet<String>>,
    ) -> Vec<FrontendCatalogEntry> {
        let mut entries = self.top_level_surfaces();
        if let Some(enabled_frontends) = enabled_frontends {
            entries.retain(|entry| enabled_frontends.contains(&entry.compiled.manifest.package.id));
        }
        entries
    }

    /// Drop every module that fails composition validation, recording why,
    /// until the remaining set is consistent. A module whose source failed to
    /// compile is already absent; its importers keep running and render a
    /// bounded error widget in place of the missing component, so one broken
    /// module never takes the rest of the catalog down with it.
    fn isolate_invalid_modules(&mut self, graph: Option<&InstalledModuleGraph>) {
        let mut module_ids = self.modules.keys().cloned().collect::<Vec<_>>();
        module_ids.sort();
        loop {
            let mut failed = Vec::new();
            for module_id in &module_ids {
                let Some(entry) = self.modules.get(module_id) else {
                    continue;
                };
                if let Err(error) = self.validate_module_composition(module_id, entry, graph) {
                    failed.push((module_id.clone(), entry.module_dir.clone(), error));
                }
            }
            if failed.is_empty() {
                return;
            }
            for (module_id, module_dir, error) in failed {
                self.modules.remove(&module_id);
                self.diagnostics
                    .push(FrontendCatalogDiagnostic::module(&module_id, module_dir, &error));
            }
        }
    }

    fn validate_module_composition(
        &self,
        module_id: &str,
        entry: &FrontendCatalogEntry,
        graph: Option<&InstalledModuleGraph>,
    ) -> Result<(), FrontendCatalogError> {
        for (alias, target_module_id) in &entry.compiled.module_component_imports {
            match self.validate_component_module_import(&entry.compiled.manifest, target_module_id) {
                Ok(()) => {}
                // A dependency that failed to load is reported on its own;
                // the importer shows an error widget where it would render.
                Err(_)
                    if self.module_failed_to_load(
                        mesh_core_frontend::split_component_import_target(target_module_id).0,
                    ) => {}
                Err(message) => {
                    return Err(FrontendCatalogError::FrontendComposition {
                        message: format!(
                            "module '{module_id}' cannot import {alias} from '{target_module_id}': {message}"
                        ),
                    });
                }
            }
        }
        self.validate_imported_component_props(module_id, &entry.compiled)?;
        for component_tag in entry.compiled.referenced_component_tags() {
            if entry.compiled.has_local_component(None, &component_tag)
                || entry
                    .compiled
                    .module_component_imports
                    .contains_key(&component_tag)
            {
                continue;
            }
            return Err(FrontendCatalogError::FrontendComposition {
                message: format!(
                    "module '{module_id}' references <{component_tag}> but no explicit component import was compiled for that tag"
                ),
            });
        }
        if let Some(graph) = graph {
            self.validate_interface_imports(module_id, &entry.compiled, graph)
                .map_err(|message| FrontendCatalogError::FrontendComposition { message })?;
        }
        Ok(())
    }

    fn module_failed_to_load(&self, module_id: &str) -> bool {
        let resolved = self
            .dependency_forks
            .get(module_id)
            .map(String::as_str)
            .unwrap_or(module_id);
        self.module_failure(resolved).is_some()
    }

    /// Why `module_id` is missing from the catalog, if it failed to compile or
    /// to compose.
    pub fn module_failure(&self, module_id: &str) -> Option<&FrontendCatalogDiagnostic> {
        self.diagnostics.iter().find(|diagnostic| {
            diagnostic.module_id == module_id && diagnostic.contribution_id.is_none()
        })
    }

    /// `target` is a module id, or `@scope/name/export` for a named
    /// component export.
    fn validate_component_module_import(
        &self,
        host: &mesh_core_module::Manifest,
        target: &str,
    ) -> Result<(), String> {
        let (module_id, export) = mesh_core_frontend::split_component_import_target(target);
        if !host
            .required_module_dependencies()
            .iter()
            .any(|dependency_id| dependency_id == module_id)
        {
            return Err(format!(
                "target module '{module_id}' is not declared in mesh.uses.modules as a required module dependency"
            ));
        }
        let resolved = self
            .dependency_forks
            .get(module_id)
            .map(String::as_str)
            .unwrap_or(module_id);
        let Some(entry) = self.modules.get(resolved) else {
            return Err("target module is not loaded".into());
        };
        if let Some(export) = export {
            if entry.compiled.component_export(export).is_some() {
                return Ok(());
            }
            let names = entry.compiled.component_export_names();
            return Err(if names.is_empty() {
                format!(
                    "module '{module_id}' exports no component named '{export}'; it declares no \
                     mesh.provides.components"
                )
            } else {
                format!(
                    "module '{module_id}' exports no component named '{export}'; its named \
                     exports are: {}",
                    names.join(", ")
                )
            });
        }
        match entry.compiled.manifest.package.module_type {
            ModuleType::Widget | ModuleType::Surface | ModuleType::Component => Ok(()),
            other => Err(format!(
                "target module must be a frontend widget, component, or surface, got {other}"
            )),
        }
    }

    fn validate_imported_component_props(
        &self,
        module_id: &str,
        compiled: &CompiledFrontendModule,
    ) -> Result<(), FrontendCatalogError> {
        let mut owners = Vec::with_capacity(compiled.local_component_sources().len() + 1);
        owners.push((compiled.source_path.clone(), &*compiled.component));
        owners.extend(compiled.local_component_sources());

        for (owner_path, component) in owners {
            for import in &component.imports {
                if !matches!(
                    import.target,
                    mesh_core_component::ComponentImportTarget::ComponentModule(_)
                        | mesh_core_component::ComponentImportTarget::ModulePath { .. }
                ) {
                    continue;
                }
                let Some(target_module_id) =
                    compiled.component_module_for(Some(&owner_path), &import.alias)
                else {
                    continue;
                };
                let resolved = self
                    .dependency_forks
                    .get(&target_module_id)
                    .unwrap_or(&target_module_id);
                let Some(target) = self.modules.get(resolved) else {
                    continue;
                };
                let export = compiled
                    .component_export_for(Some(&owner_path), &import.alias)
                    .map(|name| target.compiled.component_export(&name));
                let (target_component, public_props) = match &export {
                    // A missing export is reported by the import validation.
                    Some(None) => continue,
                    Some(Some(export)) => (
                        &*export.component,
                        mesh_core_component::normalized_public_prop_schema(
                            export.component.props.as_ref(),
                        ),
                    ),
                    None => (
                        &*target.compiled.component,
                        target.compiled.public_prop_schema(),
                    ),
                };
                if let Some(template) = &component.template {
                    validate_imported_component_nodes(
                        &template.root,
                        &import.alias,
                        target_component,
                        &public_props,
                        &owner_path,
                    )
                    .map_err(|source| {
                        FrontendCatalogError::FrontendCompile {
                            module_id: module_id.to_string(),
                            source,
                        }
                    })?;
                }
            }
        }
        Ok(())
    }

    fn validate_interface_imports(
        &self,
        module_id: &str,
        compiled: &CompiledFrontendModule,
        graph: &InstalledModuleGraph,
    ) -> Result<(), String> {
        let Some(requirements) = graph.requirements_for_frontend(module_id) else {
            return Ok(());
        };
        for (interface, requested_version) in compiled_interface_imports(compiled) {
            let required = requirements.backend.contains_key(&interface);
            let optional = requirements.optional_backend.contains_key(&interface);
            if !required && !optional {
                return Err(format!(
                    "module '{module_id}' imports interface '{interface}' but does not declare it in mesh.uses.interfaces or mesh.uses.optionalInterfaces"
                ));
            }
            let requested_range = requested_version
                .as_deref()
                .map(|version| {
                    mesh_core_service::parse_version_req(version).ok_or_else(|| {
                        format!(
                            "module '{module_id}' imports interface '{interface}' with invalid version range '{version}'"
                        )
                    })
                })
                .transpose()
                ?;

            let graph_knows_interface = graph.declared_interface(&interface).is_some()
                || !graph.backend_providers_for_interface(&interface).is_empty();
            if !graph_knows_interface {
                // Built-in interfaces are registered by the shell after the
                // installed graph is built. The graph cannot validate their
                // provider/version tuple yet, so leave those checks to the
                // runtime registry while still enforcing the manifest edge.
                continue;
            }

            let Some(provider) = graph.active_provider(&interface) else {
                // The installed graph keeps frontends with no provider active
                // so the runtime can expose an unavailable interface health
                // state. Optional imports also intentionally degrade here.
                continue;
            };

            let Some(request) = requested_range else {
                continue;
            };
            let contract_version = graph
                .interface_contract(&interface)
                .map(|contract| contract.version.clone());
            let provider_version = provider
                .version
                .as_deref()
                .and_then(mesh_core_service::parse_contract_version);
            let compatible = contract_version
                .as_ref()
                .is_none_or(|version| request.matches(version))
                && provider_version
                    .as_ref()
                    .is_none_or(|version| request.matches(version));
            if !compatible && required {
                return Err(format!(
                    "module '{module_id}' imports interface '{interface}@{}', but the available contract/provider versions are incompatible",
                    requested_version.as_deref().unwrap_or_default()
                ));
            }
        }

        Ok(())
    }

    pub fn imported_component_module_id(
        &self,
        host: &mesh_core_module::Manifest,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Result<String, String> {
        let Some(entry) = self.modules.get(&host.package.id) else {
            return Err("host module is not loaded".into());
        };
        let module_id = entry
            .compiled
            .component_module_for(owner_source_path, alias)
            .or_else(|| {
                self.contribution_entries_for(&host.package.id)
                    .find_map(|compiled| compiled.component_module_for(owner_source_path, alias))
            });
        let Some(module_id) = module_id else {
            return Err(format!(
                "no explicit component import for alias '{alias}'; add a script import such as local {alias} = require(\"@scope/module\")"
            ));
        };
        self.validate_component_module_import(host, &module_id)?;
        Ok(self
            .dependency_forks
            .get(&module_id)
            .cloned()
            .unwrap_or(module_id))
    }

    /// The named component export `alias` imports in `host`, when it imports
    /// one instead of a module's default component.
    pub fn imported_component_export(
        &self,
        host: &mesh_core_module::Manifest,
        owner_source_path: Option<&std::path::Path>,
        alias: &str,
    ) -> Option<String> {
        let entry = self.modules.get(&host.package.id)?;
        entry
            .compiled
            .component_export_for(owner_source_path, alias)
            .or_else(|| {
                self.contribution_entries_for(&host.package.id)
                    .find_map(|compiled| compiled.component_export_for(owner_source_path, alias))
            })
    }
}

#[cfg(test)]
mod performance_tests {
    use super::*;
    use mesh_core_module::lifecycle::ModuleInstance;

    #[test]
    fn compile_diagnostics_preserve_category_path_and_span() {
        let source_path = PathBuf::from("/tmp/frontend/main.mesh");
        let span = mesh_core_component::SourceSpan::new(8, 14);
        let error = FrontendCatalogError::FrontendCompile {
            module_id: "@test/frontend".into(),
            source: mesh_core_frontend::CompileFrontendError::ParseSource {
                path: source_path.clone(),
                span,
                source: mesh_core_component::ParseError::InvalidStyle {
                    message: "invalid style".into(),
                    span,
                },
            },
        };

        let (category, path, diagnostic_span) = diagnostic_metadata(&error);
        assert_eq!(category, DiagnosticCategory::Style);
        assert_eq!(path, Some(source_path));
        assert_eq!(diagnostic_span, Some(DiagnosticSourceSpan::new(8, 14)));
    }

    fn test_module_graph_path() -> &'static Path {
        static GRAPH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        GRAPH.get_or_init(|| {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../..")
                .canonicalize()
                .unwrap();
            let dir = std::env::temp_dir()
                .join(format!("mesh-frontend-catalog-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let mut graph: serde_json::Value =
                serde_json::from_slice(&std::fs::read(root.join("config/module.json")).unwrap())
                    .unwrap();
            graph["mesh"]["modulesDir"] = PathBuf::from("../".repeat(dir.ancestors().count() - 1))
                .join(root.strip_prefix("/").unwrap())
                .join("modules")
                .to_string_lossy()
                .into_owned()
                .into();
            let path = dir.join("module.json");
            std::fs::write(&path, serde_json::to_vec(&graph).unwrap()).unwrap();
            path
        })
    }

    fn shipped_frontend_modules() -> HashMap<String, ModuleInstance> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        std::fs::read_dir(root.join("modules/frontend"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| {
                let module_dir = entry.path();
                let loaded =
                    mesh_core_module::manifest::load_canonical_manifest(&module_dir).ok()?;
                let module_id = loaded.manifest.package.id.clone();
                Some((
                    module_id,
                    ModuleInstance::new(loaded.manifest, module_dir, loaded.path, loaded.source),
                ))
            })
            .collect()
    }

    fn compile_sequentially(
        modules: &HashMap<String, ModuleInstance>,
    ) -> Result<Vec<(String, FrontendCatalogEntry)>, FrontendCatalogError> {
        let mut module_ids: Vec<_> = modules.keys().cloned().collect();
        module_ids.sort();
        module_ids
            .into_iter()
            .filter_map(|module_id| {
                let module = modules.get(&module_id)?;
                mesh_core_frontend::is_frontend_module(&module.manifest)
                    .then_some((module_id, module))
            })
            .map(|(module_id, module)| {
                compile_catalog_entry(&module_id, module).map(|entry| (module_id, entry))
            })
            .collect()
    }

    #[test]
    fn parallel_catalog_compilation_matches_sequential_module_set() {
        let modules = shipped_frontend_modules();
        let sequential: std::collections::HashSet<_> = compile_sequentially(&modules)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let parallel: std::collections::HashSet<_> = FrontendCatalog::from_modules(&modules, None)
            .unwrap()
            .modules
            .into_keys()
            .collect();
        assert_eq!(parallel, sequential);
    }

    #[test]
    fn top_level_surface_entries_share_the_compiled_module() {
        let modules = shipped_frontend_modules();
        let catalog = FrontendCatalog::from_modules(&modules, None).unwrap();
        let surfaces = catalog.top_level_surfaces();
        let surface = surfaces.first().expect("shipped catalog has a surface");
        let module_id = &surface.compiled.manifest.package.id;
        let catalog_entry = catalog.modules.get(module_id).unwrap();

        assert!(std::ptr::eq::<CompiledFrontendModule>(
            &*surface.compiled,
            &*catalog_entry.compiled,
        ));
    }

    #[test]
    fn compiled_public_prop_schema_validates_contribution_values() {
        let modules = shipped_frontend_modules();
        let module = modules
            .get("@mesh/navigation-bar")
            .expect("shipped navigation module");
        let compiled = compile_catalog_entry("@mesh/navigation-bar", module)
            .expect("navigation module compiles")
            .compiled;

        assert!(
            compiled
                .public_prop_schema()
                .iter()
                .any(|definition| definition.name == "blur_enabled")
        );

        let invalid = serde_json::Map::from_iter([(
            "blur_enabled".to_string(),
            serde_json::Value::String("not-a-bool".into()),
        )]);
        let error =
            validate_contribution_props("@mesh/navigation-bar:settings", &invalid, &compiled)
                .expect_err("invalid contribution prop accepted");
        assert!(error.contains("expects boolean"), "{error}");
    }

    fn copy_module_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_module_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    #[test]
    fn a_module_that_fails_to_parse_is_isolated_and_its_importers_keep_loading() {
        let mut modules = shipped_frontend_modules();
        let shipped = modules.get("@mesh/profile-menu").unwrap().path.clone();
        let temp = tempfile::tempdir().unwrap();
        let broken_dir = temp.path().join("profile-menu");
        copy_module_dir(&shipped, &broken_dir);
        let entry = broken_dir.join("src/main.mesh");
        let source = std::fs::read_to_string(&entry).unwrap();
        std::fs::write(&entry, format!("<<<<<<< HEAD\n{source}=======\n>>>>>>> theirs\n"))
            .unwrap();
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&broken_dir).unwrap();
        modules.insert(
            "@mesh/profile-menu".into(),
            ModuleInstance::new(loaded.manifest, broken_dir, loaded.path, loaded.source),
        );

        let catalog = FrontendCatalog::from_modules(&modules, None)
            .expect("one unparsable module must not reject the catalog");

        assert!(!catalog.modules.contains_key("@mesh/profile-menu"));
        assert!(catalog.module_failure("@mesh/profile-menu").is_some());
        assert!(
            catalog.modules.contains_key("@mesh/profile-switcher"),
            "the importer of the broken module keeps loading; {:?}",
            catalog.module_failure("@mesh/profile-switcher")
        );
        assert!(catalog.modules.contains_key("@mesh/navigation-bar"));
        let switcher = catalog.module("@mesh/profile-switcher").unwrap();
        let error = catalog
            .imported_component_module_id(&switcher.compiled.manifest, None, "ProfileMenu")
            .expect_err("the broken import resolves to the error widget");
        assert!(error.contains("not loaded"), "{error}");
    }

    #[test]
    fn compilation_fingerprint_tracks_parsed_source_even_if_file_changes_before_publication() {
        let module_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/frontend/settings");
        let manifest = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .unwrap()
            .manifest;
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("main.mesh");
        let child = temp.path().join("child.mesh");
        std::fs::write(&source, r#"<template><Child /></template><script lang="luau">local Child = require("./child.mesh")</script>"#).unwrap();
        std::fs::write(&child, "<template><text>old</text></template>").unwrap();
        let compiled = compile_frontend_entrypoint(&manifest, temp.path(), "main.mesh").unwrap();
        let original_revision = CompiledFrontendRevision::from_module(compiled.clone()).revision();
        std::fs::write(&child, "<template><text>new</text></template>").unwrap();
        let published: SharedCompiledFrontendModule = compiled.into();
        assert_eq!(published.compiled.revision(), original_revision);
        assert_ne!(published.source_fingerprint, source_fingerprint(&published.watched_paths));
    }

    #[cfg(unix)]
    #[test]
    fn watched_source_fingerprint_does_not_follow_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside.mesh");
        let link = temp.path().join("watched.mesh");
        std::fs::write(&target, "outside").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert_eq!(source_fingerprint(&[link]), None);
    }

    /// The Stage 1 gate at the catalog boundary: a module's contributed page is
    /// compiled and mounted with no module id hardcoded in the shell.
    #[test]
    fn contributed_settings_pages_mount_through_the_extension_point() {
        let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let graph = mesh_core_module::package::load_authoring_snapshot(test_module_graph_path())
            .expect("shipped graph loads");
        let modules = shipped_frontend_modules();
        let catalog = FrontendCatalog::from_modules(&modules, Some(&graph)).unwrap();

        let contributions =
            catalog.extension_point_contributions_for("@mesh/settings", "mesh.settings.page");
        assert!(
            contributions.iter().any(|contribution| {
                contribution.source_module_id == "@mesh/navigation-bar"
                    && contribution.contribution_id == "navigation-bar"
            }),
            "the settings host should receive the contributed page"
        );

        let compiled = catalog
            .contribution_entry("@mesh/navigation-bar", "navigation-bar")
            .expect("the contribution compiles as its own root");
        assert_eq!(
            compiled.source_path,
            workspace_root
                .join("modules/frontend/navigation-bar/src/settings.mesh")
                .canonicalize()
                .expect("shipped contribution source path canonicalizes")
        );
    }

    /// Profiles may mount component modules as roots, so a graph-backed
    /// catalog must compile enabled components alongside surface frontends
    /// while the legacy top-level surface set stays frontend-only.
    #[test]
    fn graph_backed_catalog_offers_component_modules_as_mountable_roots() {
        let graph = mesh_core_module::package::load_authoring_snapshot(test_module_graph_path())
            .expect("shipped graph loads");
        let modules = shipped_frontend_modules();
        let catalog = FrontendCatalog::from_modules(&modules, Some(&graph)).unwrap();

        let roots = catalog.mountable_roots();
        assert!(roots.contains_key("@mesh/navigation-bar"));
        let quick_settings = roots
            .get("@mesh/quick-settings")
            .expect("an enabled component module is a mountable root");
        assert_eq!(
            quick_settings.compiled.manifest.package.module_type,
            ModuleType::Component
        );
        assert!(
            !catalog
                .top_level_surfaces()
                .iter()
                .any(|entry| entry.compiled.manifest.package.id == "@mesh/quick-settings"),
            "components are not legacy auto-mounted surfaces"
        );
    }

    #[test]
    fn contribution_import_props_are_validated_at_the_catalog_boundary() {
        let (_temp, catalog) = catalog_with_navigation_contribution_source(
            r#"
<props>
{
    namespace = { type = "string" },
    title = { type = "string" },
}
</props>
<template><Settings invalid="true" /></template>
<script lang="luau">
local Settings = require("@mesh/settings")
</script>
"#,
        );

        assert!(
            catalog
                .contribution_entry("@mesh/navigation-bar", "navigation-bar")
                .is_none(),
            "invalid imported contribution props should prevent publication"
        );
        assert!(catalog.diagnostics().iter().any(|diagnostic| {
            diagnostic.module_id == "@mesh/navigation-bar"
                && diagnostic.contribution_id.as_deref() == Some("navigation-bar")
                && diagnostic
                    .message
                    .contains("has no public prop or field named `invalid`")
        }));
    }

    fn catalog_with_navigation_contribution_source(
        settings_source: &str,
    ) -> (tempfile::TempDir, FrontendCatalog) {
        catalog_with_contribution_source(
            "@mesh/navigation-bar",
            "src/settings.mesh",
            settings_source,
        )
    }

    /// The shipped catalog with `module_id` copied to a temporary directory
    /// whose contribution at `entry` holds `source`.
    fn catalog_with_contribution_source(
        module_id: &str,
        entry_path: &str,
        source: &str,
    ) -> (tempfile::TempDir, FrontendCatalog) {
        let settings_source = source;
        let graph = mesh_core_module::package::load_authoring_snapshot(test_module_graph_path())
            .expect("shipped graph loads");
        let mut modules = shipped_frontend_modules();
        let navigation = modules.remove(module_id).expect("shipped module");
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("src")).unwrap();
        std::fs::write(
            temp.path().join("src/main.mesh"),
            "<template><box /></template>",
        )
        .unwrap();
        for entries in graph.all_extension_point_contributions().values() {
            for entry in entries {
                if entry.source_module_id != module_id {
                    continue;
                }
                let path = temp.path().join(&entry.entry);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                let source = if entry.entry == entry_path {
                    settings_source
                } else {
                    "<template><text /></template>"
                };
                std::fs::write(path, source).unwrap();
            }
        }
        let mut manifest = (*navigation.manifest).clone();
        if manifest.entrypoints.main.as_deref() == Some(entry_path) {
            // Keep the module root compilable while its contribution fails.
            std::fs::write(
                temp.path().join("src/root.mesh"),
                "<template><box /></template>",
            )
            .unwrap();
            manifest.entrypoints.main = Some("src/root.mesh".into());
        }
        modules.insert(
            module_id.into(),
            ModuleInstance::new(
                manifest,
                temp.path().to_path_buf(),
                temp.path().join("module.json"),
                navigation.manifest_source,
            ),
        );

        let catalog = FrontendCatalog::from_modules(&modules, Some(&graph)).unwrap();
        (temp, catalog)
    }

    #[test]
    fn contribution_roots_must_declare_imported_interfaces() {
        let (_temp, catalog) = catalog_with_navigation_contribution_source(
            r#"
<template><text /></template>
<script lang="luau">
local unknown = require("mesh.unknown")
</script>
"#,
        );

        assert!(
            catalog
                .contribution_entry("@mesh/navigation-bar", "navigation-bar")
                .is_none()
        );
        assert!(catalog.diagnostics().iter().any(|diagnostic| {
            diagnostic.module_id == "@mesh/navigation-bar"
                && diagnostic.contribution_id.as_deref() == Some("navigation-bar")
                && diagnostic.message.contains("does not declare it")
        }));
    }

    #[test]
    fn contribution_roots_reject_incompatible_required_interface_ranges() {
        let (_temp, catalog) = catalog_with_contribution_source(
            "@mesh/volume-widget",
            "src/main.mesh",
            r#"
<template><text /></template>
<script lang="luau">
local audio = require("mesh.audio@>=2.0")
</script>
"#,
        );

        assert!(
            catalog
                .contribution_entry("@mesh/volume-widget", "volume")
                .is_none()
        );
        assert!(catalog.diagnostics().iter().any(|diagnostic| {
            diagnostic.module_id == "@mesh/volume-widget"
                && diagnostic.contribution_id.as_deref() == Some("volume")
                && diagnostic.message.contains("versions are incompatible")
        }));
    }

    #[test]
    fn source_reload_rejects_incompatible_contribution_interface_ranges() {
        let graph = mesh_core_module::package::load_authoring_snapshot(test_module_graph_path())
            .expect("shipped graph loads");
        let (temp, catalog) = catalog_with_contribution_source(
            "@mesh/volume-widget",
            "src/main.mesh",
            r#"
<props>
{
    namespace = { type = "string" },
    title = { type = "string" },
}
</props>
<template><text /></template>
"#,
        );
        let manifest = catalog
            .module("@mesh/volume-widget")
            .expect("volume widget is catalogued")
            .compiled
            .manifest
            .clone();
        let handle = FrontendCatalogHandle::from(catalog.clone());
        handle.replace_with_graph(catalog, None, &graph);
        let before = handle.snapshot();
        assert!(before.validation_graph.is_some());
        assert!(before.catalog.modules.contains_key("@mesh/volume-widget"));
        assert!(
            before
                .catalog
                .extension_point_entries
                .contains_key(&contribution_entry_key("@mesh/volume-widget", "volume"))
        );

        std::fs::write(
            temp.path().join("src/main.mesh"),
            r#"
<props>
{
    namespace = { type = "string" },
    title = { type = "string" },
}
</props>
<template><text /></template>
<script lang="luau">
local audio = require("mesh.audio@>=2.0")
</script>
"#,
        )
        .unwrap();
        let reloaded_contribution =
            compile_frontend_entrypoint(&manifest, temp.path(), "src/main.mesh")
                .expect("reloaded contribution compiles");
        assert_eq!(
            compiled_interface_imports(&reloaded_contribution),
            vec![("mesh.audio".into(), Some(">=2.0".into()))]
        );
        assert!(
            handle
                .snapshot()
                .catalog
                .validate_interface_imports("@mesh/volume-widget", &reloaded_contribution, &graph,)
                .is_err(),
            "incompatible contribution should fail graph validation"
        );
        let error = handle
            .reload_module("@mesh/volume-widget", &manifest, temp.path())
            .expect_err("incompatible contribution interface range was reloaded");
        assert!(error.to_string().contains("versions are incompatible"));
        let after = handle.snapshot();
        assert_eq!(after.version, before.version);
        assert_eq!(
            after
                .catalog
                .contribution_entry("@mesh/volume-widget", "volume")
                .expect("last-known-good contribution remains published")
                .source_path,
            temp.path()
                .join("src/main.mesh")
                .canonicalize()
                .expect("contribution path canonicalizes")
        );
    }

    #[test]
    fn graph_only_catalog_rebuild_reuses_unchanged_compilations() {
        let modules = shipped_frontend_modules();
        let initial = FrontendCatalog::from_modules(&modules, None).unwrap();
        let rebuilt =
            FrontendCatalog::from_modules_reusing(&modules, None, Some(&initial)).unwrap();

        assert_eq!(initial.modules.len(), rebuilt.modules.len());
        for (module_id, initial_entry) in &initial.modules {
            let rebuilt_entry = rebuilt.modules.get(module_id).unwrap();
            assert!(std::ptr::eq::<CompiledFrontendModule>(
                &*initial_entry.compiled,
                &*rebuilt_entry.compiled,
            ));
        }
    }

    #[test]
    fn conditional_publication_and_restore_use_fresh_versions() {
        let handle = FrontendCatalogHandle::default();
        let base = handle.snapshot().version;
        assert!(
            handle
                .publish_if_current(base, FrontendCatalog::default(), &[])
                .is_some()
        );
        assert!(
            handle
                .publish_if_current(base, FrontendCatalog::default(), &[])
                .is_none(),
            "a publication built from an older version must not overwrite"
        );

        let published = handle.snapshot();
        let previous = FrontendCatalogState {
            version: base,
            ..published.clone()
        };
        assert!(handle.restore_if_current(published.version, previous));
        assert_ne!(handle.snapshot().version, base);
        assert!(handle.snapshot().version != published.version);
    }

    #[test]
    fn stale_catalog_rollback_cannot_replace_a_newer_generation() {
        use std::sync::{Arc, Barrier};

        let handle = FrontendCatalogHandle::default();
        let stale_state = handle.replace(FrontendCatalog::default(), Some("@test/stale"));
        let candidate_version = stale_state.version.wrapping_add(1);
        let ready = Arc::new(Barrier::new(2));
        let continue_rollback = Arc::new(Barrier::new(2));
        let rollback_handle = handle.clone();
        let rollback_ready = ready.clone();
        let rollback_continue = continue_rollback.clone();
        let rollback = std::thread::spawn(move || {
            rollback_ready.wait();
            rollback_continue.wait();
            rollback_handle.restore_if_current(candidate_version, stale_state)
        });

        ready.wait();
        let newer_state = handle.replace(FrontendCatalog::default(), Some("@test/newer"));
        continue_rollback.wait();
        assert!(!rollback.join().unwrap());

        let current = handle.snapshot();
        assert_eq!(current.version, newer_state.version.wrapping_add(1));
        assert!(current.changed_modules.contains("@test/newer"));
        assert!(!current.changed_modules.contains("@test/stale"));
    }

    #[test]
    fn invalid_source_is_scoped_to_one_catalog_entry() {
        let mut modules = shipped_frontend_modules();
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("src")).unwrap();

        let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let manifest = std::fs::read_to_string(
            workspace_root.join("modules/frontend/debug-inspector/module.json"),
        )
        .unwrap()
        .replace("@mesh/debug-inspector", "@test/broken");
        std::fs::write(temp.path().join("module.json"), manifest).unwrap();
        std::fs::write(temp.path().join("src/main.mesh"), "<template><").unwrap();

        let loaded = mesh_core_module::manifest::load_canonical_manifest(temp.path()).unwrap();
        let module_id = loaded.manifest.package.id.clone();
        modules.insert(
            module_id.clone(),
            ModuleInstance::new(
                loaded.manifest,
                temp.path().to_path_buf(),
                loaded.path,
                loaded.source,
            ),
        );

        let catalog = FrontendCatalog::from_modules(&modules, None).unwrap();

        assert!(catalog.module("@mesh/debug-inspector").is_some());
        assert!(catalog.module(&module_id).is_none());
        assert!(catalog.diagnostics().iter().any(|diagnostic| {
            diagnostic.module_id == module_id
                && diagnostic.contribution_id.is_none()
                && diagnostic.source_path == temp.path()
                && diagnostic.category == mesh_core_diagnostics::DiagnosticCategory::Parse
                && diagnostic.source_file == Some(temp.path().join("src/main.mesh"))
                && diagnostic
                    .source_span
                    .is_some_and(|span| span.end > span.start)
                && diagnostic
                    .message
                    .contains("failed to compile frontend module")
        }));
    }

    // cargo test -p mesh-core-shell --release --lib shared_compiled_handle_clone_beats_deep_clone -- --ignored --nocapture
    #[test]
    #[ignore = "release-only compiled frontend ownership benchmark"]
    fn shared_compiled_handle_clone_beats_deep_clone() {
        use std::hint::black_box;
        use std::time::Instant;

        let modules = shipped_frontend_modules();
        let catalog = FrontendCatalog::from_modules(&modules, None).unwrap();
        let surface = catalog
            .top_level_surfaces()
            .into_iter()
            .next()
            .expect("shipped catalog has a surface");
        let iterations = 1_000;

        let started = Instant::now();
        for _ in 0..iterations {
            black_box((*surface.compiled).clone());
        }
        let deep_clone = started.elapsed();

        let started = Instant::now();
        for _ in 0..iterations {
            black_box(surface.compiled.clone());
        }
        let shared_clone = started.elapsed();

        eprintln!(
            "compiled frontend clone over {iterations} iterations: deep {deep_clone:?}, shared {shared_clone:?}"
        );
        assert!(shared_clone < deep_clone);
    }
}

fn validate_imported_component_nodes(
    nodes: &[mesh_core_component::template::TemplateNode],
    alias: &str,
    target: &mesh_core_component::ComponentFile,
    public_props: &[mesh_core_component::PropDef],
    owner_path: &Path,
) -> Result<(), mesh_core_frontend::CompileFrontendError> {
    use mesh_core_component::template::TemplateNode;

    for node in nodes {
        match node {
            TemplateNode::Component(reference) => {
                if reference.name == alias {
                    mesh_core_frontend::validate_component_import_props(
                        reference,
                        target,
                        public_props,
                        owner_path,
                    )?;
                }
                validate_imported_component_nodes(
                    &reference.children,
                    alias,
                    target,
                    public_props,
                    owner_path,
                )?;
            }
            TemplateNode::Element(element) => validate_imported_component_nodes(
                &element.children,
                alias,
                target,
                public_props,
                owner_path,
            )?,
            TemplateNode::If(if_node) => {
                validate_imported_component_nodes(
                    &if_node.then_children,
                    alias,
                    target,
                    public_props,
                    owner_path,
                )?;
                validate_imported_component_nodes(
                    &if_node.else_children,
                    alias,
                    target,
                    public_props,
                    owner_path,
                )?;
            }
            TemplateNode::For(for_node) => validate_imported_component_nodes(
                &for_node.children,
                alias,
                target,
                public_props,
                owner_path,
            )?,
            TemplateNode::Slot(slot) => validate_imported_component_nodes(
                &slot.children,
                alias,
                target,
                public_props,
                owner_path,
            )?,
            TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
        }
    }
    Ok(())
}

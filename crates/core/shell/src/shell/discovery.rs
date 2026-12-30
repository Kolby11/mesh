use super::types::watched_source_mtime;
use super::*;
use mesh_core_frontend_runtime::FrontendSurfaceComponent;
use mesh_core_frontend_runtime::catalog::{FrontendCatalog, FrontendCatalogHandle};
use mesh_core_module::{ModuleHealthRecord, ModuleHealthState};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(in crate::shell) fn installed_module_graph_path() -> PathBuf {
    #[cfg(test)]
    if std::env::var_os("MESH_MODULE_GRAPH_PATH").is_none() {
        return test_module_graph_path().to_path_buf();
    }
    mesh_core_config::default_module_graph_path()
}

#[cfg(test)]
pub(in crate::shell) fn test_module_graph_path() -> &'static Path {
    static GRAPH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    GRAPH.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let dir =
            std::env::temp_dir().join(format!("mesh-shell-test-graph-{}", std::process::id()));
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

/// Load a candidate graph. Once a graph is committed, a module whose
/// `module.json` stops loading keeps its committed manifest, so saving a
/// half-finished edit does not deactivate it.
pub(in crate::shell) fn load_installed_module_graph_candidate(
    root_module_graph_path: &Path,
    committed: Option<&InstalledModuleGraph>,
) -> Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError> {
    #[cfg(test)]
    AUTHORING_GRAPH_LOADS.with(|count| count.set(count.get() + 1));
    match committed {
        Some(committed) => mesh_core_module::package::load_authoring_snapshot_retaining(
            root_module_graph_path,
            None,
            committed,
        ),
        None => mesh_core_module::package::load_authoring_snapshot(root_module_graph_path),
    }
}

pub(in crate::shell) fn prepare_locale_for_settings(
    current: &LocaleEngine,
    settings: &ShellSettings,
    graph: &InstalledModuleGraph,
) -> Result<LocaleEngine, ShellRunError> {
    let mut candidate = prepare_locale_selection(current, settings)?;
    let (sources, defaults) =
        graph_i18n_catalog_sources(graph).map_err(ShellRunError::LocaleCatalog)?;
    let prepared = candidate
        .prepare_catalog_snapshot_off_thread(sources, defaults)
        .map_err(|error| ShellRunError::LocaleCatalog(error.to_string()))?;
    log_locale_catalog_diagnostics(prepared.diagnostics());
    candidate.replace_catalog_snapshot(prepared.snapshot());
    Ok(candidate)
}

fn prepare_locale_selection(
    current: &LocaleEngine,
    settings: &ShellSettings,
) -> Result<LocaleEngine, ShellRunError> {
    let settings = mesh_core_config::resolve_shell_locale_settings(settings);
    let requested = mesh_core_locale::LocaleSelection::try_new(
        settings.i18n.locale,
        settings.i18n.fallback_locale,
        1,
    )
    .map_err(|error| ShellRunError::LocaleCatalog(error.to_string()))?;
    let revision = if requested.active() == current.current()
        && requested.fallback() == current.fallback_locale()
    {
        current.revision()
    } else {
        current.revision().saturating_add(1)
    };
    let selection = mesh_core_locale::LocaleSelection::try_new(
        requested.active(),
        requested.fallback(),
        revision,
    )
    .map_err(|error| ShellRunError::LocaleCatalog(error.to_string()))?;
    let mut candidate = current.clone();
    candidate.replace_selection(&selection);
    Ok(candidate)
}

#[cfg(test)]
thread_local! {
    pub(in crate::shell) static AUTHORING_GRAPH_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(in crate::shell) fn graph_i18n_catalog_sources(
    graph: &InstalledModuleGraph,
) -> Result<
    (
        Vec<mesh_core_locale::CatalogSource>,
        HashMap<String, String>,
    ),
    String,
> {
    graph.locale_catalog_sources()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::shell) struct ResourceAsset {
    pub module_id: String,
    pub id: String,
    pub handle: mesh_core_resources::ResourceAssetHandle,
}

#[derive(Debug, Clone)]
pub(in crate::shell) struct ResourceSnapshot {
    pub revision: u64,
    /// The host roots, metadata, and font database captured for this active
    /// graph/profile generation. It is the only host-resource view used by
    /// the committed icon and font resolvers.
    pub host_catalog: std::sync::Arc<mesh_core_resources::SystemResourceCatalog>,
    /// Mutable only for resolver caches; the bindings and captured host
    /// catalog are replaced by swapping this whole handle at commit.
    pub icon_registry: mesh_core_icon::IconRegistryHandle,
    pub icon_assets: Vec<ResourceAsset>,
    pub font_assets: Vec<ResourceAsset>,
    pub sounds: mesh_core_resources::SoundRegistry,
    /// Sounds that sound packs declare and cannot play: module id and reason.
    pub sound_problems: Vec<(String, String)>,
}

impl Default for ResourceSnapshot {
    fn default() -> Self {
        let host_catalog = std::sync::Arc::new(mesh_core_resources::SystemResourceCatalog::empty());
        let icon_registry = std::sync::Arc::new(std::sync::Mutex::new(
            mesh_core_icon::IconRegistry::from_catalog(host_catalog.clone())
                .expect("empty icon registry should be valid"),
        ));
        Self {
            revision: 0,
            host_catalog,
            icon_registry,

            icon_assets: Vec::new(),
            font_assets: Vec::new(),
            sounds: Default::default(),
            sound_problems: Vec::new(),
        }
    }
}

pub(in crate::shell) struct PreparedResourceSnapshot {
    pub(in crate::shell) generation: u64,
    pub(in crate::shell) resource_lease: Option<mesh_core_resources::ResourcePreparationLease>,
    pub snapshot: ResourceSnapshot,
    pub explanation: super::resource_explanation::ResourceExplanation,
    pub font_registry: mesh_core_resources::FontRegistry,
}

/// Bind the cues of one sound pack to files that exist and are sounds. A cue
/// that does not hold up is reported and left out, so the lookup continues
/// with the next stand-in or theme.
fn prepare_sound_pack(
    module_id: String,
    root: &std::path::Path,
    section: mesh_core_module::manifest::SoundPackSection,
    problems: &mut Vec<(String, String)>,
) -> mesh_core_resources::SoundPackBindings {
    use mesh_core_module::manifest::{SoundCue, SoundCueDetail};
    use mesh_core_resources::{ResourceAssetHandle, SoundBinding, SoundFileError, SoundTarget};

    let mut cues = std::collections::BTreeMap::new();
    for (name, cue) in section.cues {
        let detail = match cue {
            SoundCue::File(file) => SoundCueDetail {
                file: Some(file),
                ..Default::default()
            },
            SoundCue::Detailed(detail) => detail,
        };
        let target = if let Some(file) = &detail.file {
            let checked = ResourceAssetHandle::new(root, file)
                .map_err(SoundFileError::from)
                .and_then(|handle| mesh_core_resources::check_pack_sound(&handle));
            match checked {
                Ok(path) => SoundTarget::File(path),
                Err(error) => {
                    problems.push((module_id.clone(), format!("cue '{name}': {error}")));
                    continue;
                }
            }
        } else if let Some(cue) = detail.cue {
            SoundTarget::Cue(cue)
        } else if let Some((theme, name)) =
            detail.host.as_deref().and_then(|host| host.split_once('/'))
        {
            SoundTarget::Host {
                theme: theme.to_owned(),
                name: name.to_owned(),
            }
        } else {
            SoundTarget::Silent
        };
        cues.insert(
            name,
            SoundBinding {
                target,
                gain: detail.gain.unwrap_or(1.0),
            },
        );
    }
    mesh_core_resources::SoundPackBindings {
        module_id,
        label: section.label.unwrap_or_else(|| section.id.clone()),
        pack_id: section.id,
        inherits: section.inherits,
        cues,
    }
}

fn resource_asset_explanation(
    id: impl Into<String>,
    path: &std::path::Path,
    prepared: bool,
) -> mesh_core_resources::ResourceAssetExplanation {
    resource_asset_explanation_with_fingerprint(
        id,
        path,
        mesh_core_resources::resource_fingerprint(path),
        prepared,
    )
}

fn resource_asset_explanation_with_fingerprint(
    id: impl Into<String>,
    path: &std::path::Path,
    fingerprint: Option<mesh_core_resources::ResourceFingerprint>,
    prepared: bool,
) -> mesh_core_resources::ResourceAssetExplanation {
    mesh_core_resources::ResourceAssetExplanation {
        id: id.into(),
        path: path.display().to_string(),
        fingerprint,
        prepared,
    }
}

pub(in crate::shell) fn icon_resolution_explanation(
    module_id: &str,
    semantic_name: &str,
    required: bool,
    resolution: mesh_core_icon::IconResolution,
    prepared: bool,
) -> mesh_core_resources::ResourceResolutionExplanation {
    match resolution {
        mesh_core_icon::IconResolution::Found {
            provenance, target, ..
        } => {
            let asset = match target {
                mesh_core_icon::ResolvedTarget::File(path) => {
                    Some(resource_asset_explanation("resolved-icon", &path, prepared))
                }
                mesh_core_icon::ResolvedTarget::Glyph {
                    font_path,
                    font_fingerprint,
                    ..
                } => Some(resource_asset_explanation_with_fingerprint(
                    "resolved-glyph",
                    &font_path,
                    font_fingerprint,
                    prepared,
                )),
            };
            mesh_core_resources::ResourceResolutionExplanation {
                module_id: module_id.into(),
                semantic_name: semantic_name.into(),
                required,
                status: "found".into(),
                owner_module: provenance.owner_module,
                pack_id: provenance.pack_id,
                candidate: Some(provenance.candidate),
                fallback_stage: Some(provenance.fallback_stage),
                tried: Vec::new(),
                asset,
            }
        }
        mesh_core_icon::IconResolution::Missing { tried, .. } => {
            mesh_core_resources::ResourceResolutionExplanation {
                module_id: module_id.into(),
                semantic_name: semantic_name.into(),
                required,
                status: "missing".into(),
                owner_module: None,
                pack_id: None,
                candidate: None,
                fallback_stage: None,
                tried,
                asset: None,
            }
        }
    }
}

fn resource_explanation_snapshot(
    revision: u64,
    host_catalog: &mesh_core_resources::SystemResourceCatalog,
    icon_chain: &[String],
    font_registry: &mesh_core_resources::FontRegistry,
    icon_packs: &[mesh_core_icon::IconPackBindings],
    frontends: &[(String, mesh_core_icon::FrontendIconBindings)],
    icon_requirements: &[(String, String, bool)],
    icon_assets: &[ResourceAsset],
    font_assets: &[ResourceAsset],
    shell_default_icon_pack: Option<&str>,
) -> super::resource_explanation::ResourceExplanation {
    let mut explanation =
        mesh_core_resources::ResourceExplanationSnapshot::from_catalog(host_catalog);
    explanation.revision = revision;

    explanation
        .icons
        .available
        .extend(icon_chain.iter().cloned());
    explanation.icons.available.extend(
        icon_packs
            .iter()
            .flat_map(|pack| [pack.module_id.clone(), pack.pack_id.clone()]),
    );
    explanation.icons.available.sort();
    explanation.icons.available.dedup();
    explanation.icons.contributions = icon_assets
        .iter()
        .map(|asset| resource_asset_explanation(&asset.id, &asset.handle.candidate_path(), true))
        .collect();
    explanation.icons.chain = icon_chain
        .iter()
        .enumerate()
        .filter_map(|(chain_position, module_id)| {
            let pack = icon_packs
                .iter()
                .find(|pack| &pack.module_id == module_id)?;
            let mappings = pack.mapping_explanations();

            let mut assets = Vec::new();
            for (alias, font) in &pack.font_aliases {
                if let Some(path) = font.resolved_font_path.as_ref() {
                    assets.push(resource_asset_explanation_with_fingerprint(
                        format!("font:{alias}"),
                        path,
                        font.font_fingerprint,
                        font.prepared_font.is_some(),
                    ));
                }
                if let Some(path) = font.glyph_map_path.as_ref() {
                    assets.push(resource_asset_explanation(
                        format!("glyph-map:{alias}"),
                        path,
                        font.prepared_glyphs.is_some(),
                    ));
                }
            }
            assets.sort_by(|left, right| left.id.cmp(&right.id));
            Some(mesh_core_resources::ResourcePackExplanation {
                module_id: pack.module_id.clone(),
                pack_id: pack.pack_id.clone(),
                chain_position,
                status: "selected".into(),
                assets,
                mappings,
                script_coverage: Vec::new(),
            })
        })
        .collect();

    let font_pack_bindings = font_registry.pack_bindings();
    let effective_font_chain = font_registry.effective_pack_chain();
    explanation.fonts.available = font_pack_bindings
        .iter()
        .flat_map(|pack| [pack.module_id.clone(), pack.pack_id.clone()])
        .collect();
    explanation.fonts.available.sort();
    explanation.fonts.available.dedup();
    explanation.fonts.contributions = font_assets
        .iter()
        .map(|asset| resource_asset_explanation(&asset.id, &asset.handle.candidate_path(), true))
        .collect();
    explanation.fonts.chain = effective_font_chain
        .iter()
        .enumerate()
        .filter_map(|(chain_position, pack_id)| {
            let pack = font_pack_bindings
                .iter()
                .find(|pack| &pack.pack_id == pack_id)?;
            let mut mappings = pack
                .mappings
                .iter()
                .map(
                    |(semantic_name, family)| mesh_core_resources::ResourceMappingExplanation {
                        semantic_name: semantic_name.clone(),
                        target: family.clone(),
                        multicolor: false,
                        owner_module: pack.module_id.clone(),
                        fallback_stage: "font-chain".into(),
                    },
                )
                .collect::<Vec<_>>();
            mappings.sort_by(|left, right| left.semantic_name.cmp(&right.semantic_name));
            let mut script_coverage = pack.covers.keys().cloned().collect::<Vec<_>>();
            script_coverage.extend(
                pack.faces
                    .iter()
                    .flat_map(|face| face.coverage.iter().cloned()),
            );
            script_coverage.sort();
            script_coverage.dedup();
            let mut assets = pack
                .faces
                .iter()
                .map(|face| {
                    resource_asset_explanation(
                        format!("face:{}", face.family),
                        &face.asset.candidate_path(),
                        true,
                    )
                })
                .collect::<Vec<_>>();
            assets.sort_by(|left, right| left.id.cmp(&right.id));
            Some(mesh_core_resources::ResourcePackExplanation {
                module_id: pack.module_id.clone(),
                pack_id: pack.pack_id.clone(),
                chain_position,
                status: "selected".into(),
                assets,
                mappings,
                script_coverage,
            })
        })
        .collect();

    let icon_frontend_chains = frontends
        .iter()
        .map(|(module_id, bindings)| {
            (
                module_id.clone(),
                bindings.effective_chain(shell_default_icon_pack),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let font_frontend_chains = font_registry
        .frontend_effective_pack_chains()
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let mut frontend_ids = icon_frontend_chains
        .keys()
        .chain(font_frontend_chains.keys())
        .cloned()
        .collect::<Vec<_>>();
    frontend_ids.sort();
    frontend_ids.dedup();
    explanation.frontends = frontend_ids
        .into_iter()
        .map(
            |module_id| mesh_core_resources::ResourceFrontendExplanation {
                icon_chain: icon_frontend_chains
                    .get(&module_id)
                    .cloned()
                    .unwrap_or_default(),
                font_chain: font_frontend_chains
                    .get(&module_id)
                    .cloned()
                    .unwrap_or_default(),
                module_id,
            },
        )
        .collect();

    let known_pack_ids = icon_packs
        .iter()
        .flat_map(|pack| [pack.module_id.as_str(), pack.pack_id.as_str()])
        .collect::<HashSet<_>>();
    let known_host_themes = host_catalog
        .icon_themes
        .iter()
        .filter(|theme| !theme.hidden)
        .map(|theme| theme.id.as_str())
        .collect::<HashSet<_>>();
    for (module_id, bindings) in frontends {
        for pack_id in bindings.effective_chain(shell_default_icon_pack) {
            if !known_pack_ids.contains(pack_id.as_str())
                && !known_host_themes.contains(pack_id.as_str())
            {
                explanation.diagnostics.push(
                    mesh_core_resources::ResourceExplanationDiagnostic {
                        severity: "error".into(),
                        code: "missing_icon_chain_pack".into(),
                        module_id: Some(module_id.clone()),
                        pack_id: Some(pack_id.clone()),
                        message: format!(
                            "frontend '{module_id}' effective icon chain references unavailable pack '{pack_id}'"
                        ),
                    },
                );
            }
        }
    }
    if let Some(pack_id) = shell_default_icon_pack
        && !known_pack_ids.contains(pack_id)
        && !known_host_themes.contains(pack_id)
    {
        explanation
            .diagnostics
            .push(mesh_core_resources::ResourceExplanationDiagnostic {
                severity: "error".into(),
                code: "missing_shell_default_icon_pack".into(),
                module_id: None,
                pack_id: Some(pack_id.into()),
                message: format!(
                    "shell default icon pack '{pack_id}' is not present in the canonical snapshot"
                ),
            });
    }

    let icon_registry =
        mesh_core_icon::IconRegistry::from_catalog(std::sync::Arc::new(host_catalog.clone()))
            .ok()
            .and_then(|mut registry| {
                registry
                    .replace_bindings(
                        icon_packs.to_vec(),
                        frontends.to_vec(),
                        shell_default_icon_pack.map(str::to_owned),
                    )
                    .ok()
                    .map(|()| registry)
            });
    let icon_diagnostics_at = explanation.diagnostics.len();
    for (pack_id, family) in font_registry.missing_requirements() {
        let module_id = font_pack_bindings
            .iter()
            .find(|pack| pack.pack_id == pack_id)
            .map(|pack| pack.module_id.clone());
        explanation
            .diagnostics
            .push(mesh_core_resources::ResourceExplanationDiagnostic {
                severity: "warning".into(),
                code: "missing_host_font".into(),
                module_id,
                pack_id: Some(pack_id.clone()),
                message: format!(
                    "font pack '{pack_id}' requires host family '{family}'; resolver will use system fallback"
                ),
            });
    }
    let Some(registry) = icon_registry else {
        return super::resource_explanation::ResourceExplanation::complete(explanation);
    };
    let mut effective_requirements = BTreeMap::<(String, String), bool>::new();
    for (module_id, semantic_name, required) in icon_requirements {
        effective_requirements
            .entry((module_id.clone(), semantic_name.clone()))
            .and_modify(|existing| *existing |= *required)
            .or_insert(*required);
    }
    super::resource_explanation::ResourceExplanation::with_icon_resolutions(
        explanation,
        registry,
        effective_requirements
            .into_iter()
            .map(|((module_id, semantic_name), required)| (module_id, semantic_name, required))
            .collect(),
        icon_diagnostics_at,
    )
}

/// A worker-owned resource candidate that can be polled by a non-blocking
/// profile transition. Dropping an unfinished job requests cancellation and does
/// not wait: the worker stops at its next token check and publishes nothing.
pub(in crate::shell) struct ResourcePreparationJob {
    worker: Option<std::thread::JoinHandle<Result<PreparedResourceSnapshot, ShellRunError>>>,
    token: mesh_core_resources::ResourcePreparationToken,
    lease: Option<mesh_core_resources::ResourcePreparationLease>,
}

impl ResourcePreparationJob {
    #[cfg(test)]
    pub(in crate::shell) fn from_test_worker(
        worker: std::thread::JoinHandle<Result<PreparedResourceSnapshot, ShellRunError>>,
        lease: mesh_core_resources::ResourcePreparationLease,
    ) -> Self {
        Self {
            worker: Some(worker),
            token: lease.token().clone(),
            lease: Some(lease),
        }
    }

    pub(in crate::shell) fn generation(&self) -> u64 {
        self.lease
            .as_ref()
            .map_or(0, mesh_core_resources::ResourcePreparationLease::generation)
    }

    pub(in crate::shell) fn is_finished(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
    }

    pub(in crate::shell) fn cancel(&self) {
        self.token.cancel();
    }

    pub(in crate::shell) fn try_wait(
        &mut self,
    ) -> Option<Result<PreparedResourceSnapshot, ShellRunError>> {
        if !self.is_finished() {
            return None;
        }
        Some(self.join_worker())
    }

    pub(in crate::shell) fn wait(&mut self) -> Result<PreparedResourceSnapshot, ShellRunError> {
        if let Some(result) = self.try_wait() {
            result
        } else {
            self.join_worker()
        }
    }

    pub(in crate::shell) fn retire(&self) {
        if let Some(lease) = self.lease.as_ref() {
            lease.retire();
        }
    }

    fn join_worker(&mut self) -> Result<PreparedResourceSnapshot, ShellRunError> {
        let worker = self
            .worker
            .take()
            .ok_or_else(|| ShellRunError::FrontendComposition {
                message: "resource preparation job was already completed".into(),
            })?;
        let lease = self
            .lease
            .take()
            .ok_or_else(|| ShellRunError::FrontendComposition {
                message: "resource preparation generation was already released".into(),
            })?;
        let result = match worker.join() {
            Ok(result) => result,
            Err(_) => {
                lease.retire();
                return Err(ShellRunError::FrontendComposition {
                    message: "resource preparation worker panicked".into(),
                });
            }
        };
        match result {
            Ok(mut prepared) => {
                prepared.generation = lease.generation();
                prepared.resource_lease = Some(lease);
                Ok(prepared)
            }
            Err(error) => {
                lease.retire();
                Err(error)
            }
        }
    }
}

impl Drop for ResourcePreparationJob {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.cancel();
        }
        if let Some(lease) = self.lease.as_ref() {
            lease.retire();
        }
    }
}

impl Drop for PreparedResourceSnapshot {
    fn drop(&mut self) {
        if let Some(lease) = self.resource_lease.as_ref() {
            lease.retire();
        }
    }
}

impl Shell {
    pub(in crate::shell) fn prepare_resource_snapshot(
        &self,
        graph: &InstalledModuleGraph,
        settings_store: &SettingsStore,
    ) -> Result<PreparedResourceSnapshot, ShellRunError> {
        let mut job = self.start_resource_preparation_job(graph, settings_store)?;
        let generation = job.generation();
        let result = job.wait();
        match result {
            Ok(prepared)
                if prepared
                    .resource_lease
                    .as_ref()
                    .is_some_and(mesh_core_resources::ResourcePreparationLease::is_current) =>
            {
                Ok(prepared)
            }
            Ok(_) => {
                job.retire();
                Err(ShellRunError::FrontendComposition {
                    message: format!("resource preparation generation {generation} was superseded"),
                })
            }
            Err(error) => {
                job.retire();
                Err(error)
            }
        }
    }

    /// Start resource preparation without waiting for the worker. The job
    /// owns the active generation lease, so starting a newer job cancels this
    /// candidate and makes its eventual result ineligible for publication.
    pub(in crate::shell) fn start_resource_preparation_job(
        &self,
        graph: &InstalledModuleGraph,
        settings_store: &SettingsStore,
    ) -> Result<ResourcePreparationJob, ShellRunError> {
        let lease = self.resource_preparation.begin();
        let result =
            self.start_resource_preparation_job_with_lease(graph, settings_store, lease.clone());
        if result.is_err() {
            lease.retire();
        }
        result
    }

    fn start_resource_preparation_job_with_lease(
        &self,
        graph: &InstalledModuleGraph,
        settings_store: &SettingsStore,
        lease: mesh_core_resources::ResourcePreparationLease,
    ) -> Result<ResourcePreparationJob, ShellRunError> {
        let cancellation = lease.token().clone();
        let icon_chain = graph.icon_pack_chain().to_vec();
        let font_chain = graph.font_pack_chain().to_vec();
        let shell_font_chain = settings_store.shell().fonts.packs.clone();
        let shell_default_icon_pack = settings_store.shell().icons.default_pack.clone();
        let icon_ids = icon_chain
            .iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        let font_ids = font_chain
            .iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        let icon_contributions = graph.contributed_icons().to_vec();
        let font_contributions = graph.contributed_fonts().to_vec();
        let icon_requirements = graph
            .icon_requirements()
            .iter()
            .map(|requirement| {
                (
                    requirement.module_id.clone(),
                    requirement.name.clone(),
                    requirement.required,
                )
            })
            .collect::<Vec<_>>();

        let mut pack_inputs = Vec::new();
        for module_id in &icon_chain {
            let module =
                graph
                    .module(module_id)
                    .ok_or_else(|| ShellRunError::FrontendComposition {
                        message: format!("icon-pack {module_id} disappeared from the graph"),
                    })?;
            let root = module.manifest_path.parent().ok_or_else(|| {
                ShellRunError::FrontendComposition {
                    message: format!("icon-pack {module_id} has no module root"),
                }
            })?;
            let section = module.manifest.mesh.icon_pack().cloned().ok_or_else(|| {
                ShellRunError::FrontendComposition {
                    message: format!(
                        "icon-pack {module_id} is selected but has no mesh.contributes.icons declaration"
                    ),
                }
            })?;
            pack_inputs.push((module_id.clone(), root.to_path_buf(), section));
        }

        let mut font_pack_inputs = Vec::new();
        for module_id in &font_chain {
            let module =
                graph
                    .module(module_id)
                    .ok_or_else(|| ShellRunError::FrontendComposition {
                        message: format!("font-pack {module_id} disappeared from the graph"),
                    })?;
            let section = module.manifest.mesh.font_pack.clone().ok_or_else(|| {
                ShellRunError::FrontendComposition {
                    message: format!(
                        "font-pack {module_id} is selected but has no mesh.font_pack declaration"
                    ),
                }
            })?;
            let root = module.manifest_path.parent().ok_or_else(|| {
                ShellRunError::FrontendComposition {
                    message: format!("font-pack {module_id} has no module root"),
                }
            })?;
            font_pack_inputs.push((module_id.clone(), root.to_path_buf(), section));
        }

        let sound_chain = graph.sound_pack_chain().to_vec();
        let sound_pack_inputs = graph
            .enabled_modules()
            .into_iter()
            .filter_map(|module| {
                Some((
                    module.id.clone(),
                    module.manifest_path.parent()?.to_path_buf(),
                    module.manifest.mesh.sound_pack.clone()?,
                ))
            })
            .collect::<Vec<_>>();

        let mut frontends = Vec::new();
        let mut font_frontends = Vec::new();
        for module in graph.enabled_modules() {
            if module.kind != ModuleKind::Ui {
                continue;
            }
            let overrides =
                ModuleSettingsOverrides::from_namespace(&settings_store.namespace(&module.id));
            let author = module
                .manifest
                .mesh
                .icons
                .as_ref()
                .map(|icons| icons.overrides.clone())
                .unwrap_or_default();
            let ignore_default_frontend = module
                .manifest
                .mesh
                .icons
                .as_ref()
                .is_some_and(|icons| icons.ignore_shell_default);
            let user = overrides.icons.as_ref();
            frontends.push((
                module.id.clone(),
                mesh_core_icon::FrontendIconBindings {
                    declared_pack_chain: module.manifest.mesh.uses.resources.icons.clone(),
                    author_overrides: author,
                    user_pack_chain: user.and_then(|icons| icons.use_packs.clone()),
                    user_overrides: user
                        .map(|icons| icons.overrides.clone())
                        .unwrap_or_default(),
                    ignore_shell_default_frontend: ignore_default_frontend,
                    ignore_shell_default_user: user.is_some_and(|icons| icons.ignore_shell_default),
                },
            ));
            let font_author = module
                .manifest
                .mesh
                .fonts
                .as_ref()
                .map(|fonts| fonts.overrides.clone())
                .unwrap_or_default();
            let font_user = overrides.fonts.as_ref();
            font_frontends.push((
                module.id.clone(),
                mesh_core_resources::FontFrontendBindings {
                    declared_pack_chain: module.manifest.mesh.uses.resources.fonts.clone(),
                    author_overrides: font_author.into_iter().collect(),
                    user_pack_chain: font_user.and_then(|fonts| fonts.use_packs.clone()),
                    user_overrides: font_user
                        .map(|fonts| fonts.overrides.clone())
                        .unwrap_or_default()
                        .into_iter()
                        .collect(),
                },
            ));
        }

        let previous_icons = self.resource_snapshot.icon_registry.clone();
        let revision = self.resource_snapshot.revision.saturating_add(1);
        let worker_cancellation = cancellation.clone();
        let worker = std::thread::Builder::new()
            .name("mesh-resource-prepare".into())
            .spawn(move || {
                if worker_cancellation.is_cancelled() {
                    return Err(ShellRunError::FrontendComposition {
                        message: "resource preparation cancelled".into(),
                    });
                }
                // Capture host roots once for this candidate. Every icon and
                // font operation below receives this immutable catalog rather
                // than consulting process-wide discovery state.
                let host_catalog = std::sync::Arc::new(
                    mesh_core_resources::discover_system_resources(),
                );
                if worker_cancellation.is_cancelled() {
                    return Err(ShellRunError::FrontendComposition {
                        message: "resource preparation cancelled".into(),
                    });
                }
                let asset_paths =
                    |resources: Vec<mesh_core_module::package::ContributedPathResource>,
                     selected: std::collections::HashSet<String>| {
                        resources
                            .into_iter()
                            .filter(|resource| selected.contains(&resource.module_id))
                            .map(|resource| {
                                if worker_cancellation.is_cancelled() {
                                    return Err(ShellRunError::FrontendComposition {
                                        message: "resource preparation cancelled".into(),
                                    });
                                }
                                let root =
                                    resource.source.manifest_path.parent().ok_or_else(|| {
                                        ShellRunError::FrontendComposition {
                                            message: format!(
                                                "resource {} has no owning module root",
                                                resource.source.scoped_id
                                            ),
                                        }
                                    })?;
                                let handle = mesh_core_resources::ResourceAssetHandle::new(
                                    root,
                                    &resource.path,
                                )
                                .map_err(|error| {
                                    ShellRunError::FrontendComposition {
                                        message: format!(
                                            "resource {} is unsafe: {error}",
                                            resource.source.scoped_id
                                        ),
                                    }
                                })?;
                                handle
                                    .read_bounded_with_cancellation(
                                        mesh_core_resources::DEFAULT_MAX_RESOURCE_BYTES,
                                        &worker_cancellation,
                                    )
                                    .map_err(|error| ShellRunError::FrontendComposition {
                                        message: format!(
                                            "resource {} is unreadable: {error}",
                                            resource.source.scoped_id
                                        ),
                                    })?;
                                Ok(ResourceAsset {
                                    module_id: resource.module_id,
                                    id: resource.id,
                                    handle,
                                })
                            })
                            .collect::<Result<Vec<_>, ShellRunError>>()
                    };
                let icon_assets = asset_paths(icon_contributions, icon_ids)?;
                let font_assets = asset_paths(font_contributions, font_ids)?;
                let icon_packs = pack_inputs
                    .into_iter()
                    .map(|(module_id, root, section)| {
                        prepare_icon_pack_bindings_with_catalog(
                            &module_id,
                            &root,
                            &section,
                            &host_catalog,
                            Some(&previous_icons),
                            &worker_cancellation,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| ShellRunError::FrontendComposition { message: error })?;
                let font_packs = font_pack_inputs
                    .into_iter()
                    .map(|(module_id, root, section)| {
                        let faces = section
                            .faces
                            .into_iter()
                            .map(|face| {
                                let asset = mesh_core_resources::ResourceAssetHandle::new(
                                    &root, &face.file,
                                )
                                .map_err(|error| ShellRunError::FrontendComposition {
                                    message: format!(
                                        "font-pack {module_id} face '{}' has an unsafe asset: {error}",
                                        face.family
                                    ),
                                })?;
                                mesh_core_resources::validate_font_face_with_cancellation(
                                    &asset,
                                    &face.family,
                                    &worker_cancellation,
                                )
                                    .map_err(|error| ShellRunError::FrontendComposition {
                                        message: format!(
                                            "font-pack {module_id} face '{}' is invalid: {error}",
                                            face.family
                                        ),
                                    })?;
                                Ok(mesh_core_resources::FontFaceBinding {
                                    family: face.family,
                                    asset,
                                    weight: face.weight,
                                    style: match face.style {
                                        mesh_core_module::manifest::FontPackFaceStyle::Normal => {
                                            "normal"
                                        }
                                        mesh_core_module::manifest::FontPackFaceStyle::Italic => {
                                            "italic"
                                        }
                                        mesh_core_module::manifest::FontPackFaceStyle::Oblique => {
                                            "oblique"
                                        }
                                    }
                                    .into(),
                                    stretch: face.stretch,
                                    coverage: face.coverage.into_iter().collect(),
                                })
                            })
                            .collect::<Result<Vec<_>, ShellRunError>>()?;
                        Ok(mesh_core_resources::FontPackBindings {
                            module_id,
                            pack_id: section.id,
                            required_families: section
                                .requires
                                .fonts
                                .into_iter()
                                .map(|requirement| requirement.family)
                                .collect(),
                            covers: section.covers.into_iter().collect(),
                            mappings: section.mappings.into_iter().collect(),
                            faces,
                        })
                    })
                    .collect::<Result<Vec<_>, ShellRunError>>()?;
                let mut font_registry =
                    mesh_core_resources::FontRegistry::from_catalog(&host_catalog);
                font_registry
                    .replace_with_cancellation(
                        font_packs,
                        font_chain.clone(),
                        &worker_cancellation,
                    )
                    .map_err(|error| ShellRunError::FrontendComposition {
                        message: format!("invalid font-pack resource snapshot: {error}"),
                    })?;
                font_registry
                    .set_shell_pack_chain(&shell_font_chain)
                    .map_err(|error| ShellRunError::FrontendComposition {
                        message: format!("invalid shell font-pack chain: {error}"),
                    })?;
                font_registry
                    .set_frontend_bindings(font_frontends)
                    .map_err(|error| ShellRunError::FrontendComposition {
                        message: format!("invalid frontend font-pack bindings: {error}"),
                    })?;
                let mut icon_registry = mesh_core_icon::IconRegistry::from_catalog(
                    host_catalog.clone(),
                )
                .map_err(|error| ShellRunError::FrontendComposition {
                    message: format!("invalid icon resource snapshot: {error}"),
                })?;
                icon_registry
                    .replace_bindings(
                        icon_packs.clone(),
                        frontends.clone(),
                        shell_default_icon_pack.clone(),
                    )
                    .map_err(|error| ShellRunError::FrontendComposition {
                        message: format!("invalid icon resource snapshot: {error}"),
                    })?;
                for (pack_id, family) in font_registry.missing_requirements() {
                    tracing::warn!(
                        pack_id = %pack_id,
                        family = %family,
                        "font-pack requirement is not installed; role resolution will use fallback"
                    );
                }
                if worker_cancellation.is_cancelled() {
                    return Err(ShellRunError::FrontendComposition {
                        message: "resource preparation cancelled".into(),
                    });
                }

                let mut sound_problems = Vec::new();
                let sound_packs = sound_pack_inputs
                    .into_iter()
                    .map(|(module_id, root, section)| {
                        prepare_sound_pack(module_id, &root, section, &mut sound_problems)
                    })
                    .collect();
                let sounds = mesh_core_resources::SoundRegistry::new(
                    sound_packs,
                    sound_chain,
                    mesh_core_resources::discover_sound_themes(&host_catalog.data_dirs),
                );

                let explanation = resource_explanation_snapshot(
                    revision,
                    &host_catalog,
                    &icon_chain,
                    &font_registry,
                    &icon_packs,
                    &frontends,
                    &icon_requirements,
                    &icon_assets,
                    &font_assets,
                    shell_default_icon_pack.as_deref(),
                );

                Ok(PreparedResourceSnapshot {
                    generation: 0,
                    resource_lease: None,
                    snapshot: ResourceSnapshot {
                        revision,
                        host_catalog,
                        icon_registry: std::sync::Arc::new(std::sync::Mutex::new(
                            icon_registry,
                        )),

                        icon_assets,
                        font_assets,
                        sounds,
                        sound_problems,
                    },
                    explanation,

                    font_registry,

                })
            })
            .map_err(|error| ShellRunError::FrontendComposition {
                message: format!("failed to start resource preparation: {error}"),
            })?;
        Ok(ResourcePreparationJob {
            worker: Some(worker),
            token: cancellation,
            lease: Some(lease),
        })
    }

    pub(in crate::shell) fn commit_resource_snapshot(
        &mut self,
        prepared: &PreparedResourceSnapshot,
    ) -> Result<(), ShellRunError> {
        self.commit_resource_snapshot_for_settings(
            prepared,
            self.settings.icons.default_pack.clone(),
            true,
        )
    }

    pub(in crate::shell) fn commit_resource_snapshot_for_settings(
        &mut self,
        prepared: &PreparedResourceSnapshot,
        default_icon_pack: Option<String>,
        publish_theme_effects: bool,
    ) -> Result<(), ShellRunError> {
        self.invalidate_debug_snapshot_cache();
        let current = prepared.resource_lease.as_ref().map_or_else(
            || self.resource_preparation.is_current(prepared.generation),
            mesh_core_resources::ResourcePreparationLease::is_current,
        );
        if !current {
            return Err(ShellRunError::FrontendComposition {
                message: format!(
                    "resource preparation generation {} is no longer current",
                    prepared.generation
                ),
            });
        }
        let font_revision_changed =
            self.font_registry.revision() != prepared.font_registry.revision();
        let icon_registry = prepared.snapshot.icon_registry.clone();
        if default_icon_pack
            != icon_registry
                .lock()
                .map_err(|_| ShellRunError::FrontendComposition {
                    message: "icon resource snapshot lock is poisoned".into(),
                })?
                .shell_default_pack()
                .map(str::to_owned)
        {
            icon_registry
                .lock()
                .map_err(|_| ShellRunError::FrontendComposition {
                    message: "icon resource snapshot lock is poisoned".into(),
                })?
                .set_shell_default_pack(default_icon_pack);
        }
        mesh_core_icon::replace_default_registry(icon_registry);
        self.font_registry = prepared.font_registry.clone();
        for (module_id, problem) in &prepared.snapshot.sound_problems {
            if !self
                .resource_snapshot
                .sound_problems
                .iter()
                .any(|(known, message)| known == module_id && message == problem)
            {
                tracing::warn!(%module_id, "sound pack: {problem}");
                self.diagnostics.record_lifecycle_error(
                    module_id.clone(),
                    "sound_pack_invalid",
                    problem.clone(),
                );
            }
        }
        let sounds_changed = self.resource_snapshot.sounds != prepared.snapshot.sounds;
        self.resource_snapshot = Arc::new(prepared.snapshot.clone());
        if sounds_changed {
            self.refresh_backend_ambient_context();
        }
        self.resource_explanation = prepared.explanation.clone();
        if self.debug.enabled {
            self.resource_explanation.resolve_in_background();
        }
        let font_registry = &self.font_registry;
        self.theme.update_active(|theme| {
            apply_font_registry_tokens(theme, font_registry);
        });
        self.theme_watch.revision = self.theme.active_snapshot().revision;
        if font_revision_changed && publish_theme_effects {
            // `commit_resource_snapshot` and its callers (`resolve_modules`,
            // profile activation) do not thread effects up the stack; queue
            // any script effects from the font-token `ThemeChanged` broadcast
            // for the next loop drain instead of discarding them.
            let effects = self.mark_components_theme_changed()?;
            self.enqueue_effects(effects);
        }
        if let Some(lease) = prepared.resource_lease.as_ref() {
            lease.retire();
        } else {
            self.resource_preparation.retire(prepared.generation);
        }
        Ok(())
    }

    /// Return the exact effective resource explanation last committed by the
    /// worker-built snapshot. Runtime diagnostics and external tooling should
    /// consume this model rather than rediscovering packs independently.
    pub fn resource_explanation_snapshot(
        &self,
    ) -> mesh_core_resources::ResourceExplanationSnapshot {
        self.resource_explanation.snapshot().clone()
    }

    /// Reconcile a settings-owned shell default without mutating the active
    /// registry in place. The new handle is published together with the
    /// shell's resource snapshot, so readers retain the previous default
    /// until the replacement is complete.
    pub(in crate::shell) fn reconcile_icon_shell_default(&mut self) {
        let default_pack = self.settings.icons.default_pack.clone();
        let current_pack = self
            .resource_snapshot
            .icon_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shell_default_pack()
            .map(str::to_owned);
        if current_pack == default_pack {
            return;
        }

        let mut registry = self
            .resource_snapshot
            .icon_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        registry.set_shell_default_pack(default_pack);
        let icon_registry = std::sync::Arc::new(std::sync::Mutex::new(registry));
        mesh_core_icon::replace_default_registry(icon_registry.clone());

        let mut snapshot = (*self.resource_snapshot).clone();
        snapshot.revision = snapshot.revision.saturating_add(1);
        snapshot.icon_registry = icon_registry;
        self.resource_snapshot = std::sync::Arc::new(snapshot.clone());
        let requirements = self.resource_explanation.icon_requirements();
        let mut explanation = self.resource_explanation.base().clone();
        explanation.revision = snapshot.revision;
        {
            let registry = snapshot
                .icon_registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for frontend in &mut explanation.frontends {
                if let Some(bindings) = registry.frontend_bindings(&frontend.module_id) {
                    frontend.icon_chain = bindings.effective_chain(registry.shell_default_pack());
                }
            }
        }
        let stale_codes = [
            "missing_required_icon",
            "missing_optional_icon",
            "missing_icon_chain_pack",
            "missing_shell_default_icon_pack",
        ];
        explanation
            .diagnostics
            .retain(|diagnostic| !stale_codes.contains(&diagnostic.code.as_str()));
        for frontend in &explanation.frontends {
            for pack_id in &frontend.icon_chain {
                if !explanation
                    .icons
                    .available
                    .iter()
                    .any(|available| available == pack_id)
                {
                    explanation.diagnostics.push(
                        mesh_core_resources::ResourceExplanationDiagnostic {
                            severity: "error".into(),
                            code: "missing_icon_chain_pack".into(),
                            module_id: Some(frontend.module_id.clone()),
                            pack_id: Some(pack_id.clone()),
                            message: format!(
                                "frontend '{}' effective icon chain references unavailable pack '{}'",
                                frontend.module_id, pack_id
                            ),
                        },
                    );
                }
            }
        }
        if let Some(pack_id) = snapshot
            .icon_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shell_default_pack()
            .map(str::to_owned)
            && !explanation
                .icons
                .available
                .iter()
                .any(|available| available == &pack_id)
        {
            explanation.diagnostics.push(
                mesh_core_resources::ResourceExplanationDiagnostic {
                    severity: "error".into(),
                    code: "missing_shell_default_icon_pack".into(),
                    module_id: None,
                    pack_id: Some(pack_id.clone()),
                    message: format!(
                        "shell default icon pack '{pack_id}' is not present in the canonical snapshot"
                    ),
                },
            );
        }
        let diagnostics_at = explanation.diagnostics.len();
        let registry = snapshot
            .icon_registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        self.resource_explanation = if requirements.is_empty() {
            super::resource_explanation::ResourceExplanation::complete(explanation)
        } else {
            super::resource_explanation::ResourceExplanation::with_icon_resolutions(
                explanation,
                registry,
                requirements,
                diagnostics_at,
            )
        };
        if self.debug.enabled {
            self.resource_explanation.resolve_in_background();
        }
    }
}

/// Project the active font resource binding into the theme snapshot consumed
/// by every style resolver. `font.*` contains the standard role tokens and
/// `mesh.font.*` is an internal namespace for pack-qualified escape hatches.
pub(in crate::shell) fn apply_font_registry_tokens(
    theme: &mut mesh_core_theme::Theme,
    registry: &mesh_core_resources::FontRegistry,
) {
    theme.remove_tokens_with_prefix("mesh.font.");
    for (css_name, family) in registry.role_tokens() {
        let token_name = css_name
            .strip_prefix("--")
            .unwrap_or(&css_name)
            .replace('-', ".");
        theme.set_token(
            token_name,
            mesh_core_theme::TokenValue::String(family),
            mesh_core_theme::ThemeProvenance::BaseRecovery,
        );
    }
    for (token_name, family) in registry.qualified_role_tokens() {
        theme.set_token(
            token_name,
            mesh_core_theme::TokenValue::String(family),
            mesh_core_theme::ThemeProvenance::BaseRecovery,
        );
    }
}

fn log_locale_catalog_diagnostics(diagnostics: &[mesh_core_locale::CatalogSourceDiagnostics]) {
    for source in diagnostics {
        for diagnostic in &source.diagnostics {
            tracing::warn!(
                module_id = %source.module_id,
                locale = %source.locale,
                path = %source.path.display(),
                key = %diagnostic.key,
                "locale catalog entry rejected: {}",
                diagnostic.message,
            );
        }
    }
}

pub(in crate::shell) use mesh_core_module::package::effective_profile_settings;

#[cfg(test)]
pub(super) fn discover_shell_module_manifest_dirs(module_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut discovered = Vec::new();
    for dir in module_dirs {
        let Ok(metadata) = std::fs::symlink_metadata(dir) else {
            tracing::debug!("module directory does not exist: {}", dir.display());
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            tracing::warn!(
                "module directory is not a real directory: {}",
                dir.display()
            );
            continue;
        }
        let Ok(root) = std::fs::canonicalize(dir) else {
            tracing::warn!("failed to canonicalize module directory: {}", dir.display());
            continue;
        };
        let mut visited = HashSet::new();
        discover_shell_module_manifest_dirs_under(dir, &root, &mut visited, &mut discovered);
    }
    discovered
}

#[cfg(test)]
fn discover_shell_module_manifest_dirs_under(
    dir: &Path,
    root: &Path,
    visited: &mut HashSet<PathBuf>,
    discovered: &mut Vec<PathBuf>,
) {
    let Ok(metadata) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return;
    }
    let Ok(canonical) = std::fs::canonicalize(dir) else {
        return;
    };
    if !canonical.starts_with(root) || !visited.insert(canonical) {
        return;
    }
    if shell_module_manifest_exists(dir) {
        discovered.push(dir.to_path_buf());
        return;
    }

    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!("failed to read module directory {}: {e}", dir.display());
            return;
        }
    };
    let mut child_dirs = entries
        .flatten()
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            file_type.is_dir().then(|| entry.path())
        })
        .collect::<Vec<_>>();
    child_dirs.sort();
    for path in child_dirs {
        discover_shell_module_manifest_dirs_under(&path, root, visited, discovered);
    }
}

#[cfg(test)]
fn shell_module_manifest_exists(dir: &Path) -> bool {
    dir.join("module.json").exists()
}

/// Translate the graph's owner declarations into one complete schema snapshot
/// before any module receives settings. The config foundation keeps the raw
/// document; this graph-owned registration produces the validated projection.
pub(in crate::shell) fn register_graph_settings_schemas(
    store: &mut SettingsStore,
    graph: &InstalledModuleGraph,
) -> Result<(), mesh_core_config::SettingsSchemaError> {
    // Modules without settings of their own all register the module fields;
    // they share one document instead of a copy each.
    let module_fields = module_settings_properties();
    let mut properties_by_namespace: BTreeMap<
        String,
        Option<serde_json::Map<String, serde_json::Value>>,
    > = graph
        .modules()
        .into_iter()
        .map(|module| (module.id.clone(), None))
        .collect();

    for contribution in graph.settings_schemas() {
        let properties = properties_by_namespace
            .get_mut(&contribution.namespace)
            .ok_or_else(|| mesh_core_config::SettingsSchemaError::OwnerMismatch {
                namespace: contribution.namespace.clone(),
                owner: contribution.module_id.clone(),
            })?
            .get_or_insert_with(|| module_fields.clone());
        let schema = if contribution.source.local_id == "props" {
            let prop_schema = normalize_object_schema(&contribution.schema);
            serde_json::json!({
                "type": "object",
                "properties": {
                    "global": prop_schema,
                    "instances": {
                        "type": "object",
                        "additionalProperties": prop_schema
                    }
                }
            })
        } else {
            normalize_object_schema(&contribution.schema)
        };
        let Some(fields) = schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        for (key, value) in fields {
            merge_schema_property(properties, key, value);
        }
    }

    let object = |properties| {
        std::sync::Arc::new(serde_json::json!({
            "type": "object",
            "properties": properties
        }))
    };
    let shared = object(module_fields);
    let schemas = properties_by_namespace
        .into_iter()
        .map(|(namespace, properties)| {
            SettingsNamespaceSchema::new(
                namespace.clone(),
                namespace,
                properties.map_or_else(|| shared.clone(), object),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    store.replace_namespace_schemas_transactionally(schemas)
}

fn normalize_object_schema(schema: &serde_json::Value) -> serde_json::Value {
    if schema.as_object().is_some_and(|schema| {
        schema.get("type").and_then(serde_json::Value::as_str) == Some("object")
    }) {
        return schema.clone();
    }
    serde_json::json!({
        "type": "object",
        "properties": schema
    })
}

fn merge_schema_property(
    properties: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &serde_json::Value,
) {
    let Some(existing) = properties.get_mut(key) else {
        properties.insert(key.to_string(), value.clone());
        return;
    };
    let Some(existing_properties) = existing
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    else {
        *existing = value.clone();
        return;
    };
    let Some(incoming_properties) = value
        .get("properties")
        .and_then(serde_json::Value::as_object)
    else {
        *existing = value.clone();
        return;
    };
    for (nested_key, nested_value) in incoming_properties {
        existing_properties.insert(nested_key.clone(), nested_value.clone());
    }
}

fn module_settings_properties() -> serde_json::Map<String, serde_json::Value> {
    mesh_core_surface_config::MODULE_NAMESPACE_FIELDS
        .iter()
        .map(|field| (field.key.to_string(), field_kind_schema(&field.kind)))
        .collect()
}

fn field_kind_schema(kind: &mesh_core_config::FieldKind) -> serde_json::Value {
    match kind {
        mesh_core_config::FieldKind::Str | mesh_core_config::FieldKind::Locale => {
            serde_json::json!({ "type": "string" })
        }
        mesh_core_config::FieldKind::LocalizedText => serde_json::json!({
            "type": "localized-text"
        }),
        mesh_core_config::FieldKind::Bool => serde_json::json!({ "type": "boolean" }),
        mesh_core_config::FieldKind::UInt => serde_json::json!({
            "type": "integer",
            "minimum": 0
        }),
        mesh_core_config::FieldKind::UIntRange { min, max } => serde_json::json!({
            "type": "integer",
            "minimum": min,
            "maximum": max
        }),
        mesh_core_config::FieldKind::FloatRange { min, max } => {
            let mut schema = serde_json::json!({
                "type": "number",
                "minimum": min
            });
            if let Some(max) = max {
                schema["maximum"] = serde_json::json!(max);
            }
            schema
        }
        mesh_core_config::FieldKind::Float => serde_json::json!({ "type": "number" }),
        mesh_core_config::FieldKind::StrArray => serde_json::json!({
            "type": "array",
            "items": { "type": "string" }
        }),
        mesh_core_config::FieldKind::Enum { values, .. } => serde_json::json!({
            "type": "string",
            "enum": values
        }),
        mesh_core_config::FieldKind::Section(fields) => serde_json::json!({
            "type": "object",
            "properties": fields
                .iter()
                .map(|field| (field.key.to_string(), field_kind_schema(&field.kind)))
                .collect::<serde_json::Map<_, _>>()
        }),
        mesh_core_config::FieldKind::Map(inner) => serde_json::json!({
            "type": "object",
            "additionalProperties": field_kind_schema(inner)
        }),
        mesh_core_config::FieldKind::Opaque => serde_json::json!({ "type": "object" }),
        mesh_core_config::FieldKind::ThemeModePolicy | mesh_core_config::FieldKind::Token => {
            serde_json::json!({ "type": "any" })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::module_settings_properties;

    #[test]
    fn module_schema_does_not_expose_module_default_locale() {
        assert!(!module_settings_properties().contains_key("i18n"));
    }

    #[test]
    fn module_schema_uses_surface_config_fields_and_canonical_enums() {
        let properties = module_settings_properties();
        let surface = properties["surface"]["properties"]
            .as_object()
            .expect("surface schema properties");

        for field in mesh_core_surface_config::SURFACE_FIELDS {
            assert!(
                surface.contains_key(field.key),
                "missing surface field {}",
                field.key
            );
        }
        for (key, values) in [
            ("role", mesh_core_surface_config::SURFACE_ROLE_VALUES),
            (
                "decorations",
                mesh_core_surface_config::WINDOW_DECORATIONS_VALUES,
            ),
            ("anchor", mesh_core_surface_config::SURFACE_EDGE_VALUES),
            ("layer", mesh_core_surface_config::SURFACE_LAYER_VALUES),
            (
                "keyboard_mode",
                mesh_core_surface_config::KEYBOARD_MODE_VALUES,
            ),
        ] {
            assert_eq!(surface[key]["enum"], serde_json::json!(values));
        }
        assert!(properties.contains_key("fonts"));
    }
}

pub(in crate::shell) fn load_configured_profile(
    graph_path: &Path,
) -> Result<Option<(String, ShellProfile)>, mesh_core_module::package::ModuleManifestError> {
    let paths = mesh_core_module::package::ProfilePaths::from_root_graph(graph_path)?;
    let Some(profile_id) = paths.active_profile_id()? else {
        return Ok(None);
    };
    let profile = paths.load(&profile_id)?;
    Ok(Some((profile_id, profile)))
}

pub(in crate::shell) fn resolve_profile(
    profile: &ShellProfile,
    graph: &InstalledModuleGraph,
) -> Result<ShellProfile, mesh_core_module::package::ModuleManifestError> {
    let mut resolved = graph.resolve_composition(profile)?.to_profile();
    resolved.revision = profile.revision;
    Ok(resolved)
}

#[cfg(test)]
pub(in crate::shell) fn startup_composition(
    graph_path: &Path,
) -> (ShellCompositionMode, Option<(String, ShellProfile)>) {
    let (mode, profile, _) = startup_composition_with_graph(graph_path);
    (mode, profile)
}

/// The configured composition, plus the installed graph when resolving the
/// profile had to load it. That graph is the one discovery would load next,
/// so the shell keeps it rather than reading every module twice.
pub(in crate::shell) fn startup_composition_with_graph(
    graph_path: &Path,
) -> (
    ShellCompositionMode,
    Option<(String, ShellProfile)>,
    Option<InstalledModuleGraph>,
) {
    let mut loaded_graph = None;
    match load_configured_profile(graph_path).and_then(|configured| {
        configured
            .map(|(id, profile)| {
                if profile.from.is_none() {
                    return Ok((id, profile));
                }
                let graph = load_installed_module_graph_candidate(graph_path, None)?;
                let resolved = resolve_profile(&profile, &graph)?;
                loaded_graph = Some(graph);
                Ok((id, resolved))
            })
            .transpose()
    }) {
        Ok(None) => (ShellCompositionMode::LegacyNoProfile, None, loaded_graph),
        Ok(Some((profile_id, profile))) => (
            ShellCompositionMode::ConfiguredProfile {
                id: profile_id.clone(),
            },
            Some((profile_id, profile)),
            loaded_graph,
        ),
        Err(error) => (
            ShellCompositionMode::Recovery {
                reason: format!(
                    "configured shell profile could not be loaded from {}: {error}",
                    graph_path.display()
                ),
            },
            None,
            None,
        ),
    }
}

/// Unit tests construct real shells, and their settings commits must not
/// rewrite the checkout's `config/settings.json`. Every shell in the test
/// process shares one private copy of it instead.
#[cfg(test)]
fn isolate_test_settings() {
    static ISOLATED: std::sync::Once = std::sync::Once::new();
    ISOLATED.call_once(|| {
        let source = mesh_core_config::default_settings_path();
        let dir =
            std::env::temp_dir().join(format!("mesh-shell-test-settings-{}", std::process::id()));
        let target = dir.join("settings.json");
        let _ = std::fs::create_dir_all(&dir);
        if std::fs::copy(&source, &target).is_err() {
            let _ = std::fs::write(&target, "{}");
        }
        mesh_core_config::override_default_settings_path(target);
    });
}

impl Shell {
    pub fn new() -> Self {
        #[cfg(test)]
        isolate_test_settings();
        let mut timeline = super::timeline::PhaseTimeline::held_since_exec("startup");
        timeline.mark("shell construction began");
        let shared_settings = SettingsStore::load().unwrap_or_else(|e| {
            tracing::warn!("failed to load settings, using defaults: {e}");
            SettingsStore::default()
        });
        let graph_path = installed_module_graph_path();
        let package_recovery_error = graph_path
            .parent()
            .and_then(|config_dir| PackageTransaction::recover(config_dir).err());
        timeline.mark("settings loaded");
        let (mut composition_mode, mut active_profile, mut startup_graph) =
            startup_composition_with_graph(&graph_path);
        timeline.mark("profile resolved");
        if let Some(error) = package_recovery_error {
            active_profile = None;
            startup_graph = None;
            composition_mode = ShellCompositionMode::Recovery {
                reason: format!("interrupted package transaction could not be recovered: {error}"),
            };
        }
        if let Some(reason) = composition_mode.recovery_reason() {
            tracing::error!("starting shell in recovery mode: {reason}");
        }
        let active_profile_id = active_profile.as_ref().map(|(id, _)| id.clone());
        let settings_store = Arc::new(
            effective_profile_settings(
                shared_settings,
                active_profile.as_ref().map(|(_, profile)| profile),
            )
            .unwrap_or_else(|error| {
                tracing::warn!("failed to apply active profile settings: {error}");
                SettingsStore::default()
            }),
        );
        let control_plane_revision = DurableControlPlaneRevision::new(
            settings_store.revision(),
            active_profile.as_ref().map(|(_, profile)| profile.revision),
        );
        // A hand-edited file is the whole point of the store, so a bad value in
        // it is reported and skipped, never fatal: the shell starts on declared
        // defaults with the reason on stderr.
        mesh_core_config::log_settings_diagnostics("settings", settings_store.diagnostics());
        let settings = mesh_core_config::resolve_shell_locale_settings(settings_store.shell());
        mesh_core_locale::set_hour_cycle(settings.i18n.hour_cycle);
        mesh_core_locale::set_week_start(settings.i18n.first_day);

        // The wallpaper decodes while the graph loads and compiles; the
        // first render waits for it.
        let backdrop = settings.render.backdrop.clone();
        let backdrop_load = std::thread::Builder::new()
            .name("mesh-backdrop-load".into())
            .spawn(move || apply_backdrop_settings(&backdrop))
            .inspect_err(|error| tracing::debug!("decoding the backdrop inline: {error}"))
            .ok();
        let backdrop_ready =
            backdrop_load.is_none() && apply_backdrop_settings(&settings.render.backdrop);
        let (theme, theme_watch) = default_theme_state(&settings);
        timeline.mark("default theme parsed");
        let mut locale = LocaleEngine::with_fallback_locale(
            settings.i18n.locale.clone(),
            settings.i18n.fallback_locale.clone(),
        );
        for set in mesh_core_frontend_runtime::component::error_placeholder_translations() {
            locale.load_core_translations(set);
        }
        let module_dirs = resolve_default_module_dirs();
        let settings_watch = {
            let path = settings_store.path().to_path_buf();
            let modified_at = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok());
            SettingsWatchState { path, modified_at }
        };

        let core_service_providers = CoreServiceRegistry::builtin();
        let mut builtin_interface_catalog =
            mesh_core_frontend_shell_adapter::builtin_interface_catalog();
        for provider in core_service_providers.providers() {
            builtin_interface_catalog.register_provider(provider.interface_provider());
        }
        let builtin_interface_catalog = builtin_interface_catalog.build();
        let interfaces = mesh_core_service::ResolvedServiceCatalogHandle::from_catalog(
            builtin_interface_catalog.clone(),
        );

        let now = std::time::Instant::now();
        timeline.mark("built-in contracts registered");
        #[cfg(test)]
        let presentation_engine = if std::env::var_os("MESH_BACKEND").is_some() {
            PresentationEngine::select()
        } else {
            PresentationEngine::testing_with_popup_support(true)
        };
        #[cfg(not(test))]
        let presentation_engine = PresentationEngine::select();
        timeline.mark("presentation connected");

        let mut diagnostics = DiagnosticsCollector::new();
        if let Some(reason) = composition_mode.recovery_reason() {
            diagnostics.record_lifecycle_error(
                "@mesh/shell",
                "configured_composition_recovery",
                reason,
            );
        }

        Self {
            settings,
            settings_store,
            control_plane_revision,
            theme,
            locale,
            diagnostics,
            interfaces,
            core_service_providers,
            service_stand_ins: None,
            builtin_interface_catalog,
            effective_capabilities: Arc::new(HashMap::new()),
            installed_module_graph: None,
            resource_snapshot: Arc::new(ResourceSnapshot::default()),
            resource_explanation: Default::default(),
            font_registry: mesh_core_resources::FontRegistry::default(),
            font_renderer_revision: 0,
            resource_preparation: mesh_core_resources::ResourcePreparationCoordinator::default(),
            composition_mode,
            active_profile_id,
            modules: HashMap::new(),
            frontend_catalog: FrontendCatalogHandle::default(),
            module_dirs,
            core: ShellCoreState::default(),
            last_published_theme_snapshot: None,
            last_theme_change_details: None,
            theme_detail_documents: std::cell::RefCell::default(),
            components: Vec::new(),
            render_stalled: false,
            component_by_surface: HashMap::new(),
            service_delivery_index: ServiceDeliveryIndex::default(),
            surfaces: HashMap::new(),
            clipboard: Box::new(BackgroundClipboard::new(WaylandClipboard::default())),
            presentation_engine,
            #[cfg(test)]
            replay: None,
            wake_handle: None,
            session_lock: session_lock::SessionLockAuthority::new(
                std::sync::Arc::new(session_lock::PamAuthenticator),
                session_lock::LockUser::current(),
            ),
            session_lock_published: None,
            auth_agent: auth_agent::AuthAgent::system(),
            capture: capture::Capture::default(),
            auth_agent_host: auth_agent::AuthAgentHost::default(),
            secret_lengths_shown: HashMap::new(),
            pending_lock_acks: Vec::new(),
            eventfd_fd: None,
            ipc_server: None,
            automation_server: None,
            automation: Default::default(),
            file_watcher: None,
            file_watcher_tx: None,
            file_watch_set: file_watch::WatchSet::new(0, Vec::new()),
            theme_watch,
            settings_watch,
            next_theme_reload_check: now,
            next_shell_settings_reload_check: now,
            next_frontend_reload_check: now,
            next_watch_reconcile: now,
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            heap_reclaim_at: None,
            file_watcher_active: false,
            debug_cpu_canvas: false,
            // Interaction tracing reads the profiling stages.
            debug: DebugOverlayState {
                profiling_enabled: std::env::var_os("MESH_INPUT_LATENCY").is_some(),
                ..DebugOverlayState::default()
            },
            debug_snapshot_generation: 0,
            debug_snapshot_cache: None,
            debug_overlay: DebugOverlay::new(),
            active_key_modifiers: KeyModifiers::default(),
            sticky_keys: runtime::StickyKeys::default(),
            keyboard_focus_surface: None,
            accessibility: None,
            keybind_help_context: None,
            last_keybind_payload: None,
            package_jobs: Default::default(),
            packages_state_inputs: None,
            profile_summaries: Default::default(),
            hidden_effects_pending: false,
            installed_runtime: super::runtime_compat::InstalledRuntime::capture(),
            restart_requested: false,
            started_backend_sources: HashMap::new(),
            diagnostics_service: Default::default(),
            module_health: Default::default(),
            held_key_surfaces: HashMap::new(),
            user_activation: None,
            surface_openers: HashMap::new(),
            surface_triggers: HashMap::new(),
            pending_wayland_events: VecDeque::new(),
            pending_popup_grab: None,
            transfer_owned_keyboard_modes: HashMap::new(),
            service_handlers: HashMap::new(),
            backend_runtimes: HashMap::new(),
            idle_inhibitors: Default::default(),
            backend_ingress: Default::default(),
            pending_backend_runtimes: HashMap::new(),
            pending_profile_load: None,
            pending_resource_preparation: None,
            pending_profile_switch: None,
            profile_candidates: None,
            candidate_backdrop: None,
            queued_profile_switch: None,
            profile_handoff: None,
            output_placement: Default::default(),
            startup_timeline: Some(timeline),
            startup_graph,
            backdrop_load,
            backdrop_ready,
            pending_mount_checks: Vec::new(),
            switch_timeline: None,
            interaction_trace: super::timeline::InteractionTracer::from_env(),
            pending_graph_reconciliation: false,
            pending_profile_file_reconciliation: false,
            composition_editor: Default::default(),
            active_profile_authoring: load_configured_profile(&graph_path)
                .ok()
                .flatten()
                .and_then(|(id, profile)| {
                    serde_json::to_value(profile).ok().map(|value| (id, value))
                }),
            pending_graph_load: None,
            graph_epoch: 0,
            graph_load_ticket: 0,
            attempted_reconciliation: None,
            pending_control_plane_commit: None,
            pending_profile_write: None,
            parked_durable_writes: Vec::new(),
            pending_profile_switch_calls: Vec::new(),
            candidate_preview: None,
            activation_generation: 0,
            active_snapshot: None,
            backend_provider_epochs: HashMap::new(),
            effect_scheduler: EffectScheduler::default(),
            backend_runtime_statuses: HashMap::new(),
            committed_provider_generations: HashMap::new(),
            backend_supervision: HashMap::new(),
            backend_respawn: None,
            retiring_backend_runtimes: Vec::new(),
            backend_restart_tasks: Vec::new(),
            shutdown_phase: ShellShutdownPhase::Running,
            shutdown_effects_allowed: false,
            shutdown_started: false,
            shutdown_complete: false,
            latest_service_state: HashMap::new(),
            latest_service_health: HashMap::new(),
            latest_service_health_identities: HashMap::new(),
            pending_bound_service_state: HashMap::new(),
            bound_service_state_transactions: HashMap::new(),
            command_throttle: HashMap::new(),
            pending_service_call_routes: HashMap::new(),
            hover_bridge: None,
            pending_popover_hides: HashMap::new(),
            profiling: runtime::profiling::ProfilingRuntimeState::default(),
        }
    }

    pub(in crate::shell) fn enter_composition_recovery(&mut self, reason: impl Into<String>) {
        self.invalidate_debug_snapshot_cache();
        let reason = reason.into();
        let component_surfaces = self
            .components
            .iter()
            .map(|runtime| {
                (
                    runtime.component.id().to_string(),
                    runtime.surface_id.clone(),
                )
            })
            .collect::<Vec<_>>();
        if self.components.iter().any(|runtime| runtime.mounted) {
            let _ = self.unmount_components();
        }
        for (module_id, surface_id) in component_surfaces {
            self.diagnostics.unregister(&module_id, &surface_id);
            self.core.surfaces.remove(&surface_id);
            self.surfaces.remove(&surface_id);
            self.forget_hover_bridge(&surface_id);
            self.pending_popover_hides.remove(&surface_id);
            self.transfer_owned_keyboard_modes.remove(&surface_id);
            if self.keyboard_focus_surface.as_deref() == Some(surface_id.as_str()) {
                self.keyboard_focus_surface = None;
            }
        }
        self.components.clear();
        self.component_by_surface.clear();
        self.composition_mode = ShellCompositionMode::Recovery {
            reason: reason.clone(),
        };
        self.active_profile_id = None;
        self.installed_module_graph = None;
        self.graph_epoch += 1;
        self.modules.clear();
        self.effective_capabilities = Arc::new(HashMap::new());
        self.interfaces
            .replace_catalog(self.builtin_interface_catalog.clone());
        self.frontend_catalog
            .replace(FrontendCatalog::default(), None);
        let (theme, theme_watch) = default_theme_state(&self.settings);
        self.theme = theme;
        self.theme_watch = theme_watch;
        self.resource_snapshot = Arc::new(ResourceSnapshot::default());
        mesh_core_icon::replace_default_registry(self.resource_snapshot.icon_registry.clone());
        self.resource_explanation = Default::default();
        self.font_registry = mesh_core_resources::FontRegistry::default();
        self.font_renderer_revision = 0;
        self.diagnostics.record_lifecycle_error(
            "@mesh/shell",
            "configured_composition_recovery",
            reason,
        );
    }

    pub fn discover_modules(&mut self) {
        let graph_path = self.installed_module_graph_path();
        self.discover_modules_at_path(&graph_path);
    }

    #[cfg(test)]
    pub(in crate::shell) fn discover_modules_at(&mut self, graph_path: &Path) {
        self.discover_modules_at_path(graph_path);
    }

    fn discover_modules_at_path(&mut self, graph_path: &Path) {
        if self.composition_mode.is_recovery() {
            tracing::debug!(
                "skipping configured module discovery while the shell is in recovery mode"
            );
            return;
        }
        let preloaded = self.startup_graph.take().filter(|_| {
            self.installed_module_graph.is_none() && graph_path == installed_module_graph_path()
        });
        let graph = match preloaded.map(Ok).unwrap_or_else(|| {
            load_installed_module_graph_candidate(graph_path, self.installed_module_graph.as_ref())
        }) {
            Ok(graph) => graph,
            Err(error) => {
                let message = format!(
                    "configured shell graph/profile is invalid; retaining last-known-good discovery: {error}"
                );
                tracing::error!("{message}");
                if self.installed_module_graph.is_none() {
                    self.enter_composition_recovery(message);
                } else {
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/shell",
                        "configured_composition_recovery",
                        message,
                    );
                }
                return;
            }
        };
        if let Err(error) = self.commit_installed_module_graph(graph.clone()) {
            let message = format!(
                "configured shell graph could not prepare its locale catalogs; retaining last-known-good discovery: {error}"
            );
            tracing::error!("{message}");
            if self.installed_module_graph.is_none() {
                self.enter_composition_recovery(message);
            } else {
                self.diagnostics.record_lifecycle_error(
                    "@mesh/shell",
                    "configured_composition_recovery",
                    message,
                );
            }
            return;
        }
        self.modules = graph_module_instances(&graph, &HashMap::new());
        self.register_interfaces_from_graph(&graph);
        tracing::info!("discovered {} graph-authorized modules", self.modules.len());
    }

    pub(in crate::shell) fn installed_module_graph_path(&self) -> PathBuf {
        installed_module_graph_path()
    }

    pub(in crate::shell) fn load_installed_module_graph_cached(
        &mut self,
    ) -> Result<&InstalledModuleGraph, mesh_core_module::package::ModuleManifestError> {
        if self.installed_module_graph.is_none() {
            let graph_path = self.installed_module_graph_path();
            let candidate = load_installed_module_graph_candidate(&graph_path, None)?;
            self.commit_installed_module_graph(candidate)
                .map_err(|error| {
                    mesh_core_module::package::ModuleManifestError::Validation(error.to_string())
                })?;
        }
        Ok(self
            .installed_module_graph
            .as_ref()
            .expect("installed module graph was just loaded"))
    }

    /// Read a replacement graph without changing the active graph. Callers
    /// that prepare a live activation use this boundary so a malformed or
    /// incomplete on-disk candidate cannot discard the last-known-good graph.
    pub(in crate::shell) fn load_installed_module_graph_candidate(
        &self,
    ) -> Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError> {
        load_installed_module_graph_candidate(
            &self.installed_module_graph_path(),
            self.installed_module_graph.as_ref(),
        )
    }

    #[cfg(test)]
    pub(in crate::shell) fn reload_installed_module_graph_at(
        &mut self,
        root_module_graph_path: &Path,
    ) -> Result<InstalledModuleGraph, mesh_core_module::package::ModuleManifestError> {
        let candidate = load_installed_module_graph_candidate(
            root_module_graph_path,
            self.installed_module_graph.as_ref(),
        )?;
        self.commit_installed_module_graph(candidate.clone())
            .map_err(|error| {
                mesh_core_module::package::ModuleManifestError::Validation(error.to_string())
            })?;
        Ok(candidate)
    }

    pub(in crate::shell) fn prepare_locale_for_graph(
        &self,
        graph: &InstalledModuleGraph,
    ) -> Result<LocaleEngine, ShellRunError> {
        let mut candidate = self.locale.clone();
        let (sources, defaults) =
            graph_i18n_catalog_sources(graph).map_err(ShellRunError::LocaleCatalog)?;
        let prepared = candidate
            .prepare_catalog_snapshot_off_thread(sources, defaults)
            .map_err(|error| ShellRunError::LocaleCatalog(error.to_string()))?;
        log_locale_catalog_diagnostics(prepared.diagnostics());
        candidate.replace_catalog_snapshot(prepared.snapshot());
        Ok(candidate)
    }

    pub(in crate::shell) fn prepare_locale_selection_for_settings(
        &self,
        settings: &ShellSettings,
    ) -> Result<LocaleEngine, ShellRunError> {
        prepare_locale_selection(&self.locale, settings)
    }

    /// Commit a graph, its locale catalog, and its graph-authorized theme
    /// candidate together. CSS/source preparation happens before any of these
    /// live snapshots change, so a malformed selected theme retains the
    /// previous graph and last-known-good theme.
    pub(in crate::shell) fn commit_installed_module_graph(
        &mut self,
        graph: InstalledModuleGraph,
    ) -> Result<(), ShellRunError> {
        self.invalidate_debug_snapshot_cache();
        let locale = self.prepare_locale_for_graph(&graph)?;
        let interface_catalog =
            super::profile::interface_catalog_for_graph(&self.builtin_interface_catalog, &graph);
        let mut theme = prepare_theme_state_for_graph(&self.settings, &graph)?;
        theme.engine.update_active(|active| {
            apply_font_registry_tokens(active, &self.font_registry);
        });
        self.sync_module_graph_health(&graph);
        self.locale = locale;
        self.installed_module_graph = Some(graph);
        self.graph_epoch += 1;
        match interface_catalog {
            Ok(catalog) => self.interfaces.replace_catalog(catalog),
            Err(error) => {
                tracing::error!(
                    "graph-supplied interface catalog was rejected; retaining core catalog: {error}"
                );
                self.interfaces
                    .replace_catalog(self.builtin_interface_catalog.clone());
            }
        }
        self.install_prepared_theme(theme);
        Ok(())
    }

    /// Project immutable graph diagnostics into the live module records. The
    /// graph remains static and reloadable; runtime failures are recorded on
    /// the corresponding ModuleInstance instead of mutating this snapshot.
    pub(in crate::shell) fn sync_module_graph_health(&mut self, graph: &InstalledModuleGraph) {
        self.apply_module_graph_health(graph);
        self.module_health.request_load_probe();
    }

    /// Set each module's dependency layer from `graph` and the latest
    /// dependency probe.
    pub(in crate::shell) fn apply_module_graph_health(&mut self, graph: &InstalledModuleGraph) {
        let probes = &self.module_health;
        for (module_id, module) in &mut self.modules {
            let Some(node) = graph.module(module_id) else {
                module.set_static_health(ModuleHealthRecord::unavailable(
                    "module is not present in the installed graph",
                    false,
                ));
                if let Err(error) = module.mark_unloaded() {
                    tracing::debug!(
                        module_id,
                        "module absent from graph could not be unloaded: {error}"
                    );
                }
                continue;
            };
            let diagnostics = graph
                .diagnostics()
                .iter()
                .filter(|diagnostic| {
                    diagnostic.module_id == *module_id
                        && !probes.supersedes_graph_finding(module_id, &diagnostic.status, None)
                })
                .map(|diagnostic| (diagnostic.status.as_str(), false, diagnostic.message.as_str()));
            let health_records = graph
                .health()
                .iter()
                .filter(|record| {
                    record.module_id == *module_id
                        && !probes.supersedes_graph_finding(
                            module_id,
                            &record.status,
                            record.provider_id.as_deref(),
                        )
                })
                .map(|record| {
                    (record.status.as_str(), record.provider_id.is_some(), record.message.as_str())
                });

            let mut unavailable_reason = None;
            let mut degraded_reason = None;
            for (status, names_provider, message) in diagnostics.chain(health_records) {
                match graph_finding_state(status, names_provider) {
                    ModuleHealthState::Unavailable => {
                        unavailable_reason.get_or_insert(message.to_string());
                    }
                    ModuleHealthState::Degraded => {
                        degraded_reason.get_or_insert(message.to_string());
                    }
                    ModuleHealthState::Healthy => {}
                }
            }

            // Only active modules have a health state (spec 02 §5).
            let health = if !node.enabled {
                ModuleHealthRecord::healthy()
            } else if let Some(reason) = unavailable_reason {
                ModuleHealthRecord::unavailable(reason, true)
            } else if let Some(reason) = degraded_reason {
                ModuleHealthRecord::degraded(reason)
            } else {
                ModuleHealthRecord::healthy()
            };
            let health = if node.enabled {
                probes.with_runtime_hold(
                    graph.runtime_hold(module_id),
                    probes.with_dependency_probe(module, health),
                )
            } else {
                health
            };
            module.set_static_health(health);
            if !node.enabled {
                if let Err(error) = module.mark_unloaded() {
                    tracing::debug!(module_id, "disabled module could not be unloaded: {error}");
                }
            } else if module.state == ModuleState::Discovered
                && let Err(error) = module.transition(ModuleState::Resolved)
            {
                tracing::debug!(module_id, "module could not enter resolved state: {error}");
            }
        }
        self.module_health
            .set_runtime_excluded(graph.runtime_incompatibilities());
    }

    pub(in crate::shell) fn register_interfaces_from_graph(
        &mut self,
        graph: &InstalledModuleGraph,
    ) {
        let mut settings = self.settings_store.as_ref().clone();
        match register_graph_settings_schemas(&mut settings, graph) {
            Ok(()) => {
                self.settings = mesh_core_config::resolve_shell_locale_settings(settings.shell());
                self.settings_store = Arc::new(settings);
                mesh_core_config::log_settings_diagnostics(
                    "registered settings schemas",
                    self.settings_store.diagnostics(),
                );
            }
            Err(error) => tracing::warn!(
                "failed to register graph-owned settings schemas transactionally: {error}"
            ),
        }
        match super::profile::interface_catalog_for_graph(&self.builtin_interface_catalog, graph) {
            Ok(catalog) => self.interfaces.replace_catalog(catalog),
            Err(error) => {
                tracing::error!(
                    "graph-supplied interface catalog was rejected; retaining core catalog: {error}"
                );
                self.diagnostics.record_lifecycle_error(
                    "@mesh/shell",
                    "graph_interface_contract_compile_failed",
                    error.to_string(),
                );
                self.interfaces
                    .replace_catalog(self.builtin_interface_catalog.clone());
            }
        }
    }

    pub(in crate::shell) fn record_capability_failure_diagnostics(
        &mut self,
        failures: &[(String, mesh_core_capability::CapabilityPolicyError)],
    ) {
        for (module_id, error) in failures {
            tracing::error!(module_id = %module_id, "module capabilities unresolved: {error}");
            self.diagnostics.record_lifecycle_error(
                module_id,
                "capability_resolution_failed",
                error.to_string(),
            );
        }
    }

    pub(in crate::shell) fn mark_capability_failed_modules<'a>(
        &mut self,
        module_ids: impl IntoIterator<Item = &'a str>,
    ) {
        for module_id in module_ids {
            if let Some(module) = self.modules.get_mut(module_id)
                && module.state != ModuleState::Errored
                && let Err(transition) = module.transition(ModuleState::Errored)
            {
                tracing::warn!(module_id = %module_id, "failed to mark module errored: {transition}");
            }
        }
    }

    /// Isolate modules whose capability declarations could not be resolved:
    /// each gets a lifecycle diagnostic and the `Errored` state, and nothing
    /// else is affected.
    pub(in crate::shell) fn record_capability_failures(
        &mut self,
        failures: &[(String, mesh_core_capability::CapabilityPolicyError)],
    ) {
        self.record_capability_failure_diagnostics(failures);
        self.mark_capability_failed_modules(failures.iter().map(|(id, _)| id.as_str()));
    }

    pub fn resolve_modules(&mut self) -> Result<(), ShellRunError> {
        let active_graph = self.load_installed_module_graph_cached()?.clone();
        let resources = self.prepare_resource_snapshot(&active_graph, &self.settings_store)?;
        self.commit_resource_snapshot(&resources)?;
        self.sync_module_graph_health(&active_graph);
        let (effective_capabilities, capability_failures) =
            super::profile::candidate_capabilities(&active_graph, &self.modules);
        self.effective_capabilities = effective_capabilities;
        self.record_capability_failures(&capability_failures);
        let ids: Vec<String> = self.modules.keys().cloned().collect();
        for id in ids {
            if let Some(module) = self.modules.get_mut(&id) {
                if module.state == ModuleState::Discovered && active_graph.module(&id).is_some() {
                    if let Err(e) = module.transition(ModuleState::Resolved) {
                        tracing::warn!("failed to resolve module {id}: {e}");
                    }
                }
            }
        }
        Ok(())
    }

    pub fn module(&self, id: &str) -> Option<&ModuleInstance> {
        self.modules.get(id)
    }

    pub fn modules(&self) -> impl Iterator<Item = (&str, ModuleState)> {
        self.modules
            .iter()
            .map(|(id, inst)| (id.as_str(), inst.state))
    }

    /// Whether a profile root whose module failed to compile is left out
    /// instead of failing the whole activation. The failure is recorded
    /// against the module, so the rest of the profile keeps running.
    pub(super) fn skip_failed_frontend_root(
        &mut self,
        catalog: &FrontendCatalog,
        instance_id: &str,
        module_id: &str,
    ) -> bool {
        let Some(failure) = catalog.module_failure(module_id) else {
            return false;
        };
        let message = format!(
            "profile root {instance_id} is not mounted: module '{module_id}' failed to load: {}",
            failure.message
        );
        tracing::error!("{message}");
        self.diagnostics
            .record_lifecycle_error(module_id, "frontend_load_failed", message.clone());
        if let Some(module) = self.modules.get_mut(module_id) {
            let _ = module.mark_failed(message);
        }
        true
    }

    pub(super) fn load_frontend_components(&mut self) -> Result<(), ShellRunError> {
        if !self.components.is_empty() {
            return Ok(());
        }

        let graph = self.load_installed_module_graph_cached()?.clone();
        let frontend_catalog = FrontendCatalog::from_modules(&self.modules, Some(&graph))?;
        self.frontend_catalog
            .replace_with_graph(frontend_catalog, None, &graph);
        let frontend_catalog = self.frontend_catalog.snapshot().catalog;
        let enabled_frontends = self.installed_enabled_frontend_ids();
        let locale_snapshot = self.locale.snapshot();
        let interface_catalog = self.interfaces.snapshot();
        if let Some(profile_id) = self.active_profile_id.clone() {
            let paths = mesh_core_module::package::ProfilePaths::from_root_graph(
                &self.installed_module_graph_path(),
            )?;
            let profile = resolve_profile(&paths.load(&profile_id)?, &graph)?;
            let entries = frontend_catalog.mountable_roots();
            for (instance_id, root) in profile.roots.iter().filter(|(_, root)| root.is_active()) {
                if !entries.contains_key(&root.module)
                    && self.skip_failed_frontend_root(&frontend_catalog, instance_id, &root.module)
                {
                    continue;
                }
                let entry = entries.get(&root.module).ok_or_else(|| {
                    ShellRunError::FrontendComposition {
                        message: format!(
                            "profile root {instance_id} has no mountable frontend or component entrypoint"
                        ),
                    }
                })?;
                self.register_component(Box::new(
                    FrontendSurfaceComponent::new(
                        entry.compiled.clone(),
                        entry.module_dir.clone(),
                        self.frontend_catalog.clone(),
                        interface_catalog.clone(),
                        self.settings_store.clone(),
                    )
                    .with_effective_capabilities(self.effective_capabilities.clone())
                    .with_instance_id(instance_id)
                    .with_locale_snapshot(locale_snapshot.clone())
                    .with_deferred_declared_icon_diagnostics(),
                ));
            }
            return Ok(());
        }
        for entry in frontend_catalog.top_level_surfaces_filtered(Some(&enabled_frontends)) {
            self.register_component(Box::new(
                FrontendSurfaceComponent::new(
                    entry.compiled,
                    entry.module_dir,
                    self.frontend_catalog.clone(),
                    interface_catalog.clone(),
                    self.settings_store.clone(),
                )
                .with_effective_capabilities(self.effective_capabilities.clone())
                .with_locale_snapshot(locale_snapshot.clone())
                .with_deferred_declared_icon_diagnostics(),
            ));
        }

        Ok(())
    }

    #[cfg(test)]
    pub(in crate::shell) fn activate_frontend_module_with_locale(
        &mut self,
        module_id: &str,
        graph: &InstalledModuleGraph,
        locale: LocaleEngine,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let previous_catalog = self.frontend_catalog.snapshot().catalog;
        let catalog = FrontendCatalog::from_modules_reusing(
            &self.modules,
            Some(graph),
            Some(&previous_catalog),
        )?;
        let entry = catalog
            .top_level_surfaces()
            .into_iter()
            .find(|entry| entry.compiled.manifest.package.id == module_id);
        let previous_catalog = self
            .frontend_catalog
            .replace_with_graph(catalog, None, graph);

        let Some(entry) = entry else {
            // Widgets and component-only frontend packages own no surface.
            self.locale = locale;
            self.sync_frontend_catalog_components();
            return Ok(VecDeque::new());
        };
        let instance_ids = if let Some(profile_id) = &self.active_profile_id {
            let paths = mesh_core_module::package::ProfilePaths::from_root_graph(
                &self.installed_module_graph_path(),
            )?;
            resolve_profile(&paths.load(profile_id)?, graph)?
                .roots
                .into_iter()
                .filter(|(_, root)| root.is_active() && root.module == module_id)
                .map(|(instance_id, _)| instance_id)
                .collect::<Vec<_>>()
        } else {
            vec![entry.compiled.surface_id().to_string()]
        };
        let existing = self
            .components
            .iter()
            .map(|runtime| runtime.surface_id.clone())
            .collect::<HashSet<_>>();
        let mounted = (|| {
            let interface_catalog = self.interfaces.snapshot();
            let mut mounted = Vec::new();
            for instance_id in instance_ids {
                if existing.contains(&instance_id) {
                    continue;
                }
                if let Some(module) = self.modules.get_mut(module_id) {
                    if let Err(error) = module.mark_loaded() {
                        tracing::warn!(
                            module_id,
                            "frontend activation did not load module: {error}"
                        );
                    }
                }
                let mut component = FrontendSurfaceComponent::new(
                    entry.compiled.clone(),
                    entry.module_dir.clone(),
                    self.frontend_catalog.clone(),
                    interface_catalog.clone(),
                    self.settings_store.clone(),
                )
                .with_effective_capabilities(self.effective_capabilities.clone())
                .with_instance_id(&instance_id)
                .with_locale_snapshot(locale.snapshot());
                let diagnostics = self
                    .diagnostics
                    .register_instance(module_id.to_string(), instance_id.clone());
                let mut requests = VecDeque::from(
                    component
                        .mount(ComponentContext {
                            component_id: module_id.to_string(),
                            surface_id: instance_id,
                            diagnostics,
                        })
                        .map_err(ShellRunError::Component)?,
                );
                component
                    .locale_changed(&locale)
                    .map_err(ShellRunError::Component)?;
                requests.extend(self.seed_frontend_services(&mut component)?);
                mounted.push((component, requests));
            }
            Ok::<_, ShellRunError>(mounted)
        })();
        let mounted = match mounted {
            Ok(mounted) => mounted,
            Err(error) => {
                if let Some(module) = self.modules.get_mut(module_id) {
                    let _ = module.mark_failed(error.to_string());
                }
                let candidate_version = previous_catalog.version.wrapping_add(1);
                if !self
                    .frontend_catalog
                    .restore_if_current(candidate_version, previous_catalog)
                {
                    tracing::warn!(
                        module_id,
                        "skipping frontend catalog rollback because a newer generation is active"
                    );
                }
                return Err(error);
            }
        };
        let mut requests = VecDeque::new();
        for (component, component_requests) in mounted {
            let module_id = component.id().to_string();
            let runtime = self.register_mounted_component(Box::new(component));
            requests.extend(runtime.effect_origin().attribute(component_requests));
            if let Some(module) = self.modules.get_mut(&module_id) {
                let _ = module.mark_initialized();
                if let Err(error) = module.mark_running() {
                    tracing::warn!(
                        module_id,
                        "frontend activation lifecycle transition failed: {error}"
                    );
                }
            }
        }
        self.locale = locale;
        self.sync_frontend_catalog_components();
        tracing::info!(module_id, "activated frontend module live");
        Ok(requests)
    }

    #[cfg(test)]
    pub(in crate::shell) fn activate_frontend_module(
        &mut self,
        module_id: &str,
        graph: &InstalledModuleGraph,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let locale = self.prepare_locale_for_graph(graph)?;
        self.activate_frontend_module_with_locale(module_id, graph, locale)
    }

    #[cfg(test)]
    pub(in crate::shell) fn deactivate_frontend_module(
        &mut self,
        module_id: &str,
        graph: Option<&InstalledModuleGraph>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let locale = match graph {
            Some(graph) => self.prepare_locale_for_graph(graph)?,
            None => self.locale.clone(),
        };
        let previous_catalog = self.frontend_catalog.snapshot().catalog;
        let catalog =
            FrontendCatalog::from_modules_reusing(&self.modules, graph, Some(&previous_catalog))?;
        if let Some(graph) = graph {
            self.frontend_catalog
                .replace_with_graph(catalog, None, graph);
        } else {
            self.frontend_catalog.replace(catalog, None);
        }
        self.sync_frontend_catalog_components();

        let indices = self
            .components
            .iter()
            .enumerate()
            .filter(|(_, runtime)| runtime.component.id() == module_id)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if indices.is_empty() {
            if let Some(module) = self.modules.get_mut(module_id)
                && let Err(error) = module.mark_unloaded()
            {
                tracing::debug!(
                    module_id,
                    "frontend module without mounted instances could not be unloaded: {error}"
                );
            }
            self.locale = locale;
            return Ok(VecDeque::new());
        }
        let mut removed_surfaces = Vec::new();
        let mut requests = VecDeque::new();
        for index in indices.into_iter().rev() {
            let surface_id = self.components[index].surface_id.clone();
            let module_id = self.components[index].component.id().to_string();
            requests.extend(self.retire_component(index, "frontend deactivation"));
            if let Some(module) = self.modules.get_mut(&module_id)
                && let Err(error) = module.mark_unloaded()
            {
                tracing::warn!(
                    module_id,
                    "frontend unload lifecycle transition failed: {error}"
                );
            }
            removed_surfaces.push(surface_id);
        }
        self.locale = locale;
        tracing::info!(module_id, "deactivated frontend module live");
        for surface_id in removed_surfaces {
            match self.broadcast_core_event(CoreEvent::SurfaceVisibilityChanged {
                surface_id,
                visible: false,
            }) {
                Ok(next) => requests.extend(next),
                Err(error) => tracing::warn!(
                    module_id,
                    "frontend was disabled but its visibility notification failed: {error}"
                ),
            }
        }
        Ok(requests)
    }

    /// Remove a mounted component and every piece of shell state keyed by its
    /// surface: child and parent surfaces, queued effects, pending service
    /// call routes, popover and focus bookkeeping. Returns the effects its
    /// unmount emitted, for the caller to dispatch.
    pub(in crate::shell) fn retire_component(
        &mut self,
        index: usize,
        reason: &str,
    ) -> VecDeque<SourcedRequest> {
        self.invalidate_debug_snapshot_cache();
        let surface_id = self.components[index].surface_id.clone();
        let module_id = self.components[index].component.id().to_string();
        let origin = self.components[index].effect_origin();
        let effects = match self.components[index].unmount() {
            Ok(effects) => origin.attribute(effects).collect(),
            Err(error) => {
                tracing::warn!(module_id, error = %error, "{reason} unmount failed");
                self.contain_component_failure(index, "unmount", &error);
                VecDeque::new()
            }
        };
        self.destroy_all_child_surfaces(index);
        self.presentation_engine.destroy_surface(&surface_id);
        self.components.remove(index);
        self.diagnostics.unregister(&module_id, &surface_id);
        self.core.surfaces.remove(&surface_id);
        self.surfaces.remove(&surface_id);
        self.forget_hover_bridge(&surface_id);
        self.pending_popover_hides.remove(&surface_id);
        if self
            .pending_popup_grab
            .as_ref()
            .is_some_and(|pending| pending.surface_id == surface_id)
        {
            self.pending_popup_grab = None;
        }
        self.transfer_owned_keyboard_modes.remove(&surface_id);
        if self.keyboard_focus_surface.as_deref() == Some(surface_id.as_str()) {
            self.keyboard_focus_surface = None;
        }
        self.discard_runtime_effects(&surface_id);
        self.pending_service_call_routes
            .retain(|_, route| route.instance_id != surface_id);
        self.rebuild_component_surface_index();
        self.service_delivery_index.mark_dirty();
        effects
    }

    pub(super) fn unmount_components(&mut self) -> VecDeque<SourcedRequest> {
        self.invalidate_debug_snapshot_cache();
        let mut requests = VecDeque::new();
        let module_ids = self
            .components
            .iter()
            .map(|runtime| runtime.component.id().to_string())
            .collect::<HashSet<_>>();
        for component_index in 0..self.components.len() {
            let runtime = &mut self.components[component_index];
            match runtime.unmount() {
                Ok(component_requests) => {
                    requests.extend(runtime.effect_origin().attribute(component_requests))
                }
                Err(error) => {
                    tracing::warn!(
                        component_id = self.components[component_index].component.id(),
                        error = %error,
                        "frontend shutdown unmount failed"
                    );
                    self.contain_component_failure(component_index, "unmount", &error);
                }
            }
        }
        for module_id in module_ids {
            if let Some(module) = self.modules.get_mut(&module_id)
                && let Err(error) = module.mark_unloaded()
            {
                tracing::debug!(
                    module_id,
                    "frontend shutdown could not unload module: {error}"
                );
            }
        }
        requests
    }

    pub(in crate::shell) fn sync_frontend_catalog_components(&mut self) -> bool {
        let mut invalidated = false;
        for runtime in &mut self.components {
            let changed = runtime.component.frontend_catalog_changed();
            if changed {
                runtime.source_paths = runtime
                    .component
                    .watched_source_paths()
                    .into_iter()
                    .map(|path| {
                        let mtime = watched_source_mtime(&path);
                        (path, mtime)
                    })
                    .collect();
            }
            invalidated |= changed;
        }
        if invalidated {
            self.service_delivery_index.mark_dirty();
        }
        invalidated
    }

    fn installed_enabled_frontend_ids(&self) -> HashSet<String> {
        let graph = self
            .installed_module_graph
            .as_ref()
            .expect("frontend loading requires a validated installed module graph");
        graph
            .frontend_modules()
            .into_iter()
            .map(|module| module.id.clone())
            .collect()
    }

    pub(super) fn register_component(&mut self, component: Box<dyn ShellComponent>) {
        self.invalidate_debug_snapshot_cache();
        let surface_id = component.surface_id().to_string();
        // Lock and authentication surfaces appear only when their authority
        // maps them.
        let initial_visibility = component.surface_role() != mesh_core_wayland::SurfaceRole::Lock
            && !component.is_auth_prompt()
            && component
                .initial_visibility()
                .unwrap_or_else(default_surface_visibility);
        self.core
            .surfaces
            .entry(surface_id.clone())
            .or_insert_with(|| SurfaceState {
                visible: initial_visibility,
                closing_until: None,
            });
        let stub = self.surfaces.entry(surface_id.clone()).or_default();
        stub.role = component.surface_role();
        let component_index = self.components.len();
        self.components.push(ComponentRuntime::new(component));
        self.component_by_surface
            .insert(surface_id, component_index);
        self.service_delivery_index.mark_dirty();
    }

    /// Adopt a component that completed its mount before activation. Only
    /// startup components pass through the bulk mount loop.
    pub(super) fn register_mounted_component(
        &mut self,
        component: Box<dyn ShellComponent>,
    ) -> &mut ComponentRuntime {
        let index = self.components.len();
        self.register_component(component);
        let runtime = &mut self.components[index];
        runtime.mounted = true;
        runtime
    }

    pub(super) fn mount_components(&mut self) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let mut requests = VecDeque::new();
        for component_index in 0..self.components.len() {
            let module_id = self.components[component_index].component.id().to_string();
            if let Some(module) = self.modules.get_mut(&module_id)
                && let Err(error) = module.mark_loaded()
            {
                tracing::warn!(module_id, "frontend mount did not load module: {error}");
            }
            let diagnostics = self.diagnostics.register_instance(
                module_id.clone(),
                self.components[component_index].surface_id.clone(),
            );
            let ctx = ComponentContext {
                component_id: module_id.clone(),
                surface_id: self.components[component_index].surface_id.clone(),
                diagnostics,
            };
            self.components[component_index].mounted = true;
            let runtime = &mut self.components[component_index];
            match runtime.component.mount(ctx) {
                Ok(component_requests) => {
                    requests.extend(runtime.effect_origin().attribute(component_requests));
                    if let Some(module) = self.modules.get_mut(&module_id) {
                        let _ = module.mark_initialized();
                        if let Err(error) = module.mark_running() {
                            tracing::warn!(
                                module_id,
                                "frontend mount lifecycle transition failed: {error}"
                            );
                        }
                    }
                }
                Err(error) => {
                    self.contain_component_failure(component_index, "mount", &error);
                }
            }
            let surface_id = self.components[component_index].surface_id.clone();
            self.mark_startup(&format!("mounted {surface_id}"));
        }
        let checks = self
            .components
            .iter_mut()
            .filter_map(|runtime| runtime.component.take_deferred_mount_check())
            .collect::<Vec<_>>();
        self.pending_mount_checks.extend(checks);
        // Mount first so module scripts can establish their service proxy;
        // then deliver the revisioned effective settings snapshot normally.
        requests.extend(self.sync_settings_service_state()?);
        requests.extend(self.sync_composition_service_state()?);
        requests.extend(self.sync_packages_service_state()?);
        requests.extend(self.sync_diagnostics_service_state()?);
        self.service_delivery_index.mark_dirty();
        Ok(requests)
    }
}

impl Shell {
    /// Starts the mount-time diagnostic checks once every visible surface has
    /// painted. They run on one background thread: their cold host icon
    /// lookups compete with the lookups the first frames are waiting for.
    pub(in crate::shell) fn start_pending_mount_checks(&mut self) {
        if self.pending_mount_checks.is_empty()
            || self
                .profile_handoff
                .as_ref()
                .is_some_and(super::profile::ProfileHandoff::awaiting_incoming_paint)
            || self.components.iter().any(|runtime| {
                !runtime.painted && self.surface_is_effectively_visible(&runtime.surface_id)
            })
        {
            return;
        }
        let checks = std::mem::take(&mut self.pending_mount_checks);
        if let Err(error) = std::thread::Builder::new()
            .name("mesh-mount-check".into())
            .spawn(move || checks.into_iter().for_each(|check| check()))
        {
            tracing::warn!("mount diagnostics skipped: {error}");
        }
    }
}

/// Module instances for every module of `graph`, carrying the graph's
/// manifests. An instance already in `current` at the same path keeps its
/// lifecycle and health state; graph changes replace only its manifest.
pub(in crate::shell) fn graph_module_instances(
    graph: &InstalledModuleGraph,
    current: &HashMap<String, ModuleInstance>,
) -> HashMap<String, ModuleInstance> {
    let mut modules = HashMap::with_capacity(graph.modules().len());
    for node in graph.modules() {
        let Some(module_dir) = node.manifest_path.parent() else {
            tracing::error!(module_id = %node.id, "graph module manifest has no parent directory");
            continue;
        };
        let manifest = mesh_core_module::package::ModuleManifest::shared_runtime_manifest(
            &node.manifest_path,
            &node.manifest,
        );
        let instance = match current.get(&node.id) {
            Some(existing) if existing.path == module_dir => {
                let mut instance = existing.clone();
                instance.manifest = manifest;
                instance.manifest_path = node.manifest_path.clone();
                instance
            }
            _ => {
                tracing::debug!(
                    "discovered module: {} v{} ({})",
                    node.id,
                    manifest.package.version,
                    manifest.package.module_type,
                );
                ModuleInstance::new(
                    manifest,
                    module_dir.to_path_buf(),
                    node.manifest_path.clone(),
                    mesh_core_module::manifest::ManifestSource::CanonicalModuleJson,
                )
            }
        };
        modules.insert(node.id.clone(), instance);
    }
    modules
}

/// What a graph finding says about whether its module works. `names_provider`
/// is set when the finding blames one provider.
pub(in crate::shell) fn graph_finding_state(status: &str, names_provider: bool) -> ModuleHealthState {
    match status {
        // Authoring advice; the module works.
        "missing_frontend_accessibility" => ModuleHealthState::Healthy,
        // The icon paints as the missing marker.
        "missing_required_icon" | "missing_optional_icon" => ModuleHealthState::Degraded,
        // A desktop that selects no provider for an optional service chose to
        // do without it; a selected provider that cannot run is a fault.
        "optional_interface_unavailable" if !names_provider => ModuleHealthState::Healthy,
        "provider_unavailable" | "interface_unavailable" => ModuleHealthState::Unavailable,
        "interface_unconfigured" | "provider_degraded" => ModuleHealthState::Degraded,
        _ if ["required", "missing", "blocked", "conflict"]
            .iter()
            .any(|word| status.contains(word)) =>
        {
            ModuleHealthState::Unavailable
        }
        _ if status.contains("optional") => ModuleHealthState::Degraded,
        _ => ModuleHealthState::Healthy,
    }
}

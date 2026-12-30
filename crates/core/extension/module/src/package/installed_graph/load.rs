use super::super::trust::{SignedProvenance, TrustAssessment};
use super::super::{
    InstalledModuleEntry, MeshLock, ModuleId, ModuleManifest, ModuleManifestDiagnostic,
    ModuleManifestError, ModuleStore, ProfilePaths, RootModuleGraphManifest, RuntimeHold,
    RuntimeIncompatibility, ShellProfile, TrustTier, contained_path, load_module_signature,
    module_store_dir, module_tree_digest, resolve_composition_with_host, validate_module_tree,
};
use super::graph::CompositionContext;
use super::*;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn load_installed_module_graph(
    root_module_graph_path: &Path,
) -> Result<InstalledModuleGraph, ModuleManifestError> {
    load_installed_module_graph_with(
        root_module_graph_path,
        None,
        None,
        load_each_module_manifest,
    )
}

/// Resolve the installed graph against an explicit candidate profile without
/// changing `active-profile`. Live switching uses this to validate and prepare
/// a complete candidate before committing the pointer.
pub fn load_installed_module_graph_for_profile(
    root_module_graph_path: &Path,
    profile: &ShellProfile,
) -> Result<InstalledModuleGraph, ModuleManifestError> {
    load_installed_module_graph_with(
        root_module_graph_path,
        Some(profile),
        None,
        load_each_module_manifest,
    )
}

/// Reload the installed graph while a module is being edited. A module whose
/// `module.json` no longer loads keeps the manifest it had in `previous`, so
/// a half-typed manifest edit does not deactivate it while the remaining source
/// and any readable manifest identity are unchanged; a `module_manifest_retained`
/// diagnostic carries the load error until the file is fixed. A module with
/// no previous manifest is isolated as usual.
pub fn load_installed_module_graph_retaining(
    root_module_graph_path: &Path,
    candidate_profile: Option<&ShellProfile>,
    previous: &InstalledModuleGraph,
) -> Result<InstalledModuleGraph, ModuleManifestError> {
    load_installed_module_graph_with(
        root_module_graph_path,
        candidate_profile,
        Some(previous),
        load_each_module_manifest,
    )
}

/// The manifest `previous` loaded from `module_dir`, when it had one there.
fn retained_manifest(
    previous: Option<&InstalledModuleGraph>,
    module_dir: &Path,
) -> Option<LoadedModuleManifest> {
    let node = previous?
        .modules()
        .into_iter()
        .find(|node| node.manifest_path.parent() == Some(module_dir))?;
    let digest = super::super::lock::module_source_digest(module_dir).ok()?;
    if node.source_digest.as_deref() != Some(digest.as_str()) {
        return None;
    }
    if let Ok(content) = std::fs::read(module_dir.join("module.json"))
        && let Ok(document) = serde_json::from_slice::<serde_json::Value>(&content)
        && document.get("name").and_then(serde_json::Value::as_str) != Some(node.id.as_str())
    {
        return None;
    }
    Some(LoadedModuleManifest {
        manifest: node.manifest.clone(),
        path: node.manifest_path.clone(),
        source: node.manifest_source,
        diagnostics: Vec::new(),
        source_digest: None,
    })
}

/// A composition this binary is too old for was left out above. Name the
/// runtime requirement, since installing the module again would not help.
fn explain_missing_composition(
    error: ModuleManifestError,
    incompatibilities: &[RuntimeIncompatibility],
) -> ModuleManifestError {
    let ModuleManifestError::MissingComposition { module_id } = &error else {
        return error;
    };
    match incompatibilities.iter().find(|entry| &entry.module_id == module_id) {
        Some(entry) => ModuleManifestError::RuntimeTooOld {
            module_id: entry.module_id.clone(),
            path: entry.manifest_path.clone(),
            required: entry.required_revision,
            available: super::super::RUNTIME_REVISION,
        },
        None => error,
    }
}

/// The version of `module_id` that `previous` loaded, to keep in place of an
/// update this binary cannot run.
pub(in crate::package) fn held_module_version(
    previous: Option<&InstalledModuleGraph>,
    module_id: &str,
) -> Option<LoadedModuleManifest> {
    let node = previous?.module(module_id)?;
    Some(LoadedModuleManifest {
        manifest: node.manifest.clone(),
        path: node.manifest_path.clone(),
        source: node.manifest_source,
        diagnostics: Vec::new(),
        source_digest: None,
    })
}

fn declared_name(directory: &Path) -> Option<String> {
    let path = directory.join("module.json");
    super::super::validate_regular_file(&path, "module manifest").ok()?;
    let document: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    document.get("name")?.as_str().map(str::to_owned)
}

fn load_installed_module_graph_with(
    root_module_graph_path: &Path,
    candidate_profile: Option<&ShellProfile>,
    previous: Option<&InstalledModuleGraph>,
    load_manifests: impl Fn(&[PathBuf]) -> Vec<Result<LoadedModuleManifest, ModuleManifestError>>,
) -> Result<InstalledModuleGraph, ModuleManifestError> {
    let mut root = RootModuleGraphManifest::from_path(root_module_graph_path)?;
    let root_dir = root_module_graph_path.parent().ok_or_else(|| {
        ModuleManifestError::Validation(format!(
            "root module graph path must have a parent directory: {}",
            root_module_graph_path.display()
        ))
    })?;
    let lock = MeshLock::load_or_default(&root_dir.join("mesh.lock"))?;
    let modules_dir = root_dir.join(&root.modules_dir);
    let writable_dir = root.writable_modules_dir(root_dir);
    let mut primary = root
        .install_dir
        .as_ref()
        .map(|_| super::super::distribution::PrimaryInventory::new(&modules_dir, &lock))
        .transpose()?;
    let active_store = load_active_store(root_dir, lock.generation)?;
    if let Some((_, snapshot)) = &active_store {
        snapshot.check_lock(&lock)?;
    }
    let mut owned_ids = std::collections::BTreeSet::new();
    if !root.read_only_roots.is_empty() {
        owned_ids.extend(root.modules.keys().cloned());
        if let Some((_, snapshot)) = &active_store {
            owned_ids.extend(snapshot.modules.keys().cloned());
        }
    }
    let mut modules = Vec::new();
    // Modules left out because their directory or manifest could not be
    // read. One bad module never aborts the graph; it becomes a diagnostic.
    let mut isolated = Vec::new();
    let mut runtime_incompatibilities = Vec::new();

    if root.modules.is_empty() {
        // The root graph lists no modules: scan `modulesDir` for `module.json`
        // and build the installed set from each module's own manifest. The root
        // file then holds only decisions — `disabled`, `providers`, `layout`,
        // `theme` — and a discovered module is enabled unless disabled there.
        let mut discover = |tree: &Path| {
            let discovered = discover_module_dirs_reporting(tree);
            isolated.extend(discovered.skipped.into_iter().map(|(path, reason)| {
                isolated_module_diagnostic(
                    display_relative(&path, tree),
                    "module_discovery_failed",
                    format!("module directory {} was skipped: {reason}", path.display()),
                )
            }));
            discovered.dirs
        };
        let discovered = discover(&writable_dir);
        let mut module_dirs = if let Some((store, snapshot)) = &active_store {
            let mut directories = snapshot_module_dirs(store, snapshot)?;
            // A generation owns managed modules, not the unlocked authoring
            // inventory. Keep untracked distribution/local sources available.
            for directory in discovered {
                let managed_path = snapshot.modules.keys().any(|id| {
                    ModuleId::parse(id)
                        .is_ok_and(|id| directory == writable_dir.join(id.relative_path()))
                });
                let managed_name = declared_name(&directory)
                    .is_some_and(|name| snapshot.modules.contains_key(&name));
                if !managed_path && !managed_name {
                    directories.push(directory);
                }
            }
            directories
        } else {
            discovered
        };
        // A generation can replace a writable module but can never shadow
        // a distribution ID, including one excluded by this runtime.
        let package_count = module_dirs.len();
        if primary.is_some() {
            module_dirs.extend(discover(&modules_dir));
        }
        let loaded_manifests = load_manifests(&module_dirs);
        for (index, (module_dir, loaded)) in module_dirs
            .iter()
            .cloned()
            .zip(loaded_manifests)
            .enumerate()
        {
            let authored = index >= package_count;
            let tree = if authored {
                &modules_dir
            } else {
                &writable_dir
            };
            let loaded = match loaded {
                Ok(loaded) => loaded,
                Err(ModuleManifestError::RuntimeTooOld {
                    module_id,
                    path,
                    required,
                    ..
                }) => {
                    let held = held_module_version(
                        previous.filter(|old| {
                            if authored {
                                old.read_only_source(&module_id)
                                    == primary.as_ref().map(|inventory| &inventory.source)
                                    && old.module(&module_id).is_some_and(|node| {
                                        node.manifest_path.parent() == Some(&module_dir)
                                    })
                            } else {
                                old.read_only_source(&module_id).is_none()
                            }
                        }),
                        &module_id,
                    );
                    if held.is_none()
                        && let Some(inventory) = &mut primary
                    {
                        inventory.claim(&module_id, authored)?;
                    }
                    runtime_incompatibilities.push(RuntimeIncompatibility {
                        module_id,
                        manifest_path: path,
                        required_revision: required,
                        hold: if held.is_some() {
                            RuntimeHold::Held
                        } else {
                            RuntimeHold::Excluded
                        },
                    });
                    match held {
                        Some(held) => held,
                        None => continue,
                    }
                }
                Err(error) => match retained_manifest(previous, &module_dir) {
                    Some(retained) => {
                        isolated.push(isolated_module_diagnostic(
                            retained.manifest.name.clone(),
                            "module_manifest_retained",
                            format!(
                                "module at {} keeps its last valid manifest: {error}",
                                module_dir.display()
                            ),
                        ));
                        retained
                    }
                    None => {
                        // A broken writable module is still owned locally.
                        // A distribution must never silently take its ID.
                        if (primary.is_some() || !root.read_only_roots.is_empty())
                            && let Some(id) = declared_name(&module_dir)
                            && ModuleId::parse(&id).is_ok()
                        {
                            if let Some(inventory) = &mut primary {
                                inventory.claim(&id, authored)?;
                            }
                            owned_ids.insert(id);
                        }
                        isolated.push(isolated_module_diagnostic(
                            display_relative(&module_dir, tree),
                            "module_manifest_invalid",
                            format!("module at {} was not loaded: {error}", module_dir.display()),
                        ));
                        continue;
                    }
                },
            };
            let name = loaded.manifest.name.clone();
            if let Some(inventory) = &mut primary {
                inventory.claim(&name, authored)?;
            }
            let kind = loaded.manifest.mesh.kind;
            let relative = if active_store
                .as_ref()
                .is_some_and(|(_, snapshot)| snapshot.modules.contains_key(&name))
            {
                ModuleId::parse(&name)?.relative_path().to_string()
            } else {
                module_dir
                    .strip_prefix(tree)
                    .unwrap_or(&module_dir)
                    .to_string_lossy()
                    .replace('\\', "/")
            };
            let enabled = !root.disabled.iter().any(|disabled| disabled == &name);
            root.modules.insert(
                name,
                InstalledModuleEntry {
                    kind,
                    path: relative,
                    enabled,
                },
            );
            modules.push(loaded);
        }
    } else {
        let module_dirs = root
            .modules
            .keys()
            .map(|id| {
                if let Some((store, snapshot)) = &active_store
                    && let Some(module) = snapshot.modules.get(id)
                {
                    store.object(&module.digest)
                } else {
                    root.installed_module_path(&modules_dir, id)
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        let module_ids = root.modules.keys().cloned().collect::<Vec<_>>();
        let loaded_manifests = load_manifests(&module_dirs);
        for ((module_id, module_dir), loaded) in module_ids
            .into_iter()
            .zip(&module_dirs)
            .zip(loaded_manifests)
        {
            let (status, message, kept) = match loaded {
                Ok(loaded) => {
                    modules.push(loaded);
                    continue;
                }
                Err(ModuleManifestError::RuntimeTooOld { path, required, .. }) => {
                    let held = held_module_version(
                        previous.filter(|old| old.read_only_source(&module_id).is_none()),
                        &module_id,
                    );
                    runtime_incompatibilities.push(RuntimeIncompatibility {
                        module_id: module_id.clone(),
                        manifest_path: path,
                        required_revision: required,
                        hold: if held.is_some() {
                            RuntimeHold::Held
                        } else {
                            RuntimeHold::Excluded
                        },
                    });
                    (None, String::new(), held)
                }
                Err(error) => {
                    match retained_manifest(previous, module_dir)
                        .filter(|retained| retained.manifest.name == module_id)
                    {
                        Some(retained) => (
                            Some("module_manifest_retained"),
                            format!(
                                "installed module {module_id} keeps its last valid manifest: {error}"
                            ),
                            Some(retained),
                        ),
                        None => (
                            Some("module_manifest_invalid"),
                            format!("installed module {module_id} was not loaded: {error}"),
                            None,
                        ),
                    }
                }
            };
            if let Some(status) = status {
                isolated.push(isolated_module_diagnostic(
                    module_id.clone(),
                    status,
                    message,
                ));
            }
            match kept {
                Some(kept) => modules.push(kept),
                None => {
                    // Drop the entry and every root decision naming it, so the
                    // graph treats it as absent rather than failing to build.
                    root.modules.remove(&module_id);
                    root.providers.retain(|_, provider| provider != &module_id);
                    if root.layout.as_ref().is_some_and(|layout| {
                        layout.entrypoint.split(':').next() == Some(module_id.as_str())
                    }) {
                        root.layout = None;
                    }
                }
            }
        }
    }

    let mut distributions = super::super::distribution::ReadOnlyInventory::load(
        &mut root,
        owned_ids,
        &lock,
        previous,
        &mut modules,
        &mut runtime_incompatibilities,
        &load_manifests,
    )?;
    if let Some(primary) = primary {
        primary.register(&mut distributions);
    }

    // Profiles are opt-in: without an `active-profile` file the root graph's
    // decisions stay authoritative. Once selected, the profile owns composition
    // and the installed directory becomes availability only. Dependencies and
    // sole providers are inferred before enabled contributions are indexed.
    let active_profile;
    let profile = if let Some(profile) = candidate_profile {
        Some(profile)
    } else {
        let profile_paths = ProfilePaths::from_root_graph(root_module_graph_path)?;
        active_profile = profile_paths.load_active()?.map(|(_, profile)| profile);
        active_profile.as_ref()
    };
    // Activation and slot selection must see the same host and shell
    // bindings, including a root host for hand-built profiles.
    let mut composition = CompositionContext::default();
    let mut activation = None;
    if let Some(profile) = profile {
        let manifests = modules
            .iter()
            .map(|loaded| &*loaded.manifest)
            .collect::<Vec<_>>();
        let resolved = resolve_composition_with_host(
            profile,
            root.host.as_deref(),
            manifests.iter().copied(),
        )
        .map_err(|error| explain_missing_composition(error, &runtime_incompatibilities))?;
        let mut effective_profile = resolved.to_profile();
        effective_profile.dependency_forks = profile.dependency_forks.clone();
        for (upstream, fork) in &profile.dependency_forks {
            if distributions.sources.contains_key(fork) {
                return Err(ModuleManifestError::Validation(format!(
                    "read-only module {fork} cannot be the editable fork of {upstream}"
                )));
            }
            let target = modules
                .iter()
                .find(|module| &module.manifest.name == fork)
                .ok_or_else(|| {
                    ModuleManifestError::Validation(format!("fork {fork} is not installed"))
                })?;
            let dir = target.path.parent().ok_or_else(|| {
                ModuleManifestError::Validation(format!("fork {fork} has no module directory"))
            })?;
            let record = super::super::fork_record(dir)?.ok_or_else(|| {
                ModuleManifestError::Validation(format!("{fork} is not a tracked fork"))
            })?;
            if &record.upstream != upstream {
                return Err(ModuleManifestError::Validation(format!(
                    "fork {fork} tracks {}, not {upstream}",
                    record.upstream
                )));
            }
        }
        composition.dependency_forks = profile.dependency_forks.clone();
        composition.composition_module = profile.from.as_ref().map(|from| from.module.clone());
        composition.slots = resolved.spec.slots.clone();
        composition.icon_pack_chain = Some(resolved.spec.resources.icons().to_vec());
        composition.font_pack_chain = Some(resolved.spec.resources.fonts().to_vec());
        composition.language_pack_chain = Some(resolved.spec.resources.languages().to_vec());
        composition.sound_pack_chain = Some(resolved.spec.resources.sounds().to_vec());
        // A node-slot placement is meaningful only while its host root is
        // active. Orphaned overrides remain in the profile for diagnostics,
        // but must not pull their contributed modules into the activation
        // closure or make catalog validation fail.
        composition.node_slots = effective_profile.node_slots.clone();
        composition.orphaned_overrides = resolved.orphaned_overrides.clone();
        effective_profile.apply_resolved_activation(
            &mut root,
            &manifests,
            &resolved,
            Some(activation.insert(Default::default())),
        )?;
    }

    let mut rejected_members = lock.bundle_trust_failures(&root.trust_policy);
    distributions.check_bundles(&root.trust_policy, &mut rejected_members);
    let provenance_by_module = modules
        .iter()
        .map(|loaded| {
            let module_id = loaded.manifest.name.clone();
            let assessment = if let Some(entry) = lock.modules.get(&module_id) {
                root.trust_policy.assess(
                    &module_id,
                    &loaded.manifest.version,
                    &entry.digest,
                    entry.trust,
                    entry.signature.as_ref(),
                )
            } else {
                match unlocked_module_provenance(loaded) {
                    Ok((trust, digest, signature)) => root.trust_policy.assess(
                        &module_id,
                        &loaded.manifest.version,
                        &digest,
                        trust,
                        signature.as_ref(),
                    ),
                    // A malformed or unreadable detached signature rejects
                    // only its own module; the rest of the graph still loads.
                    Err(error) => TrustAssessment::rejected(TrustTier::Verified, error.to_string()),
                }
            };
            let assessment = match rejected_members.get(&module_id) {
                Some(error) => TrustAssessment::rejected(assessment.tier, error.clone()),
                None => assessment,
            };
            (module_id, assessment)
        })
        .collect::<std::collections::BTreeMap<String, TrustAssessment>>();
    Ok(InstalledModuleGraph::from_parts_with_provenance(
        root,
        modules,
        composition,
        provenance_by_module,
        activation.as_ref(),
    )?
    .with_distributions(distributions)
    .with_isolated_modules(isolated)
    .with_runtime_incompatibilities(runtime_incompatibilities))
}

/// Trust tier, tree digest and detached signature of a module with no lock entry.
fn unlocked_module_provenance(
    loaded: &LoadedModuleManifest,
) -> Result<(TrustTier, String, Option<SignedProvenance>), ModuleManifestError> {
    let module_root = loaded.path.parent().ok_or_else(|| {
        ModuleManifestError::Validation(format!(
            "module {} manifest has no containing directory",
            loaded.manifest.name
        ))
    })?;
    let Some(signature) = load_module_signature(module_root)? else {
        return Ok((
            TrustTier::for_unlocked_module(&loaded.manifest.name),
            String::new(),
            None,
        ));
    };
    Ok((
        TrustTier::Verified,
        module_tree_digest(module_root)?,
        Some(signature),
    ))
}

fn isolated_module_diagnostic(
    module_id: String,
    status: &str,
    message: String,
) -> ModuleGraphDiagnostic {
    ModuleGraphDiagnostic {
        contribution_id: None,
        module_id,
        status: status.into(),
        message,
    }
}

/// A module directory named relative to `modulesDir` for diagnostics.
fn display_relative(path: &Path, modules_dir: &Path) -> String {
    path.strip_prefix(modules_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn load_active_store(
    root_dir: &Path,
    generation: u64,
) -> Result<Option<(ModuleStore, super::super::ActivationSnapshot)>, ModuleManifestError> {
    let store_root = module_store_dir(root_dir);
    let active = store_root.join("active-generation");
    let metadata = match std::fs::symlink_metadata(&active) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if generation > 0 && ModuleStore::has_published_generation(&store_root, generation)? {
                return Err(ModuleManifestError::Validation(format!(
                    "mesh.lock generation {generation} has a snapshot but no active pointer"
                )));
            }
            return Ok(None);
        }
        Err(source) => {
            return Err(ModuleManifestError::Io {
                path: active,
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ModuleManifestError::Validation(format!(
            "active module generation {} must be a regular file",
            active.display()
        )));
    }
    let store = ModuleStore::new(store_root)?;
    let snapshot = store.pinned_active_snapshot()?.ok_or_else(|| {
        ModuleManifestError::Validation(
            "active module generation exists without an activation snapshot".into(),
        )
    })?;
    Ok(Some((store, snapshot)))
}

fn snapshot_module_dirs(
    store: &ModuleStore,
    snapshot: &super::super::ActivationSnapshot,
) -> Result<Vec<PathBuf>, ModuleManifestError> {
    snapshot
        .modules
        .values()
        .map(|module| store.object(&module.digest))
        .collect()
}

#[cfg(test)]
pub(in crate::package) fn load_discovered_module_manifests(
    module_dirs: &[PathBuf],
) -> Result<Vec<(PathBuf, LoadedModuleManifest)>, ModuleManifestError> {
    let manifests = load_module_manifests(module_dirs)?;
    Ok(module_dirs.iter().cloned().zip(manifests).collect())
}

/// Load ordered module directories without serializing file IO and JSON parsing
/// on the caller. Indexed parallel iteration preserves the input order.
#[cfg(test)]
pub(in crate::package) fn load_module_manifests(
    module_dirs: &[PathBuf],
) -> Result<Vec<LoadedModuleManifest>, ModuleManifestError> {
    let loaded = module_dirs
        .par_iter()
        .map(|module_dir| load_module_manifest(module_dir))
        .collect::<Vec<_>>();
    loaded.into_iter().collect()
}

#[cfg(test)]
pub(in crate::package) fn load_discovered_module_manifests_serial(
    module_dirs: &[PathBuf],
) -> Result<Vec<(PathBuf, LoadedModuleManifest)>, ModuleManifestError> {
    let manifests = load_module_manifests_serial(module_dirs)?;
    Ok(module_dirs.iter().cloned().zip(manifests).collect())
}

#[cfg(test)]
pub(in crate::package) fn load_module_manifests_serial(
    module_dirs: &[PathBuf],
) -> Result<Vec<LoadedModuleManifest>, ModuleManifestError> {
    module_dirs
        .iter()
        .map(|module_dir| load_module_manifest(module_dir))
        .collect()
}

/// Recursively find directories under `modules_dir` that contain a
/// `module.json`. Descent stops once a `module.json` is found, so nested
/// resources inside a module are never treated as separate modules. Results are
/// sorted for deterministic ordering.
#[cfg(test)]
pub(in crate::package) fn discover_module_dirs(modules_dir: &Path) -> Vec<PathBuf> {
    discover_module_dirs_reporting(modules_dir).dirs
}

/// Module directories found under `modulesDir`, plus every path that could
/// not be examined, with the reason. A skipped path is reported rather than
/// silently omitted so an unreadable module never looks like an uninstall.
#[derive(Debug, Default)]
pub(in crate::package) struct DiscoveredModuleDirs {
    pub(in crate::package) dirs: Vec<PathBuf>,
    pub(in crate::package) skipped: Vec<(PathBuf, String)>,
}

pub(in crate::package) fn discover_module_dirs_reporting(
    modules_dir: &Path,
) -> DiscoveredModuleDirs {
    discover_sources(modules_dir, false)
}

pub(in crate::package) fn discover_distribution_dirs(directory: &Path) -> DiscoveredModuleDirs {
    discover_sources(directory, true)
}

fn discover_sources(modules_dir: &Path, bundles: bool) -> DiscoveredModuleDirs {
    let mut discovered = DiscoveredModuleDirs::default();
    let metadata = match std::fs::symlink_metadata(modules_dir) {
        Ok(metadata) => metadata,
        // Only the writable modules directory may be absent on first use.
        Err(error) if !bundles && error.kind() == std::io::ErrorKind::NotFound => {
            return discovered;
        }
        Err(error) => {
            discovered
                .skipped
                .push((modules_dir.to_path_buf(), error.to_string()));
            return discovered;
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        discovered.skipped.push((
            modules_dir.to_path_buf(),
            "modules directory must be a real directory".into(),
        ));
        return discovered;
    }
    discover_module_dirs_into(modules_dir, &mut discovered, bundles);
    discovered.dirs.sort();
    discovered.skipped.sort();
    discovered
}

/// Links are refused before anything descends through them, so the walk stays
/// under `modulesDir` and meets each directory once.
fn discover_module_dirs_into(dir: &Path, discovered: &mut DiscoveredModuleDirs, bundles: bool) {
    let mut skip = |reason: String| discovered.skipped.push((dir.to_path_buf(), reason));
    let metadata = match std::fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) => return skip(error.to_string()),
    };
    if metadata.file_type().is_symlink() {
        return skip("symlinks under modulesDir are not followed".into());
    }
    if !metadata.is_dir() {
        return;
    }
    if bundles {
        match std::fs::symlink_metadata(dir.join("bundle.json")) {
            Ok(metadata) if metadata.is_file() => {
                // A bundle selects its own members. Recursion could expose
                // examples or fixtures that the publisher left private.
                discovered.dirs.push(dir.to_path_buf());
                return;
            }
            Ok(_) => return skip("bundle.json is not a regular file".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return skip(format!("bundle.json could not be read: {error}")),
        }
    }
    let module_json = dir.join("module.json");
    match std::fs::symlink_metadata(&module_json) {
        Ok(metadata) if metadata.is_file() => {
            discovered.dirs.push(dir.to_path_buf());
            return;
        }
        Ok(_) => return skip("module.json is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return skip(format!("module.json could not be read: {error}")),
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => return skip(error.to_string()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                discovered
                    .skipped
                    .push((dir.to_path_buf(), error.to_string()));
                continue;
            }
        };
        // Hidden directories hold staging copies and tool state (`.git`, an
        // in-progress fork), never installed modules.
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        match entry.file_type() {
            Ok(file_type) if file_type.is_dir() || file_type.is_symlink() => {
                discover_module_dirs_into(&path, discovered, bundles);
            }
            Ok(_) => {}
            Err(error) => discovered.skipped.push((path, error.to_string())),
        }
    }
}

/// Load each directory's manifest independently, in parallel, keeping one
/// result per directory so a single failure isolates only that module.
fn load_each_module_manifest(
    module_dirs: &[PathBuf],
) -> Vec<Result<LoadedModuleManifest, ModuleManifestError>> {
    module_dirs
        .par_iter()
        .map(|module_dir| {
            let source_digest = super::super::lock::validated_source_digest(module_dir)?;
            let mut loaded = load_manifest_of_valid_tree(module_dir)?;
            loaded.source_digest = source_digest;
            Ok(loaded)
        })
        .collect()
}

pub fn load_module_manifest(
    module_dir: &Path,
) -> Result<LoadedModuleManifest, ModuleManifestError> {
    validate_module_tree(module_dir)?;
    load_manifest_of_valid_tree(module_dir)
}

fn load_manifest_of_valid_tree(
    module_dir: &Path,
) -> Result<LoadedModuleManifest, ModuleManifestError> {
    let plugin_json = module_dir.join("plugin.json");
    if plugin_json.exists() {
        return Err(ModuleManifestError::Diagnostic {
            diagnostic: ModuleManifestDiagnostic::error(
                plugin_json,
                None,
                None,
                "plugin.json is not a supported MESH module manifest",
                "remove plugin.json or replace it with module.json",
            ),
        });
    }

    let module_json = module_dir.join("module.json");
    let package_json = module_dir.join("package.json");
    let mesh_toml = module_dir.join("mesh.toml");
    let existing = [&module_json, &package_json, &mesh_toml]
        .into_iter()
        .filter(|path| path.exists())
        .collect::<Vec<_>>();

    if existing.len() > 1 {
        let manifest_names = existing
            .iter()
            .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(ModuleManifestError::Diagnostic {
            diagnostic: ModuleManifestDiagnostic::error(
                module_dir,
                None,
                None,
                format!("ambiguous module manifest files found: {manifest_names}"),
                "keep canonical module.json and remove the old manifest file",
            ),
        });
    }

    if module_json.exists() {
        let content =
            std::fs::read_to_string(&module_json).map_err(|source| ModuleManifestError::Io {
                path: module_json.clone(),
                source,
            })?;
        let canonical = ModuleManifest::parsed_from(&module_json, &content).is_some()
            || crate::manifest::is_canonical_module_json(&content).map_err(|source| {
                ModuleManifestError::Json {
                    path: module_json.clone(),
                    source,
                }
            })?;
        if canonical {
            let mut manifest = ModuleManifest::from_source(&module_json, &content)?;
            resolve_external_interface_contracts(&mut manifest, module_dir)?;
            let diagnostics = manifest.localized_text_diagnostics(&module_json);
            return Ok(LoadedModuleManifest {
                manifest,
                path: module_json,
                source: ModuleManifestSource::CanonicalModuleJson,
                diagnostics,
                source_digest: None,
            });
        }

        let document: serde_json::Value =
            serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
                path: module_json.clone(),
                source,
            })?;
        let module_id = document
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let legacy_field = ["id", "type", "api_version"]
            .into_iter()
            .find(|field| document.get(field).is_some());
        let (field_path, message) = if let Some(field) = legacy_field {
            (
                Some(field.to_string()),
                format!("top-level {field} is a legacy module manifest field and is not supported"),
            )
        } else {
            (
                Some("$".into()),
                "legacy module.json shape uses id/type/api_version fields".into(),
            )
        };
        return Err(ModuleManifestError::Diagnostic {
            diagnostic: ModuleManifestDiagnostic::error(
                &module_json,
                module_id,
                field_path,
                message,
                "replace legacy module.json fields with canonical name/version/mesh",
            ),
        });
    }

    if package_json.exists() {
        return Err(ModuleManifestError::Diagnostic {
            diagnostic: ModuleManifestDiagnostic::error(
                package_json,
                None,
                None,
                "package.json is a legacy MESH module manifest path",
                "rename package.json to module.json",
            ),
        });
    }

    if mesh_toml.exists() {
        return Err(ModuleManifestError::Diagnostic {
            diagnostic: ModuleManifestDiagnostic::error(
                mesh_toml,
                None,
                None,
                "mesh.toml is a legacy MESH module manifest path",
                "replace mesh.toml with canonical module.json",
            ),
        });
    }

    Err(ModuleManifestError::Validation(format!(
        "no module.json found in {}",
        module_dir.display()
    )))
}

/// Replaces a module-relative external contract reference with its JSON object
/// before graph construction. Keeping the loaded manifest canonical means the
/// graph, runtime, and tooling share the existing contract path.
fn resolve_external_interface_contracts(
    manifest: &mut Arc<ModuleManifest>,
    module_dir: &Path,
) -> Result<(), ModuleManifestError> {
    let external = |declaration: &super::super::MeshInterfaceDeclaration| {
        matches!(declaration.contract, Some(serde_json::Value::String(_)))
    };
    let mesh = &manifest.mesh;
    if !mesh.interface.iter().chain(&mesh.interfaces).any(external) {
        return Ok(());
    }
    let manifest = Arc::make_mut(manifest);
    let module_id = manifest.name.clone();
    let mut declarations = manifest
        .mesh
        .interface
        .iter_mut()
        .chain(manifest.mesh.interfaces.iter_mut());

    for declaration in &mut declarations {
        let Some(serde_json::Value::String(relative_path)) = declaration.contract.as_ref() else {
            continue;
        };
        let path = contained_path(module_dir, relative_path, "external interface contract")?;
        // Read through the descriptor-relative reader so a file swapped after
        // the path check, or one past the source budget, is rejected.
        let content = mesh_core_files::ContainedFile::new(module_dir, relative_path)
            .and_then(|file| file.read_utf8_bounded(super::scan::MAX_SOURCE_FILE_BYTES as usize))
            .map_err(|error| {
                ModuleManifestError::Validation(format!(
                    "external contract '{relative_path}' for interface {} in module {module_id}: {error}",
                    declaration.name
                ))
            })?;
        let contract: serde_json::Value =
            serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
                path: path.clone(),
                source,
            })?;
        if !contract.is_object() {
            return Err(ModuleManifestError::Validation(format!(
                "external contract '{}' for interface {} in module {} must be a JSON object",
                relative_path, declaration.name, module_id
            )));
        }
        declaration.contract = Some(contract);
    }
    Ok(())
}

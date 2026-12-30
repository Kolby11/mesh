//! `mesh update`, `mesh rollback`, `mesh uninstall`, `mesh lock verify`.
//!
//! Updates stage local, Git and registry sources together and review their
//! combined graph before publication. A local file change can alter contracts
//! and permissions even when its declared version stays the same. The same
//! staged trees go through review and into the transaction journal.

use mesh_core_capability::{
    Capability, CapabilityCatalog, CapabilityPolicy, EffectiveCapabilities, PrivilegeLevel,
};
#[cfg(test)]
use mesh_core_module::package::module_install_path;
use mesh_core_module::package::{
    InstallApproval, InstallPlan, InstalledModuleGraph, LockedBundle, LockedModule, MeshLock,
    ModuleGraphDiff, ModuleId, ModuleManifest, ModuleSource, PackageTransaction, ProfilePaths,
    RegistryStep, RootModuleGraphManifest, StagedModuleSource, TrustTier, has_local_edits,
    load_authoring_snapshot, load_module_signature, module_tree_digest, review_install,
    validate_module_tree,
};
use mesh_core_service::{
    CompatibilityClass, diff_contracts, parse_contract_version, parse_interface_contract,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// How a module whose working tree differs from its locked digest is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditPolicy {
    /// Refuse and report. The default: an update must never silently discard
    /// work, and installed source is directly editable by design.
    Refuse,
    /// Leave the module at its locked revision and continue with the rest.
    Keep,
    /// Discard local changes.
    Replace,
}

const UPDATE_USAGE: &str =
    "usage: mesh-shell update [<module-id>|--all] [--dry-run] [--keep|--replace]";

/// Typed arguments for the update command. Parsing happens before opening a
/// package transaction so malformed invocations cannot create journals or
/// touch the installed graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOptions {
    pub only: Option<String>,
    pub policy: EditPolicy,
    pub dry_run: bool,
}

impl UpdateOptions {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut target: Option<Option<String>> = None;
        let mut policy: Option<EditPolicy> = None;
        let mut dry_run = false;

        for argument in args {
            match argument.as_str() {
                "--all" => {
                    if target.is_some() {
                        return Err(format!(
                            "update accepts only one target; do not combine --all or multiple module ids\n{UPDATE_USAGE}"
                        ));
                    }
                    target = Some(None);
                }
                "--dry-run" => {
                    if dry_run {
                        return Err(format!("duplicate --dry-run\n{UPDATE_USAGE}"));
                    }
                    dry_run = true;
                }
                "--keep" => {
                    if policy.is_some() {
                        return Err(format!(
                            "update accepts only one of --keep and --replace\n{UPDATE_USAGE}"
                        ));
                    }
                    policy = Some(EditPolicy::Keep);
                }
                "--replace" => {
                    if policy.is_some() {
                        return Err(format!(
                            "update accepts only one of --keep and --replace\n{UPDATE_USAGE}"
                        ));
                    }
                    policy = Some(EditPolicy::Replace);
                }
                value if value.starts_with('-') => {
                    return Err(format!("unknown update option: {value}\n{UPDATE_USAGE}"));
                }
                value => {
                    if target.is_some() {
                        return Err(format!(
                            "update accepts only one target; do not combine --all or multiple module ids\n{UPDATE_USAGE}"
                        ));
                    }
                    let module_id = ModuleId::parse(value).map_err(|error| {
                        format!("invalid update target: {error}\n{UPDATE_USAGE}")
                    })?;
                    target = Some(Some(module_id.as_str().to_owned()));
                }
            }
        }

        Ok(Self {
            only: target.flatten(),
            policy: policy.unwrap_or(EditPolicy::Refuse),
            dry_run,
        })
    }
}

#[derive(Debug, Clone)]
pub struct CandidateModule {
    pub module_id: String,
    pub locked: LockedModule,
    pub candidate_version: String,
    pub candidate_revision: Option<String>,
    pub candidate_manifest: ModuleManifest,
    /// The published version to fetch, for a module from a registry.
    pub registry: Option<RegistryStep>,
}

impl CandidateModule {
    pub fn is_unchanged(&self) -> bool {
        self.candidate_revision == self.locked.revision
            && self.candidate_version == self.locked.version
    }
}

#[derive(Debug, Default)]
pub struct UpdatePlan {
    reviewed_lock: Option<MeshLock>,
    pub additions: BTreeMap<String, RegistryStep>,
    pub bundles: BTreeMap<String, LockedBundle>,
    /// Sources already materialized for content or bundle comparison. A
    /// local change need not have a new version or Git revision.
    prepared_trees: BTreeMap<String, PathBuf>,
    pub candidates: Vec<CandidateModule>,
    /// Contract changes that break an installed consumer.
    pub breaking: Vec<String>,
    /// Contract changes where a provider built against the locked contract
    /// cannot serve consumers built against the candidate contract.
    pub provider_breaking: Vec<String>,
    /// New required capabilities needing explicit approval.
    pub capability_additions: Vec<(String, Capability, PrivilegeLevel)>,
    /// Modules with local edits, under `EditPolicy::Refuse`.
    pub edited: Vec<String>,
    /// Edited modules or whole bundles skipped by `EditPolicy::Keep`.
    pub kept: BTreeSet<String>,
    /// Modules whose local edits will be discarded by `EditPolicy::Replace`.
    pub replaced: BTreeSet<String>,
    /// Required dependency/provider failures in the staged candidate graph.
    pub graph_breaking: Vec<String>,
    /// The exact capability decisions made for the staged graph.
    pub capability_decisions: BTreeMap<String, EffectiveCapabilities>,
    /// Normalized activation changes between the installed and candidate
    /// graphs. This is the source for dry-run provider/profile output.
    pub graph_diff: Option<ModuleGraphDiff>,
    /// Candidate module trees materialized before the plan is classified. These
    /// paths remain inside the transaction workspace until commit or abort.
    pub staged_paths: BTreeMap<String, PathBuf>,
}

impl UpdatePlan {
    pub fn is_refused(&self) -> bool {
        !self.breaking.is_empty()
            || !self.provider_breaking.is_empty()
            || !self.capability_additions.is_empty()
            || !self.edited.is_empty()
            || !self.graph_breaking.is_empty()
    }

    fn prepare_tree(
        &mut self,
        manifest: ModuleManifest,
        locked: &LockedModule,
        source: &StagedModuleSource,
        registry: Option<RegistryStep>,
    ) {
        let id = manifest.name.clone();
        self.prepared_trees
            .insert(id.clone(), source.path().to_path_buf());
        self.candidates.push(CandidateModule {
            module_id: id,
            locked: locked.clone(),
            candidate_version: manifest.version.clone(),
            candidate_manifest: manifest,
            candidate_revision: source.revision().map(str::to_owned),
            registry,
        });
    }

    pub fn changed(&self) -> impl Iterator<Item = &CandidateModule> {
        self.candidates.iter().filter(|candidate| {
            !candidate.is_unchanged()
                || self.replaced.contains(&candidate.module_id)
                || self.prepared_trees.contains_key(&candidate.module_id)
        })
    }
}

/// Read a module's manifest at a git revision without checking it out.
///
/// One `git show` is enough to learn the candidate version, which is what turns
/// a bare commit into something with update semantics.
#[cfg(test)]
pub fn manifest_at_revision(repository: &Path, revision: &str) -> Result<ModuleManifest, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repository)
        .arg("show")
        .arg(format!("{revision}:module.json"))
        .output()
        .map_err(|error| format!("failed to run git show: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git show {revision}:module.json failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let content = String::from_utf8_lossy(&output.stdout).to_string();
    let mut manifest =
        ModuleManifest::from_json_str(&content).map_err(|error| error.to_string())?;
    resolve_external_contracts_at_revision(repository, revision, &mut manifest)?;
    Ok(manifest)
}

#[cfg(test)]
fn resolve_external_contracts_at_revision(
    repository: &Path,
    revision: &str,
    manifest: &mut ModuleManifest,
) -> Result<(), String> {
    let mut declarations = manifest
        .mesh
        .interface
        .iter_mut()
        .chain(manifest.mesh.interfaces.iter_mut());
    for declaration in &mut declarations {
        let Some(serde_json::Value::String(relative_path)) = declaration.contract.as_ref() else {
            continue;
        };
        let relative_path = relative_path.clone();
        let path = Path::new(&relative_path);
        if path.as_os_str().is_empty()
            || path.is_absolute()
            || path.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::CurDir
                        | std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(format!(
                "external contract path '{}' for interface {} is not module-relative",
                relative_path, declaration.name
            ));
        }
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .arg("show")
            .arg(format!("{revision}:{relative_path}"))
            .output()
            .map_err(|error| {
                format!(
                    "failed to read external contract '{}' at {revision}: {error}",
                    relative_path
                )
            })?;
        if !output.status.success() {
            return Err(format!(
                "git show {revision}:{relative_path} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| {
            format!(
                "external contract '{}' at {revision} is not valid JSON: {error}",
                relative_path
            )
        })?;
        if !value.is_object() {
            return Err(format!(
                "external contract '{}' for interface {} must be a JSON object",
                relative_path, declaration.name
            ));
        }
        declaration.contract = Some(value);
    }
    Ok(())
}

/// Resolve the revision a git ref currently points at.
pub fn resolve_revision(repository: &Path, reference: Option<&str>) -> Result<String, String> {
    // Resolve a configured origin without fetching into the installed checkout.
    // A planning pass must not change the live repository's refs or index.
    if has_origin(repository) {
        let remote = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(["remote", "get-url", "origin"])
            .output()
            .map_err(|error| format!("failed to read git origin: {error}"))?;
        if !remote.status.success() {
            return Err(format!(
                "git remote get-url origin failed: {}",
                String::from_utf8_lossy(&remote.stderr).trim()
            ));
        }
        return resolve_remote_revision(String::from_utf8_lossy(&remote.stdout).trim(), reference);
    }
    let target = reference.unwrap_or("HEAD");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repository)
        .arg("rev-parse")
        .arg(target)
        .output()
        .map_err(|error| format!("failed to run git rev-parse: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot resolve {target}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn has_origin(repository: &Path) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(["remote", "get-url", "origin"])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Resolve a remote ref without fetching into the installed checkout.
fn resolve_remote_revision(remote: &str, reference: Option<&str>) -> Result<String, String> {
    let mut queries = Vec::new();
    if let Some(reference) = reference {
        if reference.starts_with("refs/") {
            queries.push(reference.to_string());
        } else {
            queries.push(format!("refs/heads/{reference}"));
            queries.push(format!("refs/tags/{reference}"));
            queries.push(reference.to_string());
        }
    } else {
        queries.push("HEAD".into());
    }

    let mut last_error = String::new();
    for query in queries {
        let output = std::process::Command::new("git")
            .args(["ls-remote", "--exit-code"])
            .arg(remote)
            .arg(&query)
            .output()
            .map_err(|error| format!("failed to run git ls-remote: {error}"))?;
        if !output.status.success() {
            last_error = String::from_utf8_lossy(&output.stderr).trim().to_string();
            continue;
        }
        let revision = String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.split_whitespace().next())
            .unwrap_or_default()
            .to_string();
        if !revision.is_empty() {
            return Ok(revision);
        }
    }

    Err(format!(
        "cannot resolve {} from {remote}: {}",
        reference.unwrap_or("default branch"),
        if last_error.is_empty() {
            "no matching ref"
        } else {
            &last_error
        }
    ))
}

fn resolve_candidate_revision(repository: &Path, source: &ModuleSource) -> Result<String, String> {
    let ModuleSource::Git { url, reference } = source else {
        return Err("candidate revision requested for a non-Git module".into());
    };
    resolve_remote_revision(url, reference.as_deref()).or_else(|error| {
        // A repository created locally may not have a remote, while its lock
        // still records the checkout path. In that case rev-parse is read-only
        // and remains a safe fallback; never fetch into the live checkout.
        if url == &repository.display().to_string() && !has_origin(repository) {
            resolve_revision(repository, reference.as_deref())
        } else {
            Err(error)
        }
    })
}

/// Build the update plan without staging or committing anything.
#[cfg(test)]
pub fn plan_update(
    modules_dir: &Path,
    lock: &MeshLock,
    only: Option<&str>,
    policy: EditPolicy,
    installed: &BTreeMap<String, ModuleManifest>,
    approvals: &BTreeMap<String, Vec<String>>,
) -> Result<UpdatePlan, String> {
    let mut plan = UpdatePlan::default();

    for (module_id, locked) in &lock.modules {
        if only.is_some_and(|requested| requested != module_id) {
            continue;
        }
        let installed_at =
            module_install_path(modules_dir, module_id).map_err(|error| error.to_string())?;
        if !installed_at.exists() {
            continue;
        }
        let edited = has_local_edits(&installed_at, locked).map_err(|error| error.to_string())?;
        if edited && policy == EditPolicy::Refuse {
            plan.edited.push(module_id.clone());
            continue;
        }
        if edited && policy == EditPolicy::Keep {
            continue;
        }
        let ModuleSource::Git { reference, .. } = &locked.source else {
            // This revision-only test helper has no staging transaction.
            continue;
        };
        if edited && policy == EditPolicy::Replace {
            plan.replaced.insert(module_id.clone());
        }
        let revision = resolve_revision(&installed_at, reference.as_deref())?;
        let candidate_manifest = manifest_at_revision(&installed_at, &revision)?;
        plan.candidates.push(CandidateModule {
            module_id: module_id.clone(),
            locked: locked.clone(),
            candidate_version: candidate_manifest.version.clone(),
            candidate_revision: Some(revision),
            candidate_manifest,
            registry: None,
        });
    }

    classify_contract_changes(&mut plan, installed);
    classify_capability_changes(&mut plan, approvals, &CapabilityCatalog::builtin())?;
    Ok(plan)
}

/// Materialize and validate the complete update graph before any live module
/// tree is checked out or replaced.
pub fn plan_update_from_staged_graph(
    root_path: &Path,
    modules_dir: &Path,
    lock: &MeshLock,
    only: Option<&str>,
    policy: EditPolicy,
    installed: &BTreeMap<String, ModuleManifest>,
    approvals: &BTreeMap<String, Vec<String>>,
    transaction: &mut PackageTransaction,
) -> Result<UpdatePlan, String> {
    let installed_graph = load_authoring_snapshot(root_path)
        .map_err(|error| format!("installed graph validation failed: {error}"))?;
    let root = RootModuleGraphManifest::from_path(root_path)
        .map_err(|error| format!("failed to read root graph for update planning: {error}"))?;
    if let Some(id) = only {
        installed_graph
            .check_writable_package(id)
            .map_err(|e| e.to_string())?;
        if !lock.modules.contains_key(id) && !lock.bundles.contains_key(id) {
            return Err(format!(
                "{id} has no managed module or bundle entry in mesh.lock"
            ));
        }
    }
    let mut plan = collect_update_candidates(
        &root,
        modules_dir,
        lock,
        only,
        policy,
        installed,
        transaction,
    )?;
    stage_bundle_updates(
        &root,
        modules_dir,
        lock,
        only,
        policy,
        transaction,
        &mut plan,
    )?;
    let trust_policy = root.trust_policy.clone();
    for id in plan.additions.keys() {
        installed_graph
            .check_writable_package(id)
            .map_err(|e| e.to_string())?;
    }
    let candidate_root = stage_candidate_graph(
        root_path,
        root,
        modules_dir,
        &installed_graph,
        lock,
        &mut plan,
        transaction,
    )?;
    let candidate_graph = load_authoring_snapshot(&candidate_root)
        .map_err(|error| format!("candidate graph validation failed: {error}"))?;
    for (name, locked) in lock
        .bundles
        .iter()
        .chain(installed_graph.read_only_bundles())
    {
        plan.bundles
            .get(name)
            .unwrap_or(locked)
            .check_requirements(name, |id| {
                candidate_graph
                    .module(id)
                    .map(|node| node.manifest.version.as_str())
            })
            .map_err(|error| error.to_string())?;
    }
    let candidate_lock = plan
        .reviewed_lock
        .as_mut()
        .ok_or("missing staged update lock")?;
    candidate_lock.refresh_metadata(candidate_graph.modules().into_iter().map(|m| &*m.manifest));
    plan.graph_diff = Some(installed_graph.diff(&candidate_graph));

    for id in plan.additions.keys() {
        let module = candidate_graph
            .module(id)
            .ok_or_else(|| format!("new dependency {id} is missing from the staged graph"))?;
        review_install(
            &trust_policy,
            &plan.staged_paths[id],
            &module.manifest,
            true,
            candidate_graph.capability_catalog(),
            InstallApproval::default(),
        ).map_err(|error| format!("cannot add dependency {id}: {error}. Review it separately with mesh-shell install {id}"))?;
    }
    for candidate in &mut plan.candidates {
        let module = candidate_graph
            .module(&candidate.module_id)
            .ok_or_else(|| {
                format!(
                    "candidate module {} is not present in the staged graph",
                    candidate.module_id
                )
            })?;
        candidate.candidate_version = module.manifest.version.clone();
        candidate.candidate_manifest = (*module.manifest).clone();
        if let Some(path) = plan.staged_paths.get(&candidate.module_id) {
            let signature = load_module_signature(path).map_err(|error| error.to_string())?;
            if !candidate.locked.source.is_remote()
                && candidate.locked.signature.is_some()
                && signature.is_none()
            {
                return Err(format!(
                    "local module {} no longer carries its publisher signature",
                    candidate.module_id
                ));
            }
            let digest = module_tree_digest(path).map_err(|error| error.to_string())?;
            trust_policy.validate_candidate(
                &candidate.module_id,
                &candidate.candidate_version,
                &digest,
                if signature.is_some() {
                    TrustTier::Verified
                } else {
                    TrustTier::for_source(candidate.locked.source.is_remote())
                },
                signature.as_ref(),
            )?;
        }
    }

    classify_contract_changes(&mut plan, installed);
    classify_capability_changes(&mut plan, approvals, candidate_graph.capability_catalog())?;
    resolve_candidate_capabilities(&mut plan, &candidate_graph, approvals)?;
    // Trust-policy and other graph diagnostics can change even when every
    // locked revision is unchanged, so candidate graph review is never gated
    // on a source update.
    classify_candidate_graph(&mut plan, &candidate_graph);
    Ok(plan)
}

fn collect_update_candidates(
    root: &RootModuleGraphManifest,
    modules_dir: &Path,
    lock: &MeshLock,
    only: Option<&str>,
    policy: EditPolicy,
    installed: &BTreeMap<String, ModuleManifest>,
    transaction: &PackageTransaction,
) -> Result<UpdatePlan, String> {
    let mut plan = UpdatePlan::default();
    let mut registries = BTreeMap::new();

    for (module_id, locked) in &lock.modules {
        if lock.bundle_for(module_id).is_some() {
            continue;
        }
        if only.is_some_and(|requested| requested != module_id) {
            continue;
        }
        let installed_at = root
            .installed_module_path(modules_dir, module_id)
            .map_err(|error| error.to_string())?;
        let edited = tree_changed(&installed_at, locked)
            .map_err(|error| format!("cannot inspect installed {module_id}: {error}"))?;
        if edited {
            match policy {
                EditPolicy::Refuse => {
                    plan.edited.push(module_id.clone());
                    continue;
                }
                EditPolicy::Keep => {
                    plan.kept.insert(module_id.clone());
                    continue;
                }
                EditPolicy::Replace => {}
            }
        }
        let registry = match &locked.source {
            ModuleSource::Path { path } => {
                let staged = transaction
                    .stage_local_update(Path::new(path), std::slice::from_ref(&installed_at))
                    .map_err(|error| format!("cannot update {module_id}: {error}"))?;
                let source = staged
                    .first()
                    .filter(|source| source.bundle().is_none())
                    .ok_or_else(|| {
                        format!(
                            "{module_id} is now distributed as a bundle, review it with install"
                        )
                    })?;
                let manifest = ModuleManifest::from_path(&source.path().join("module.json"))
                    .map_err(|error| format!("cannot update {module_id}: {error}"))?;
                if manifest.name != *module_id {
                    return Err(format!(
                        "local source for {module_id} now declares {}. Review a new install before replacing it",
                        manifest.name
                    ));
                }
                if edited || tree_changed(source.path(), locked)? {
                    if edited {
                        plan.replaced.insert(module_id.clone());
                    }
                    plan.prepare_tree(manifest, locked, source, None);
                }
                continue;
            }
            ModuleSource::Git { .. } => None,
            ModuleSource::Registry { registry, .. } => {
                if !registries.contains_key(registry) {
                    registries.insert(registry.clone(), crate::registry::load_from(registry)?);
                }
                let index = &registries[registry].index;
                // A module that left the registry stays at its locked version.
                let Some(package) = index.packages.get(module_id) else {
                    eprintln!(
                        "{module_id} is no longer in the registry; keeping {}",
                        locked.version
                    );
                    continue;
                };
                // `latest` leaves prereleases out, so it can be older than an
                // installed one.
                let latest = if parse_contract_version(&package.latest)
                    < parse_contract_version(&locked.version)
                {
                    &locked.version
                } else {
                    &package.latest
                };
                Some(
                    index
                        .step(registry, module_id, latest)
                        .map_err(|error| error.to_string())?,
                )
            }
        };
        if edited {
            plan.replaced.insert(module_id.clone());
        }
        let revision = match &registry {
            Some(step) => step.revision.clone(),
            None => resolve_candidate_revision(&installed_at, &locked.source)?,
        };
        plan.candidates.push(CandidateModule {
            module_id: module_id.clone(),
            locked: locked.clone(),
            // A registry names the version; a Git source's is read once staged.
            candidate_version: registry
                .as_ref()
                .map(|step| step.version.clone())
                .unwrap_or_default(),
            candidate_revision: Some(revision),
            candidate_manifest: ModuleManifest::from_path(&installed_at.join("module.json"))
                .map_err(|error| error.to_string())?,
            registry,
        });
    }
    let mut versions = installed.clone();
    for candidate in &plan.candidates {
        if matches!(candidate.locked.source, ModuleSource::Path { .. }) {
            versions.insert(
                candidate.module_id.clone(),
                candidate.candidate_manifest.clone(),
            );
        }
    }
    let mut pins = BTreeMap::<String, BTreeMap<String, String>>::new();
    for step in plan
        .changed()
        .filter_map(|candidate| candidate.registry.as_ref())
    {
        let ModuleSource::Registry { registry, .. } = &step.source else {
            continue;
        };
        pins.entry(registry.clone())
            .or_default()
            .insert(step.module_id.clone(), step.version.clone());
        if let Some(manifest) = versions.get_mut(&step.module_id) {
            manifest.version.clone_from(&step.version);
        }
    }
    let manifests = versions.into_values().collect::<Vec<_>>();
    for (location, requests) in pins {
        let additions = registries[&location]
            .index
            .plan_update_dependencies(&location, &requests, &manifests)
            .map_err(|error| error.to_string())?;
        for step in additions {
            if lock.modules.contains_key(&step.module_id)
                || plan.additions.contains_key(&step.module_id)
            {
                return Err(format!(
                    "cannot resolve a unique source for {}; install it separately",
                    step.module_id
                ));
            }
            plan.additions.insert(step.module_id.clone(), step);
        }
    }
    Ok(plan)
}

fn tree_changed(path: &Path, locked: &LockedModule) -> Result<bool, String> {
    Ok(
        has_local_edits(path, locked).map_err(|error| error.to_string())?
            || load_module_signature(path).map_err(|error| error.to_string())? != locked.signature,
    )
}

fn stage_bundle_updates(
    root: &RootModuleGraphManifest,
    modules_dir: &Path,
    lock: &MeshLock,
    only: Option<&str>,
    policy: EditPolicy,
    transaction: &PackageTransaction,
    plan: &mut UpdatePlan,
) -> Result<(), String> {
    for (name, bundle) in &lock.bundles {
        if only.is_some_and(|id| id != name && !bundle.members.contains_key(id)) {
            continue;
        }
        let mut edited = Vec::new();
        let mut destinations = Vec::new();
        for id in bundle.members.keys() {
            let path = root
                .installed_module_path(modules_dir, id)
                .map_err(|e| e.to_string())?;
            if tree_changed(&path, &lock.modules[id])? {
                edited.push(id.clone());
            }
            destinations.push(path);
        }
        if !edited.is_empty() {
            match policy {
                EditPolicy::Keep => {
                    plan.kept.insert(name.clone());
                    continue;
                }
                EditPolicy::Refuse => {
                    plan.edited.extend(edited);
                    continue;
                }
                EditPolicy::Replace => plan.replaced.extend(edited.iter().cloned()),
            }
        }
        let entry = &lock.modules[bundle.members.keys().next().ok_or("empty bundle")?];
        let mut registry_step = None;
        let staged = match &entry.source {
            ModuleSource::Git { url, reference } => {
                let revision = resolve_remote_revision(url, reference.as_deref())?;
                if entry.revision.as_ref() == Some(&revision) && edited.is_empty() {
                    continue;
                }
                transaction.stage_package_source(&format!("{url}#{revision}"))
            }
            ModuleSource::Path { path } => {
                transaction.stage_local_update(Path::new(path), &destinations)
            }
            ModuleSource::Registry { registry, .. } => {
                let index = crate::registry::load_from(registry)?.index;
                let Some(package) = index.packages.get(name) else {
                    continue;
                };
                let latest = if parse_contract_version(&package.latest)
                    < parse_contract_version(&bundle.version)
                {
                    &bundle.version
                } else {
                    &package.latest
                };
                let step = index
                    .step(registry, name, latest)
                    .map_err(|e| e.to_string())?;
                if entry.revision.as_ref() == Some(&step.revision) && edited.is_empty() {
                    continue;
                }
                let staged = transaction.stage_registry_modules(std::slice::from_ref(&step));
                registry_step = Some(step);
                staged
            }
        }
        .map_err(|error| error.to_string())?;
        let source = staged.first().ok_or("empty staged bundle")?;
        let candidate = source
            .bundle()
            .ok_or_else(|| format!("{name} is no longer a bundle"))?;
        candidate
            .locked
            .check_trust(name, &root.trust_policy, entry.source.is_remote())
            .map_err(|e| e.to_string())?;
        if bundle.signature.is_some() && candidate.locked.signature.is_none() {
            return Err(format!(
                "bundle {name} no longer carries its publisher signature"
            ));
        }
        if candidate.name != *name
            || candidate.locked.shell != bundle.shell
            || !candidate.locked.members.keys().eq(bundle.members.keys())
        {
            return Err(format!(
                "bundle {name} changed its identity, membership or shell. Review a new install before replacing it"
            ));
        }
        if candidate.locked == *bundle
            && entry.revision.as_deref() == source.revision()
            && edited.is_empty()
        {
            continue;
        }
        plan.bundles.insert(name.clone(), candidate.locked.clone());
        for source in &staged {
            let manifest = ModuleManifest::from_path(&source.path().join("module.json"))
                .map_err(|e| e.to_string())?;
            let locked = &lock.modules[&manifest.name];
            plan.prepare_tree(manifest, locked, source, registry_step.clone());
        }
    }
    Ok(())
}

fn stage_candidate_graph(
    root_path: &Path,
    current_root: RootModuleGraphManifest,
    modules_dir: &Path,
    installed: &InstalledModuleGraph,
    lock: &MeshLock,
    plan: &mut UpdatePlan,
    transaction: &PackageTransaction,
) -> Result<PathBuf, String> {
    let candidate_root_dir = transaction.staging_dir().join("candidate-graph");
    let candidate_modules_dir = candidate_root_dir.join("modules");
    fs::create_dir_all(&candidate_modules_dir)
        .map_err(|error| format!("failed to create candidate graph directory: {error}"))?;

    let candidate_by_id = plan
        .candidates
        .iter()
        .map(|candidate| {
            (
                candidate.module_id.clone(),
                (
                    candidate.locked.source.clone(),
                    candidate.candidate_revision.clone(),
                    candidate.is_unchanged(),
                    candidate.registry.clone(),
                ),
            )
        })
        .collect::<HashMap<_, _>>();
    let module_ids = if current_root.modules.is_empty() {
        installed
            .modules()
            .into_iter()
            .filter(|m| installed.read_only_source(&m.id).is_none())
            .map(|m| m.id.clone())
            .collect::<Vec<_>>()
    } else {
        current_root.modules.keys().cloned().collect::<Vec<_>>()
    };

    for module_id in module_ids {
        // Keep custom discovery paths stable across the review. The graph
        // retains the editable path even when executing an immutable object.
        let locate = |directory: &Path| match installed.module(&module_id) {
            Some(module) => mesh_core_module::package::contained_path(
                directory,
                &module.path,
                "writable module",
            ),
            None => current_root.installed_module_path(directory, &module_id),
        };
        let live = locate(modules_dir).map_err(|error| error.to_string())?;
        if !live.exists() {
            return Err(format!(
                "candidate graph references missing installed module {module_id}"
            ));
        }
        let destination = locate(&candidate_modules_dir).map_err(|error| error.to_string())?;
        if let Some(source) = plan.prepared_trees.get(&module_id) {
            transaction
                .copy_to_staging(source, &destination)
                .map_err(|error| error.to_string())?;
            plan.staged_paths
                .insert(module_id.clone(), destination.clone());
        } else if let Some((_, _, unchanged, Some(step))) = candidate_by_id.get(&module_id)
            && (!unchanged || plan.replaced.contains(&module_id))
        {
            let staged = transaction
                .stage_registry_modules(std::slice::from_ref(step))
                .map_err(|error| error.to_string())?;
            if staged.iter().any(|source| source.bundle().is_some()) {
                return Err(format!(
                    "{module_id} is now distributed as a bundle, review it with install"
                ));
            }
            transaction
                .copy_to_staging(staged[0].path(), &destination)
                .map_err(|error| error.to_string())?;
            plan.staged_paths
                .insert(module_id.clone(), destination.clone());
        } else if let Some((source, revision, unchanged, None)) = candidate_by_id.get(&module_id)
            && (!unchanged || plan.replaced.contains(&module_id))
        {
            let Some(revision) = revision.as_deref() else {
                return Err(format!("candidate {module_id} has no resolved revision"));
            };
            let ModuleSource::Git { url, .. } = source else {
                return Err(format!("candidate {module_id} is not a Git source"));
            };
            transaction
                .stage_git_revision(url, Some(revision), &destination)
                .map_err(|error| error.to_string())?;
            plan.staged_paths
                .insert(module_id.clone(), destination.clone());
        } else {
            // Kept edits remain in the authoring tree. Only the active
            // object can participate in another module's update review.
            let active = installed
                .module(&module_id)
                .and_then(|module| module.manifest_path.parent())
                .unwrap_or(&live);
            transaction
                .copy_to_staging(active, &destination)
                .map_err(|error| error.to_string())?;
            validate_module_tree(&destination).map_err(|error| error.to_string())?;
        }
    }

    let config_dir = root_path.parent().ok_or_else(|| {
        format!(
            "root module graph has no parent directory: {}",
            root_path.display()
        )
    })?;
    let mut candidate_root = current_root;
    if candidate_root.install_dir.is_some() {
        // Like other read-only roots, the distribution stays at its real
        // location. Flattening it into staging would report every shipped
        // module as updated and give it a different package owner.
        let base = config_dir
            .canonicalize()
            .map_err(|error| format!("cannot resolve the installed graph directory: {error}"))?;
        let depth = candidate_root_dir
            .strip_prefix(&base)
            .map_err(|_| "candidate graph must stay under its installation")?
            .components()
            .count();
        candidate_root.modules_dir =
            format!("{}{}", "../".repeat(depth), candidate_root.modules_dir);
        candidate_root.install_dir = Some("modules".into());
    } else {
        candidate_root.modules_dir = "modules".into();
    }
    let additions = plan.additions.values().cloned().collect::<Vec<_>>();
    let staged = transaction
        .stage_registry_modules(&additions)
        .map_err(|error| error.to_string())?;
    if staged.iter().any(|source| source.bundle().is_some()) {
        return Err("a new dependency is a bundle, review and install it first".into());
    }
    for (step, source) in additions.iter().zip(staged) {
        let destination = candidate_root
            .installed_module_path(&candidate_modules_dir, &step.module_id)
            .map_err(|error| error.to_string())?;
        transaction
            .copy_to_staging(source.path(), &destination)
            .map_err(|error| error.to_string())?;
        let manifest = ModuleManifest::from_path(&destination.join("module.json"))
            .map_err(|error| error.to_string())?;
        candidate_root = InstallPlan::prepare_inventory(
            candidate_root,
            &manifest,
            &destination,
            &candidate_modules_dir,
        )
        .map_err(|error| error.to_string())?;
        plan.staged_paths
            .insert(step.module_id.clone(), destination);
    }

    fs::create_dir_all(&candidate_root_dir)
        .map_err(|error| format!("failed to create candidate root directory: {error}"))?;
    let candidate_root_path = candidate_root_dir.join("module.json");
    candidate_root
        .save(&candidate_root_path)
        .map_err(|error| format!("failed to write candidate root graph: {error}"))?;

    for name in ["profiles", "active-profile"] {
        let source = config_dir.join(name);
        if !source.exists() {
            continue;
        }
        let destination = candidate_root_dir.join(name);
        transaction
            .copy_to_staging(&source, &destination)
            .map_err(|error| error.to_string())?;
    }
    // A scratch graph has no active store. Preserve the provenance of
    // unchanged objects and assess staged replacements as they will commit.
    let mut candidate_lock = lock.clone();
    for (id, path) in &plan.staged_paths {
        let manifest =
            ModuleManifest::from_path(&path.join("module.json")).map_err(|e| e.to_string())?;
        if manifest.name != *id {
            return Err(format!("candidate for {id} declares a different module ID"));
        }
        let (source, revision) = if let Some(step) = plan.additions.get(id) {
            (&step.source, Some(step.revision.as_str()))
        } else {
            let (source, revision, _, registry) = candidate_by_id
                .get(id)
                .ok_or_else(|| format!("no candidate for staged module {id}"))?;
            (
                registry.as_ref().map(|step| &step.source).unwrap_or(source),
                revision.as_deref(),
            )
        };
        let composition = lock.composition.as_ref().is_some_and(|c| c.module == *id);
        candidate_lock
            .upsert_module(&manifest, path, source, revision, &[], composition)
            .map_err(|e| e.to_string())?;
    }
    candidate_lock.bundles.extend(plan.bundles.clone());
    candidate_lock
        .save_exact(&candidate_root_dir.join("mesh.lock"))
        .map_err(|e| format!("candidate lock validation failed: {e}"))?;
    plan.reviewed_lock = Some(candidate_lock);
    Ok(candidate_root_path)
}

fn resolve_candidate_capabilities(
    plan: &mut UpdatePlan,
    graph: &InstalledModuleGraph,
    approvals: &BTreeMap<String, Vec<String>>,
) -> Result<(), String> {
    let policy = CapabilityPolicy::from_approvals(
        approvals
            .iter()
            .map(|(module_id, capabilities)| (module_id.clone(), capabilities.clone())),
    );
    for module in graph.enabled_modules() {
        match policy.resolve_in(
            graph.capability_catalog(),
            &module.id,
            &module.manifest.mesh.capabilities.required,
            &module.manifest.mesh.capabilities.optional,
        ) {
            Ok(effective) => {
                plan.capability_decisions
                    .insert(module.id.clone(), effective);
            }
            Err(mesh_core_capability::CapabilityPolicyError::MissingRequiredApproval {
                ..
            }) => {
                // The user-facing refusal is kept in capability_additions so
                // the CLI can print each newly required grant.
            }
            Err(error) => return Err(format!("candidate capability resolution failed: {error}")),
        }
    }
    Ok(())
}

fn classify_candidate_graph(plan: &mut UpdatePlan, graph: &InstalledModuleGraph) {
    let resolution = graph.resolution();
    for (dependency, requirers) in &resolution.missing {
        for requester in requirers {
            plan.graph_breaking.push(format!(
                "candidate graph: {requester} requires missing module {dependency}"
            ));
        }
    }
    for conflict in &resolution.conflicts {
        plan.graph_breaking
            .push(format!("candidate graph: {}", conflict.message()));
    }
    for (module_id, reasons) in &resolution.blocked {
        plan.graph_breaking.push(format!(
            "candidate graph: {module_id} is blocked because {}",
            reasons.iter().cloned().collect::<Vec<_>>().join("; ")
        ));
    }

    let required_interface_statuses = BTreeSet::from([
        "required_interface_unavailable",
        "required_interface_version_mismatch",
        "missing_interface_contract",
        "missing_interface_required_capability",
        "signature_invalid",
        "trust_policy_blocked",
    ]);
    for diagnostic in graph.diagnostics() {
        if required_interface_statuses.contains(diagnostic.status.as_str()) {
            plan.graph_breaking.push(format!(
                "candidate graph: {} ({})",
                diagnostic.message, diagnostic.status
            ));
        }
    }
    plan.graph_breaking.sort();
    plan.graph_breaking.dedup();
}

/// Compare each candidate's interface contracts against what is installed.
///
/// Contracts are data, so this decides breakage without executing anything.
fn classify_contract_changes(plan: &mut UpdatePlan, installed: &BTreeMap<String, ModuleManifest>) {
    let mut breaking = Vec::new();
    let mut provider_breaking = Vec::new();
    for candidate in plan.changed() {
        let Some(current) = installed.get(&candidate.module_id) else {
            continue;
        };
        for (name, locked_contract) in declared_contracts(current) {
            let Some(candidate_contract) =
                declared_contracts(&candidate.candidate_manifest).remove(&name)
            else {
                breaking.push(format!(
                    "{} no longer declares interface {name}; its consumers break",
                    candidate.module_id
                ));
                provider_breaking.push(format!(
                    "{} no longer declares interface {name}; its providers and consumers break",
                    candidate.module_id
                ));
                continue;
            };
            let consumer_diff = diff_contracts(&locked_contract, &candidate_contract);
            let provider_diff = diff_contracts(&candidate_contract, &locked_contract);
            if consumer_diff.class() == CompatibilityClass::Breaking {
                for change in consumer_diff.breaking_changes() {
                    breaking.push(format!(
                        "{} {name}: {} ({})",
                        candidate.module_id, change.detail, change.path
                    ));
                }
            }
            if provider_diff.class() == CompatibilityClass::Breaking {
                for change in provider_diff.breaking_changes() {
                    provider_breaking.push(format!(
                        "{} {name}: {} ({})",
                        candidate.module_id, change.detail, change.path
                    ));
                }
            }
        }
    }
    plan.breaking.extend(breaking);
    plan.provider_breaking.extend(provider_breaking);
}

fn declared_contracts(
    manifest: &ModuleManifest,
) -> BTreeMap<String, mesh_core_service::InterfaceContract> {
    let mut contracts = BTreeMap::new();
    let declarations = manifest
        .mesh
        .interface
        .iter()
        .chain(manifest.mesh.interfaces.iter());
    for declaration in declarations {
        let Some(value) = &declaration.contract else {
            continue;
        };
        let version = declaration.version.as_deref().unwrap_or("1.0");
        if let Ok(contract) = parse_interface_contract(&declaration.name, version, value) {
            contracts.insert(
                mesh_core_service::canonical_interface_name(&declaration.name),
                contract,
            );
        }
    }
    contracts
}

/// A candidate that asks for a required capability not present in the persisted
/// approval set must not land silently. Optional capabilities remain denied
/// unless explicitly approved, but do not block an update by themselves.
fn classify_capability_changes(
    plan: &mut UpdatePlan,
    approvals: &BTreeMap<String, Vec<String>>,
    base_catalog: &CapabilityCatalog,
) -> Result<(), String> {
    let mut additions = Vec::new();
    for candidate in plan.changed() {
        // A candidate may ship the interface whose permissions it requests.
        let catalog = mesh_core_module::package::candidate_catalog(
            base_catalog,
            &candidate.candidate_manifest,
        );
        let approved = approvals
            .get(&candidate.module_id)
            .map(|ids| ids.iter().collect::<std::collections::BTreeSet<_>>())
            .unwrap_or_default();
        let required = candidate
            .candidate_manifest
            .mesh
            .capabilities
            .required
            .iter()
            .collect::<std::collections::BTreeSet<_>>();
        for capability_id in candidate
            .candidate_manifest
            .mesh
            .capabilities
            .required
            .iter()
            .chain(
                candidate
                    .candidate_manifest
                    .mesh
                    .capabilities
                    .optional
                    .iter(),
            )
        {
            let level = catalog
                .validate(capability_id)
                .map_err(|error| error.to_string())?;
            if required.contains(capability_id) && !approved.contains(capability_id) {
                let capability = Capability::new(capability_id.clone());
                additions.push((candidate.module_id.clone(), capability, level));
            }
        }
    }
    plan.capability_additions.extend(additions);
    Ok(())
}

/// Install the reviewed candidate trees and refresh the lock.
///
/// Source lands first, then the lock, then the caller asks the running shell to
/// switch. A lock write failure fails the transaction: the lock is the rollback
/// record.
pub fn commit_update(
    root_path: &Path,
    root: &RootModuleGraphManifest,
    modules_dir: &Path,
    lock: &mut MeshLock,
    plan: &UpdatePlan,
    transaction: &mut PackageTransaction,
) -> Result<Vec<String>, String> {
    if plan.is_refused() {
        return Err("cannot commit a refused update".into());
    }
    let mut reviewed = plan
        .reviewed_lock
        .clone()
        .ok_or("update has no reviewed lock")?;
    if reviewed.generation != lock.generation {
        return Err("the installed generation changed during review".into());
    }
    // A fetch can take minutes. The package lock serializes package writers,
    // but an editor can still save during planning.
    for candidate in plan.changed() {
        let id = &candidate.module_id;
        let installed = root
            .installed_module_path(modules_dir, id)
            .map_err(|error| error.to_string())?;
        if !plan.replaced.contains(id) && tree_changed(&installed, &candidate.locked)? {
            return Err(format!(
                "{id} has new local edits. Review them and retry the update"
            ));
        }
    }
    let mut updated = Vec::new();
    let mut root = root.clone();
    for (id, step) in &plan.additions {
        let installed_at = root
            .installed_module_path(modules_dir, id)
            .map_err(|error| error.to_string())?;
        if installed_at
            .try_exists()
            .map_err(|error| error.to_string())?
        {
            return Err(format!(
                "refusing to overwrite an existing tree for dependency {id}"
            ));
        }
        let staged = plan
            .staged_paths
            .get(id)
            .ok_or_else(|| format!("no staged tree for dependency {id}"))?;
        transaction
            .replace_with(&installed_at, staged)
            .map_err(|error| error.to_string())?;
        let manifest = ModuleManifest::from_path(&installed_at.join("module.json"))
            .map_err(|error| error.to_string())?;
        root = InstallPlan::prepare_inventory(root, &manifest, &installed_at, modules_dir)
            .map_err(|error| error.to_string())?;
        updated.push(format!("added {id} {}", step.version));
    }
    if !plan.additions.is_empty() {
        transaction
            .save_root(root_path, &root)
            .map_err(|error| error.to_string())?;
    }
    for candidate in plan.changed() {
        let installed_at = root
            .installed_module_path(modules_dir, &candidate.module_id)
            .map_err(|error| error.to_string())?;
        let staged = plan.staged_paths.get(&candidate.module_id).ok_or_else(|| {
            format!(
                "update plan has no staged tree for candidate {}",
                candidate.module_id
            )
        })?;
        transaction
            .replace_with(&installed_at, staged)
            .map_err(|error| error.to_string())?;
        updated.push(format!(
            "{} {} → {}",
            candidate.module_id, candidate.locked.version, candidate.candidate_version
        ));
    }

    for id in plan
        .additions
        .keys()
        .chain(plan.changed().map(|c| &c.module_id))
    {
        let path = root
            .installed_module_path(modules_dir, id)
            .map_err(|e| e.to_string())?;
        let entry = reviewed
            .modules
            .get(id)
            .ok_or_else(|| format!("missing reviewed entry for {id}"))?;
        if tree_changed(&path, entry)? {
            return Err(format!("{id} differs from its reviewed content"));
        }
    }
    transaction
        .save_lock(&mut reviewed, &root, modules_dir)
        .map_err(|error| error.to_string())?;
    *lock = reviewed;
    Ok(updated)
}

/// Restore a previous lock generation and re-materialize its revisions.
///
/// Trees are re-fetched by revision rather than archived: git is
/// content-addressed, so the revision is an exact and cheap way back.
pub fn rollback(
    root_path: &Path,
    modules_dir: &Path,
    config_dir: &Path,
    generation: Option<u64>,
    transaction: &mut PackageTransaction,
) -> Result<Vec<String>, String> {
    let lock_path = config_dir.join("mesh.lock");
    let history = config_dir.join("lock-history");
    let current = MeshLock::load_or_default(&lock_path).map_err(|error| error.to_string())?;
    let generations = MeshLock::history(&history);
    if generations.is_empty() {
        return Err("no previous lock generation to roll back to".into());
    }
    let (target_generation, path) = match generation {
        Some(requested) => generations
            .into_iter()
            .find(|(generation, _)| *generation == requested)
            .ok_or_else(|| format!("lock generation {requested} is not archived"))?,
        // After a rollback the active generation is archived as well.
        None => generations
            .into_iter()
            .find(|(generation, _)| *generation != current.generation)
            .ok_or("no previous lock generation to roll back to")?,
    };

    let mut target = MeshLock::from_path(&path).map_err(|error| error.to_string())?;
    let mut root = RootModuleGraphManifest::from_path(root_path)
        .map_err(|error| format!("failed to read root graph for rollback: {error}"))?;
    if root.install_dir.is_some() || !root.read_only_roots.is_empty() {
        let graph = load_authoring_snapshot(root_path).map_err(|e| e.to_string())?;
        for id in target.modules.keys().chain(target.bundles.keys()) {
            if root.install_dir.is_some() {
                mesh_core_module::package::check_installable_module_id(id)?;
            }
            graph
                .check_writable_package(id)
                .map_err(|e| e.to_string())?;
        }
    }
    for (name, bundle) in &target.bundles {
        let member = bundle.members.keys().next().ok_or("empty bundle")?;
        bundle
            .check_trust(
                name,
                &root.trust_policy,
                target.modules[member].source.is_remote(),
            )
            .map_err(|e| e.to_string())?;
    }
    let mut restored = Vec::new();
    for (id, locked) in &current.modules {
        let path = root
            .package_destination(config_dir, id)
            .map_err(|error| error.to_string())?;
        if path.try_exists().map_err(|error| error.to_string())?
            && (has_local_edits(&path, locked).map_err(|error| error.to_string())?
                || load_module_signature(&path).map_err(|error| error.to_string())?
                    != locked.signature)
        {
            return Err(format!("rollback refused: {id} has local edits"));
        }
    }
    for (index, (module_id, entry)) in target.modules.iter().enumerate() {
        let installed_at = root
            .package_destination(config_dir, module_id)
            .map_err(|error| error.to_string())?;
        if !current.modules.contains_key(module_id)
            && installed_at
                .try_exists()
                .map_err(|error| error.to_string())?
        {
            return Err(format!(
                "rollback refused: {module_id} is an unlocked local tree"
            ));
        }
        let destination = transaction.staging_dir().join(format!("rollback-{index}"));
        let staged = if let Some((_, bundle)) = target.bundle_for(module_id) {
            transaction.stage_locked_member(
                entry,
                &bundle.members[module_id],
                &installed_at,
                &destination,
            )
        } else {
            transaction.stage_locked_module(entry, &installed_at, &destination)
        }
        .map_err(|error| error.to_string())?;
        let signature = load_module_signature(&staged).map_err(|error| error.to_string())?;
        if signature != entry.signature {
            return Err(format!(
                "rollback refused: {module_id} signature differs from its lock"
            ));
        }
        root.trust_policy.validate_candidate(
            module_id,
            &entry.version,
            &entry.digest,
            entry.trust,
            signature.as_ref(),
        )?;
        transaction
            .replace_with(&installed_at, &staged)
            .map_err(|error| error.to_string())?;
        restored.push(format!("{module_id} → {}", entry.version));
    }
    for module_id in current.modules.keys() {
        if target.modules.contains_key(module_id) {
            continue;
        }
        let installed_at = root
            .package_destination(config_dir, module_id)
            .map_err(|error| error.to_string())?;
        if installed_at.exists() {
            transaction
                .remove(&installed_at)
                .map_err(|error| error.to_string())?;
            restored.push(format!("removed {module_id}"));
        }
    }

    // The lock is not the only durable description of the installed graph.
    // Reconcile the explicit root inventory and every profile before the
    // target lock is published, so a rollback cannot leave references to
    // modules that it just removed.
    let explicit_inventory = !root.modules.is_empty();
    let target_ids = target.modules.keys().cloned().collect::<BTreeSet<_>>();
    for module_id in current.modules.keys() {
        if !target_ids.contains(module_id) {
            root.remove_module_references(module_id);
        }
    }
    if explicit_inventory {
        for module_id in &target_ids {
            let installed = root
                .installed_module_path(modules_dir, module_id)
                .map_err(|error| error.to_string())?;
            let manifest =
                ModuleManifest::from_path(&installed.join("module.json")).map_err(|error| {
                    format!("failed to read rolled-back module {module_id}: {error}")
                })?;
            let enabled = root
                .modules
                .get(module_id)
                .map(|entry| entry.enabled)
                .unwrap_or(true);
            let relative = installed
                .strip_prefix(modules_dir)
                .map_err(|_| format!("rolled-back module {module_id} escaped modules directory"))?
                .to_string_lossy()
                .replace('\\', "/");
            root.modules.insert(
                module_id.clone(),
                mesh_core_module::package::InstalledModuleEntry {
                    kind: manifest.mesh.kind,
                    path: relative,
                    enabled,
                },
            );
        }
    }
    transaction
        .save_root(root_path, &root)
        .map_err(|error| error.to_string())?;

    let paths = ProfilePaths::from_root_graph(root_path).map_err(|error| error.to_string())?;
    for profile_id in paths.list().map_err(|error| error.to_string())? {
        let mut profile = paths.load(&profile_id).map_err(|error| error.to_string())?;
        let removed = current
            .modules
            .keys()
            .filter(|module_id| !target_ids.contains(*module_id))
            .filter(|module_id| profile.references_module(module_id))
            .cloned()
            .collect::<Vec<_>>();
        // The target generation was resolved for a specific composition
        // version; a profile instantiating that composition returns to it
        // rather than keeping the newer generation's pin.
        let composition_pin = target.composition.as_ref().and_then(|composition| {
            let from = profile.from.as_ref()?;
            (from.module == composition.module
                && from.version.as_deref() != Some(composition.version.as_str()))
            .then(|| composition.version.clone())
        });
        if removed.is_empty() && composition_pin.is_none() {
            continue;
        }
        let expected_revision = profile.revision;
        for module_id in removed {
            profile.remove_module_references(&module_id);
        }
        if let (Some(version), Some(from)) = (composition_pin, profile.from.as_mut()) {
            restored.push(format!(
                "profile {profile_id} composition {} → {version}",
                from.module
            ));
            from.version = Some(version);
        }
        transaction
            .save_profile_if_revision(&paths, &profile_id, &profile, expected_revision)
            .map_err(|error| error.to_string())?;
    }

    // A migrated or hand-authored historical lock may not carry the v3
    // dependency metadata. Rebuild it from the exact trees just restored
    // before publishing the selected generation so rollback cannot make a
    // required module appear directly removable.
    let manifests = target
        .modules
        .keys()
        .map(|module_id| {
            let installed = root
                .installed_module_path(modules_dir, module_id)
                .map_err(|error| error.to_string())?;
            ModuleManifest::from_path(&installed.join("module.json"))
                .map_err(|error| format!("failed to read rolled-back module {module_id}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    target.refresh_metadata(manifests.iter());

    transaction
        .save_exact_lock(&target, &root, modules_dir)
        .map_err(|error| error.to_string())?;
    if !target.bundles.is_empty() || root.install_dir.is_some() || !root.read_only_roots.is_empty()
    {
        let graph = load_authoring_snapshot(root_path)
            .map_err(|e| format!("restored graph validation failed: {e}"))?;
        for (name, bundle) in target.bundles.iter().chain(graph.read_only_bundles()) {
            bundle
                .check_requirements(name, |id| {
                    graph.module(id).map(|m| m.manifest.version.as_str())
                })
                .map_err(|e| e.to_string())?;
        }
    }
    restored.push(format!("lock restored to generation {target_generation}"));
    Ok(restored)
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerificationOutcome {
    Verified,
    Edited,
    Error(String),
}

/// Recompute every digest, retaining failures for individual modules.
pub fn verify(
    root: &RootModuleGraphManifest,
    modules_dir: &Path,
    lock: &MeshLock,
) -> Vec<(String, VerificationOutcome)> {
    lock.modules
        .iter()
        .map(|(module_id, entry)| {
            let outcome = root
                .installed_module_path(modules_dir, module_id)
                .and_then(|installed_at| has_local_edits(&installed_at, entry))
                .map(|edited| {
                    if edited {
                        VerificationOutcome::Edited
                    } else {
                        VerificationOutcome::Verified
                    }
                })
                .unwrap_or_else(|error| VerificationOutcome::Error(error.to_string()));
            (module_id.clone(), outcome)
        })
        .collect()
}

/// Validate the signed provenance recorded for every locked module against the
/// root graph's trust anchors and minimum tier.
pub fn verify_provenance(
    root: &RootModuleGraphManifest,
    lock: &MeshLock,
) -> Vec<(String, Option<String>)> {
    let rejected_members = lock.bundle_trust_failures(&root.trust_policy);
    lock.modules
        .iter()
        .map(|(module_id, entry)| {
            let error = root
                .trust_policy
                .validate_candidate(
                    module_id,
                    &entry.version,
                    &entry.digest,
                    entry.trust,
                    entry.signature.as_ref(),
                )
                .err()
                .or_else(|| rejected_members.get(module_id).cloned());
            (module_id.clone(), error)
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mesh_core_module::package::{
        LockedModule, MeshLock, ModuleSource, PackageOperation, PackageOwner,
    };
    use std::collections::BTreeSet;

    #[test]
    fn lock_verification_reports_every_digest_failure() {
        let root = std::env::temp_dir().join(format!(
            "mesh-verify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut lock = MeshLock::new();
        for name in ["valid", "edited", "missing", "invalid", "unreadable"] {
            let path = root.join("me").join(name);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("main.luau"), "return {}\n").unwrap();
            lock.modules.insert(
                format!("@me/{name}"),
                LockedModule {
                    version: "1.0.0".into(),
                    source: ModuleSource::Path {
                        path: "local".into(),
                    },
                    revision: None,
                    digest: module_tree_digest(&path).unwrap(),
                    trust: Default::default(),
                    signature: None,
                    dependencies: BTreeMap::new(),
                    requested_by: BTreeSet::new(),
                },
            );
        }
        fs::write(root.join("me/edited/main.luau"), "changed").unwrap();
        fs::remove_dir_all(root.join("me/missing")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("main.luau", root.join("me/invalid/link")).unwrap();
        #[cfg(not(unix))]
        fs::remove_dir_all(root.join("me/invalid")).unwrap();
        #[cfg(unix)]
        let unreadable_denied = {
            use std::os::unix::fs::PermissionsExt;
            let file = root.join("me/unreadable/main.luau");
            fs::set_permissions(&file, fs::Permissions::from_mode(0)).unwrap();
            fs::read(&file).is_err()
        };
        let inventory =
            RootModuleGraphManifest::from_json_str(r#"{"mesh":{"schemaVersion":1}}"#).unwrap();
        let results: BTreeMap<_, _> = verify(&inventory, &root, &lock).into_iter().collect();
        assert_eq!(results.len(), 5);
        assert_eq!(results["@me/valid"], VerificationOutcome::Verified);
        assert_eq!(results["@me/edited"], VerificationOutcome::Edited);
        assert!(matches!(
            results["@me/missing"],
            VerificationOutcome::Error(_)
        ));
        assert!(matches!(
            results["@me/invalid"],
            VerificationOutcome::Error(_)
        ));
        #[cfg(unix)]
        if unreadable_denied {
            assert!(matches!(
                results["@me/unreadable"],
                VerificationOutcome::Error(_)
            ));
        }
        lock.modules
            .retain(|id, _| id == "@me/missing" || id == "@me/invalid");
        assert!(
            verify(&inventory, &root, &lock)
                .iter()
                .all(|(_, result)| matches!(result, VerificationOutcome::Error(_)))
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn manifest(
        name: &str,
        version: &str,
        capabilities: &[&str],
        contract: &str,
    ) -> ModuleManifest {
        let capabilities = capabilities
            .iter()
            .map(|capability| serde_json::to_string(capability).unwrap())
            .collect::<Vec<_>>()
            .join(",");
        ModuleManifest::from_json_str(&format!(
            r#"{{"name":"{name}","version":"{version}","mesh":{{"apiVersion":"0.1",
               "kind":"backend","entry":"main.luau",
               "uses":{{"capabilities":[{capabilities}]}},
               "implements":[{{"interface":"me.audio","version":"1.0"}}],
               "interfaces":[{{"name":"me.audio","version":"1.0","contract":{contract}}}]}}}}"#
        ))
        .unwrap()
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    /// Installed and stored modules are read-only.
    pub(crate) fn remove_test_workspace(path: &Path) {
        let metadata = fs::symlink_metadata(path).unwrap();
        let mut permissions = metadata.permissions();
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).unwrap();
        if metadata.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                remove_test_workspace(&entry.unwrap().path());
            }
            fs::remove_dir(path).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn update_options_parse_typed_targets_and_policies() {
        assert_eq!(
            UpdateOptions::parse(&args(&["@me/audio", "--dry-run", "--replace"])).unwrap(),
            UpdateOptions {
                only: Some("@me/audio".into()),
                policy: EditPolicy::Replace,
                dry_run: true,
            }
        );
        assert_eq!(
            UpdateOptions::parse(&args(&["--all", "--keep"])).unwrap(),
            UpdateOptions {
                only: None,
                policy: EditPolicy::Keep,
                dry_run: false,
            }
        );
        assert_eq!(
            UpdateOptions::parse(&[]).unwrap(),
            UpdateOptions {
                only: None,
                policy: EditPolicy::Refuse,
                dry_run: false,
            }
        );
    }

    #[test]
    fn update_options_reject_unknown_duplicate_and_conflicting_arguments() {
        for (values, expected) in [
            (&["--merge"][..], "unknown update option: --merge"),
            (
                &["--keep", "--replace"][..],
                "only one of --keep and --replace",
            ),
            (&["--all", "@me/audio"][..], "only one target"),
            (&["--dry-run", "--dry-run"][..], "duplicate --dry-run"),
            (&["not-a-module"][..], "invalid update target"),
        ] {
            let error = UpdateOptions::parse(&args(values)).unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(error.contains("usage: mesh-shell update"), "{error}");
        }
    }

    const BASE_CONTRACT: &str = r#"{
        "state": { "percent": "float" },
        "methods": { "set_volume": "(percent: float) -> Result" },
        "events": {},
        "capabilities": { "required": ["service.audio.read"] }
    }"#;

    fn candidate(module_id: &str, version: &str, manifest: ModuleManifest) -> CandidateModule {
        CandidateModule {
            module_id: module_id.into(),
            locked: LockedModule {
                version: "1.0.0".into(),
                source: ModuleSource::Git {
                    url: "https://example.invalid/x".into(),
                    reference: None,
                },
                revision: Some("old".into()),
                digest: "sha256:0".into(),
                trust: Default::default(),
                signature: None,
                dependencies: BTreeMap::new(),
                requested_by: BTreeSet::new(),
            },
            candidate_version: version.into(),
            candidate_revision: Some("new".into()),
            candidate_manifest: manifest,
            registry: None,
        }
    }

    #[test]
    fn a_consumer_compatible_change_can_break_old_providers() {
        let installed = BTreeMap::from([(
            "@me/audio".to_string(),
            manifest("@me/audio", "1.0.0", &[], BASE_CONTRACT),
        )]);
        let widened = r#"{
            "state": {
                "percent": "float",
                "muted": "boolean",
                "device": "string"
            },
            "methods": { "set_volume": "(percent: float) -> Result" },
            "events": {},
            "capabilities": { "required": ["service.audio.read"] }
        }"#;
        let mut plan = UpdatePlan {
            candidates: vec![candidate(
                "@me/audio",
                "1.1.0",
                manifest("@me/audio", "1.1.0", &[], widened),
            )],
            ..UpdatePlan::default()
        };
        classify_contract_changes(&mut plan, &installed);
        let approvals = BTreeMap::from([(
            "@me/audio".to_string(),
            vec!["service.audio.read".to_string()],
        )]);
        classify_capability_changes(&mut plan, &approvals, &CapabilityCatalog::builtin()).unwrap();
        assert!(plan.breaking.is_empty(), "{:?}", plan.breaking);
        assert!(plan.is_refused());
        assert!(
            plan.provider_breaking
                .iter()
                .any(|change| change.contains("state.device")),
            "{:?}",
            plan.provider_breaking
        );
    }

    #[test]
    fn a_removed_method_refuses_the_update_and_names_the_change() {
        let installed = BTreeMap::from([(
            "@me/audio".to_string(),
            manifest("@me/audio", "1.0.0", &[], BASE_CONTRACT),
        )]);
        let narrowed = r#"{
            "state": { "percent": "float" },
            "methods": {},
            "events": {},
            "capabilities": { "required": ["service.audio.read"] }
        }"#;
        let mut plan = UpdatePlan {
            candidates: vec![candidate(
                "@me/audio",
                "2.0.0",
                manifest("@me/audio", "2.0.0", &[], narrowed),
            )],
            ..UpdatePlan::default()
        };
        classify_contract_changes(&mut plan, &installed);
        assert!(plan.is_refused());
        assert!(
            plan.breaking
                .iter()
                .any(|entry| entry.contains("set_volume")),
            "{:?}",
            plan.breaking
        );
    }

    #[test]
    fn a_new_high_capability_requires_re_approval() {
        let mut plan = UpdatePlan {
            candidates: vec![candidate(
                "@me/audio",
                "1.1.0",
                manifest(
                    "@me/audio",
                    "1.1.0",
                    &["exec.argv:wpctl:[\"get-volume\"]", "exec.command"],
                    BASE_CONTRACT,
                ),
            )],
            ..UpdatePlan::default()
        };
        let approvals = BTreeMap::from([(
            "@me/audio".to_string(),
            vec!["exec.argv:wpctl:[\"get-volume\"]".to_string()],
        )]);
        classify_capability_changes(&mut plan, &approvals, &CapabilityCatalog::builtin()).unwrap();
        assert!(plan.is_refused());
        assert_eq!(plan.capability_additions.len(), 1);
        assert_eq!(
            plan.capability_additions[0].2,
            mesh_core_capability::PrivilegeLevel::High
        );
    }

    #[test]
    fn an_unchanged_candidate_is_not_part_of_the_update() {
        let mut unchanged = candidate(
            "@me/audio",
            "1.0.0",
            manifest("@me/audio", "1.0.0", &[], BASE_CONTRACT),
        );
        unchanged.candidate_revision = Some("old".into());
        let plan = UpdatePlan {
            candidates: vec![unchanged],
            ..UpdatePlan::default()
        };
        assert_eq!(plan.changed().count(), 0);
    }

    pub(crate) fn git(repository: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    struct BundleFixture {
        workspace: PathBuf,
        config: PathBuf,
        source: PathBuf,
        root: PathBuf,
        modules: PathBuf,
    }

    impl BundleFixture {
        fn installed(from_git: bool) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let workspace = std::env::temp_dir()
                .join(format!("mesh-update-bundle-{}-{nonce}", std::process::id()));
            let source = workspace.join("source");
            let config = workspace.join("config");
            let modules = config.join("modules");
            let root = config.join("module.json");
            fs::create_dir_all(&modules).unwrap();
            fs::create_dir_all(&source).unwrap();
            fs::write(
                &root,
                serde_json::json!({
                    "name":"@me/config","version":"1",
                    "mesh":{"modulesDir":"modules","modules":{}}
                })
                .to_string(),
            )
            .unwrap();
            let fixture = Self {
                workspace,
                config,
                source,
                root,
                modules,
            };
            if from_git {
                git(
                    &fixture.source,
                    &["init", "--quiet", "--initial-branch=main"],
                );
                git(
                    &fixture.source,
                    &["config", "user.email", "test@example.invalid"],
                );
                git(&fixture.source, &["config", "user.name", "Test"]);
            }
            fixture.revise("1.0.0", &["theme", "tools"]);
            let mut tx = fixture.transaction(PackageOperation::Install);
            let source = format!(
                "{}{}",
                fixture.source.display(),
                if from_git { "#main" } else { "" }
            );
            tx.install_package(
                &fixture.root,
                &source,
                None,
                true,
                InstallApproval::default(),
            )
            .unwrap();
            tx.commit().unwrap();
            fixture
        }

        fn transaction(&self, operation: PackageOperation) -> PackageTransaction {
            PackageTransaction::begin(&self.config, PackageOwner::Cli, operation).unwrap()
        }

        fn lock(&self) -> MeshLock {
            MeshLock::from_path(&self.config.join("mesh.lock")).unwrap()
        }

        fn member(&self, id: &str) -> PathBuf {
            RootModuleGraphManifest::from_path(&self.root)
                .unwrap()
                .installed_module_path(&self.modules, id)
                .unwrap()
        }

        fn revise(&self, version: &str, members: &[&str]) {
            for member in members {
                let directory = self.source.join(member);
                fs::create_dir_all(&directory).unwrap();
                fs::write(
                    directory.join("module.json"),
                    serde_json::json!({
                        "name":format!("@me/studio-{member}"), "version":version,
                        "mesh":{"apiVersion":"0.1","kind":"library"}
                    })
                    .to_string(),
                )
                .unwrap();
            }
            fs::write(
                self.source.join("bundle.json"),
                serde_json::json!({
                    "schemaVersion":1, "name":"@me/studio", "version":version, "modules":members
                })
                .to_string(),
            )
            .unwrap();
            if self.source.join(".git").exists() {
                git(&self.source, &["add", "."]);
                git(&self.source, &["commit", "--quiet", "-m", version]);
            }
        }

        fn plan(
            &self,
            id: &str,
            policy: EditPolicy,
            tx: &mut PackageTransaction,
        ) -> Result<UpdatePlan, String> {
            plan_update_from_staged_graph(
                &self.root,
                &self.modules,
                &self.lock(),
                Some(id),
                policy,
                &crate::installed_manifests(&self.root),
                &BTreeMap::new(),
                tx,
            )
        }

        fn apply(&self, plan: &UpdatePlan, mut tx: PackageTransaction) {
            assert!(!plan.is_refused(), "{plan:?}");
            let changes = commit_update(
                &self.root,
                &RootModuleGraphManifest::from_path(&self.root).unwrap(),
                &self.modules,
                &mut self.lock(),
                plan,
                &mut tx,
            )
            .unwrap();
            assert_eq!(changes.len(), 2);
            tx.commit().unwrap();
        }
    }

    impl Drop for BundleFixture {
        fn drop(&mut self) {
            remove_test_workspace(&self.workspace);
        }
    }

    #[test]
    fn install_dir_stages_discovered_sources_and_checks_archived_package_ownership() {
        let f = BundleFixture::installed(false);
        let distribution = f.workspace.join("distribution");
        let panel = distribution.join("frontend/shipped");
        let local = f.modules.join("custom-folder");
        let write = |path: &Path, id: &str| {
            fs::create_dir_all(path).unwrap();
            fs::write(
                path.join("module.json"),
                serde_json::json!({
                    "name":id, "version":"1.0.0",
                    "mesh":{"apiVersion":"0.1","kind":"library"}
                })
                .to_string(),
            )
            .unwrap();
        };
        write(&panel, "@mesh/panel");
        write(&local, "@personal/notes");
        let shipped = module_tree_digest(&distribution).unwrap();
        let untracked = module_tree_digest(&local).unwrap();
        let mut root = RootModuleGraphManifest::from_path(&f.root).unwrap();
        root.modules_dir = "../distribution".into();
        root.install_dir = Some("modules".into());
        root.save(&f.root).unwrap();
        let mut tx = f.transaction(PackageOperation::Update);
        let error = f
            .plan("@mesh/panel", EditPolicy::Replace, &mut tx)
            .unwrap_err();
        assert!(error.contains("read-only distribution"), "{error}");
        tx.abort().unwrap();

        f.revise("1.1.0", &["theme", "tools"]);
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/studio", EditPolicy::Refuse, &mut tx).unwrap();
        let diff = plan.graph_diff.as_ref().unwrap();
        assert_eq!(
            diff.updated_modules,
            ["@me/studio-theme", "@me/studio-tools"]
        );
        assert!(
            !tx.staging_dir()
                .join("candidate-graph/modules/mesh/panel")
                .exists()
        );
        assert!(
            tx.staging_dir()
                .join("candidate-graph/modules/custom-folder/module.json")
                .exists()
        );
        f.apply(&plan, tx);
        assert_eq!(f.lock().bundles["@me/studio"].version, "1.1.0");
        assert!(!f.lock().modules.contains_key("@mesh/panel"));
        assert!(!f.lock().modules.contains_key("@personal/notes"));
        f.revise("1.0.0", &["theme", "tools"]);
        let mut tx = f.transaction(PackageOperation::Rollback);
        rollback(&f.root, &f.modules, &f.config, Some(1), &mut tx).unwrap();
        tx.commit().unwrap();
        assert_eq!(f.lock().bundles["@me/studio"].version, "1.0.0");
        assert_eq!(module_tree_digest(&distribution).unwrap(), shipped);
        assert_eq!(module_tree_digest(&local).unwrap(), untracked);
        let mut tx = f.transaction(PackageOperation::Uninstall);
        tx.uninstall_package(&f.root, "@me/studio", false).unwrap();
        tx.commit().unwrap();
        write(&distribution.join("new"), "@me/studio-tools");
        let mut tx = f.transaction(PackageOperation::Rollback);
        let error = rollback(&f.root, &f.modules, &f.config, Some(1), &mut tx).unwrap_err();
        assert!(error.contains("read-only distribution"), "{error}");
        tx.abort().unwrap();
        assert!(f.lock().modules.is_empty());
        assert!(!f.member("@me/studio-tools").exists());
    }

    #[test]
    fn read_only_bundles_stay_external_and_constrain_updates() {
        let f = BundleFixture::installed(false);
        let external = f.workspace.join("external");
        fs::create_dir_all(external.join("ui")).unwrap();
        fs::write(
            external.join("ui/module.json"),
            serde_json::json!({
                "name":"@me/external-panel","version":"1.0.0",
                "mesh":{"apiVersion":"0.1","kind":"library"}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            external.join("bundle.json"),
            serde_json::json!({
                "schemaVersion":1, "name":"@me/external", "version":"1.0.0", "modules":["ui"],
                "requires":{"@me/studio-tools":"^1"}
            })
            .to_string(),
        )
        .unwrap();
        let mut root = RootModuleGraphManifest::from_path(&f.root).unwrap();
        root.read_only_roots = vec![external.clone()];
        root.save(&f.root).unwrap();
        for id in ["@me/external", "@me/external-panel"] {
            let mut tx = f.transaction(PackageOperation::Update);
            let error = f.plan(id, EditPolicy::Replace, &mut tx).unwrap_err();
            assert!(error.contains("read-only root"), "{error}");
            tx.abort().unwrap();
        }
        f.revise("1.1.0", &["theme", "tools"]);
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/studio", EditPolicy::Refuse, &mut tx).unwrap();
        f.apply(&plan, tx);
        assert!(external.join("ui/module.json").exists());
        assert!(!f.lock().modules.contains_key("@me/external-panel"));
        assert!(!f.member("@me/external-panel").exists());
        f.revise("2.0.0", &["theme", "tools"]);
        let mut tx = f.transaction(PackageOperation::Update);
        let error = f
            .plan("@me/studio", EditPolicy::Replace, &mut tx)
            .unwrap_err();
        assert!(
            error.contains("@me/external needs @me/studio-tools"),
            "{error}"
        );
        tx.abort().unwrap();
        assert_eq!(f.lock().bundles["@me/studio"].version, "1.1.0");
    }

    fn install_local_panel(f: &BundleFixture) -> PathBuf {
        let source = f.workspace.join("panel#local");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("module.json"), serde_json::json!({
            "name":"@me/panel","version":"1.0.0",
            "mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","surface":{"anchor":"top"}}
        }).to_string()).unwrap();
        fs::write(source.join("main.mesh"), "<template><box/></template>").unwrap();
        fs::write(source.join("asset"), "initial").unwrap();
        let mut tx = f.transaction(PackageOperation::Install);
        tx.install_package(
            &f.root,
            source.to_str().unwrap(),
            None,
            true,
            InstallApproval::default(),
        )
        .unwrap();
        tx.commit().unwrap();
        source
    }

    #[test]
    fn path_rollback_can_reuse_an_exact_installed_copy_when_the_source_moves() {
        let f = BundleFixture::installed(false);
        let source = install_local_panel(&f);
        let target = f.lock();
        let mut tx = f.transaction(PackageOperation::Uninstall);
        tx.uninstall_package(&f.root, "@me/studio", false).unwrap();
        tx.commit().unwrap();
        fs::rename(&source, f.workspace.join("moved")).unwrap();

        let mut tx = f.transaction(PackageOperation::Rollback);
        rollback(
            &f.root,
            &f.modules,
            &f.config,
            Some(target.generation),
            &mut tx,
        )
        .unwrap();
        tx.commit().unwrap();
        let installed = f.member("@me/panel");
        assert_eq!(f.lock(), target);
        assert_eq!(
            fs::read_to_string(installed.join("asset")).unwrap(),
            "initial"
        );

        fs::write(installed.join("asset"), "unpublished").unwrap();
        let tx = f.transaction(PackageOperation::Rollback);
        let error = tx
            .stage_locked_module(
                &target.modules["@me/panel"],
                &installed,
                &tx.staging_dir().join("mismatch"),
            )
            .unwrap_err();
        assert!(error.to_string().contains("unavailable"), "{error}");
        tx.abort().unwrap();
    }

    #[test]
    fn path_updates_detect_file_changes_at_the_same_version_and_honor_edit_policy() {
        let f = BundleFixture::installed(false);
        let source = install_local_panel(&f);
        let installed = f.member("@me/panel");
        let mut initial = f.lock();
        initial.modules.get_mut("@me/panel").unwrap().source = ModuleSource::Path {
            path: "../panel#local".into(),
        };
        initial.save_exact(&f.config.join("mesh.lock")).unwrap();
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/panel", EditPolicy::Refuse, &mut tx).unwrap();
        assert_eq!(plan.changed().count(), 0);
        tx.abort().unwrap();

        let commit = |plan: &UpdatePlan, mut tx: PackageTransaction| {
            assert!(!plan.is_refused(), "{plan:?}");
            let changes = commit_update(
                &f.root,
                &RootModuleGraphManifest::from_path(&f.root).unwrap(),
                &f.modules,
                &mut f.lock(),
                plan,
                &mut tx,
            )
            .unwrap();
            assert_eq!(changes.len(), 1);
            tx.commit().unwrap();
        };
        fs::write(source.join("asset"), "reviewed").unwrap();
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/panel", EditPolicy::Refuse, &mut tx).unwrap();
        assert_eq!(plan.changed().count(), 1);
        assert!(plan.staged_paths.contains_key("@me/panel"));
        assert_eq!(
            fs::read_to_string(installed.join("asset")).unwrap(),
            "initial"
        );
        fs::write(source.join("asset"), "later").unwrap();
        commit(&plan, tx);
        assert_eq!(
            fs::read_to_string(installed.join("asset")).unwrap(),
            "reviewed"
        );
        assert_eq!(fs::read_to_string(source.join("asset")).unwrap(), "later");
        let reviewed = f.lock();
        assert_eq!(reviewed.modules["@me/panel"].version, "1.0.0");
        assert_eq!(reviewed.modules["@me/panel"].revision, None);
        assert_ne!(
            initial.modules["@me/panel"].digest,
            reviewed.modules["@me/panel"].digest
        );
        assert_eq!(
            module_tree_digest(&installed).unwrap(),
            reviewed.modules["@me/panel"].digest
        );

        fs::write(installed.join("asset"), "local edit").unwrap();
        for policy in [EditPolicy::Refuse, EditPolicy::Keep] {
            let mut tx = f.transaction(PackageOperation::Update);
            let plan = f.plan("@me/panel", policy, &mut tx).unwrap();
            assert_eq!(plan.is_refused(), policy == EditPolicy::Refuse);
            assert_eq!(plan.kept.len(), usize::from(policy == EditPolicy::Keep));
            assert_eq!(plan.changed().count(), 0);
            tx.abort().unwrap();
            assert_eq!(
                fs::read_to_string(installed.join("asset")).unwrap(),
                "local edit"
            );
            assert_eq!(f.lock(), reviewed);
        }
        for _ in 0..2 {
            fs::write(installed.join("asset"), "local edit").unwrap();
            let mut tx = f.transaction(PackageOperation::Update);
            let plan = f.plan("@me/panel", EditPolicy::Replace, &mut tx).unwrap();
            assert!(plan.replaced.contains("@me/panel"));
            commit(&plan, tx);
            assert_eq!(
                fs::read_to_string(installed.join("asset")).unwrap(),
                "later"
            );
        }
    }

    #[test]
    fn rollback_can_restore_a_removed_package_directory_without_owning_siblings() {
        let f = BundleFixture::installed(false);
        let first = f.lock();
        let mut tx = f.transaction(PackageOperation::Uninstall);
        tx.uninstall_package(&f.root, "@me/studio", true).unwrap();
        tx.commit().unwrap();
        fs::remove_dir_all(&f.modules).unwrap();
        let mut tx = f.transaction(PackageOperation::Rollback);
        rollback(
            &f.root,
            &f.modules,
            &f.config,
            Some(first.generation),
            &mut tx,
        )
        .unwrap();
        let author = f.modules.join("unrelated");
        fs::write(&author, "editor save").unwrap();
        tx.abort().unwrap();
        assert_eq!(fs::read_to_string(&author).unwrap(), "editor save");
        assert!(!f.modules.join("me").exists());
        assert!(f.lock().modules.is_empty());
        fs::remove_file(author).unwrap();
        fs::remove_dir(&f.modules).unwrap();
        let mut tx = f.transaction(PackageOperation::Rollback);
        rollback(
            &f.root,
            &f.modules,
            &f.config,
            Some(first.generation),
            &mut tx,
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(f.lock(), first);
        assert!(f.member("@me/studio-tools").join("module.json").is_file());
    }

    #[test]
    fn retained_git_members_keep_their_immutable_metadata_and_trust_during_local_updates() {
        let f = BundleFixture::installed(true);
        let source = install_local_panel(&f);
        let id = "@me/studio-tools";
        let live = f.member(id).join("module.json");
        let before = f.lock();
        let hidden_edit = serde_json::json!({
            "name":id, "version":"9.0.0",
            "mesh":{"apiVersion":"0.1","kind":"library","dependencies":{"modules":{"@me/panel":"*"}}}
        }).to_string();
        fs::write(&live, &hidden_edit).unwrap();
        let panel = source.join("module.json");
        fs::write(
            &panel,
            fs::read_to_string(&panel)
                .unwrap()
                .replace("1.0.0", "1.1.0"),
        )
        .unwrap();
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/panel", EditPolicy::Keep, &mut tx).unwrap();
        assert_eq!(
            plan.graph_diff.as_ref().unwrap().updated_modules,
            ["@me/panel"]
        );
        let root = RootModuleGraphManifest::from_path(&f.root).unwrap();
        commit_update(&f.root, &root, &f.modules, &mut f.lock(), &plan, &mut tx).unwrap();
        tx.commit().unwrap();
        assert_eq!(f.lock().modules[id], before.modules[id]);
        assert!(!f.lock().modules["@me/panel"].requested_by.contains(id));
        assert_eq!(fs::read_to_string(&live).unwrap(), hidden_edit);
        assert_eq!(
            load_authoring_snapshot(&f.root)
                .unwrap()
                .module(id)
                .unwrap()
                .manifest
                .version,
            "1.0.0"
        );
    }

    #[test]
    fn edited_staging_workspace_cannot_replace_the_reviewed_digest() {
        let f = BundleFixture::installed(false);
        let source = install_local_panel(&f);
        fs::write(source.join("asset"), "candidate").unwrap();
        let before = f.lock();
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/panel", EditPolicy::Refuse, &mut tx).unwrap();
        fs::write(
            plan.staged_paths["@me/panel"].join("asset"),
            "changed after review",
        )
        .unwrap();
        let root = RootModuleGraphManifest::from_path(&f.root).unwrap();
        let error =
            commit_update(&f.root, &root, &f.modules, &mut f.lock(), &plan, &mut tx).unwrap_err();
        assert!(error.contains("reviewed content"), "{error}");
        tx.abort().unwrap();
        assert_eq!(f.lock(), before);
        assert_eq!(
            fs::read_to_string(f.member("@me/panel").join("asset")).unwrap(),
            "initial"
        );
    }

    #[test]
    fn local_edits_saved_during_update_planning_are_preserved_before_any_publication() {
        let f = BundleFixture::installed(false);
        let source = install_local_panel(&f);
        let installed = f.member("@me/panel");
        fs::write(source.join("asset"), "candidate").unwrap();
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/panel", EditPolicy::Refuse, &mut tx).unwrap();
        assert_eq!(plan.changed().count(), 1);
        let before = f.lock();
        fs::write(installed.join("asset"), "saved during review").unwrap();
        let error = commit_update(
            &f.root,
            &RootModuleGraphManifest::from_path(&f.root).unwrap(),
            &f.modules,
            &mut f.lock(),
            &plan,
            &mut tx,
        )
        .unwrap_err();
        assert!(error.contains("new local edits"), "{error}");
        tx.abort().unwrap();
        assert_eq!(f.lock(), before);
        assert_eq!(
            fs::read_to_string(installed.join("asset")).unwrap(),
            "saved during review"
        );
    }

    #[test]
    fn standalone_path_updates_refuse_a_different_identity_package_or_missing_directory() {
        let f = BundleFixture::installed(false);
        let source = install_local_panel(&f);
        let before = f.lock();
        let reject = |message: &str| {
            let mut tx = f.transaction(PackageOperation::Update);
            let error = f
                .plan("@me/panel", EditPolicy::Replace, &mut tx)
                .unwrap_err();
            assert!(error.contains(message), "{error}");
            tx.abort().unwrap();
            assert_eq!(f.lock(), before);
            assert_eq!(
                module_tree_digest(&f.member("@me/panel")).unwrap(),
                before.modules["@me/panel"].digest
            );
        };
        let manifest = fs::read_to_string(source.join("module.json")).unwrap();
        fs::write(
            source.join("module.json"),
            manifest.replace("@me/panel", "@me/another"),
        )
        .unwrap();
        reject("now declares @me/another");
        fs::remove_file(source.join("module.json")).unwrap();
        fs::create_dir_all(source.join("widget")).unwrap();
        fs::write(source.join("widget/module.json"), manifest).unwrap();
        fs::write(
            source.join("bundle.json"),
            r#"{"schemaVersion":1,"name":"@me/panel","version":"1.0.0","modules":["widget"]}"#,
        )
        .unwrap();
        reject("now distributed as a bundle");
        fs::rename(&source, f.workspace.join("missing")).unwrap();
        reject("unavailable");
    }

    #[test]
    fn prepared_sources_with_unchanged_versions_still_require_contract_and_capability_review() {
        let locked = manifest("@me/audio", "1.0.0", &[], BASE_CONTRACT);
        let removed = r#"{"state":{"percent":"float"},"methods":{},"events":{},"capabilities":{"required":["service.audio.read"]}}"#;
        let mut changed = candidate(
            "@me/audio",
            "1.0.0",
            manifest("@me/audio", "1.0.0", &["exec.command"], removed),
        );
        changed.locked.source = ModuleSource::Path {
            path: "source".into(),
        };
        changed.locked.revision = None;
        changed.candidate_revision = None;
        let mut plan = UpdatePlan {
            prepared_trees: BTreeMap::from([("@me/audio".into(), PathBuf::from("staged"))]),
            candidates: vec![changed],
            ..Default::default()
        };
        classify_contract_changes(&mut plan, &BTreeMap::from([("@me/audio".into(), locked)]));
        classify_capability_changes(&mut plan, &BTreeMap::new(), &CapabilityCatalog::builtin())
            .unwrap();
        assert!(
            plan.breaking
                .iter()
                .any(|message| message.contains("set_volume")),
            "{plan:?}"
        );
        assert_eq!(plan.capability_additions.len(), 1);
        assert_eq!(plan.capability_additions[0].2, PrivilegeLevel::High);
    }

    #[test]
    fn a_package_change_after_rollback_preserves_the_newer_generation() {
        let f = BundleFixture::installed(false);
        let first = f.lock();
        f.revise("1.1.0", &["theme", "tools"]);
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/studio", EditPolicy::Refuse, &mut tx).unwrap();
        f.apply(&plan, tx);
        let updated = f.lock();
        let store =
            mesh_core_module::package::ModuleStore::new(f.config.join(".mesh-store")).unwrap();
        let later_snapshot = store.active_snapshot().unwrap().unwrap();

        let restore = |generation| {
            let mut tx = f.transaction(PackageOperation::Rollback);
            rollback(&f.root, &f.modules, &f.config, Some(generation), &mut tx).unwrap();
            tx.commit().unwrap();
        };
        f.revise("1.0.0", &["theme", "tools"]);
        restore(first.generation);
        assert_eq!(f.lock(), first);
        let mut tx = f.transaction(PackageOperation::Uninstall);
        tx.uninstall_package(&f.root, "@me/studio", false).unwrap();
        tx.commit().unwrap();
        let removed = f.lock();
        assert!(removed.modules.is_empty());
        assert_eq!(removed.generation, updated.generation + 1);
        assert_eq!(
            store.active_snapshot().unwrap().unwrap().generation,
            removed.generation
        );
        assert_eq!(
            store.activation_snapshot(updated.generation).unwrap(),
            later_snapshot
        );

        f.revise("1.1.0", &["theme", "tools"]);
        restore(updated.generation);
        assert_eq!(f.lock(), updated);
        assert_eq!(store.active_snapshot().unwrap().unwrap(), later_snapshot);
        assert!(
            store
                .activation_snapshot(removed.generation)
                .unwrap()
                .modules
                .is_empty()
        );
    }

    #[test]
    fn a_rollback_without_a_generation_never_picks_the_active_one() {
        let f = BundleFixture::installed(true);
        let first = f.lock();
        f.revise("1.1.0", &["theme", "tools"]);
        let mut tx = f.transaction(PackageOperation::Update);
        let plan = f.plan("@me/studio", EditPolicy::Refuse, &mut tx).unwrap();
        f.apply(&plan, tx);
        let updated = f.lock();

        for expected in [&first, &updated, &first] {
            let mut tx = f.transaction(PackageOperation::Rollback);
            rollback(&f.root, &f.modules, &f.config, None, &mut tx).unwrap();
            tx.commit().unwrap();
            assert_eq!(&f.lock(), expected);
        }
    }

    #[test]
    fn bundle_git_update_by_member_is_atomic_and_rollback_uses_the_locked_revision() {
        let fixture = BundleFixture::installed(true);
        let installed = fixture.lock();
        assert_eq!(installed.bundles["@me/studio"].members.len(), 2);
        fixture.revise("1.1.0", &["theme", "tools"]);
        let mut tx = fixture.transaction(PackageOperation::Update);
        let plan = fixture
            .plan("@me/studio-tools", EditPolicy::Refuse, &mut tx)
            .unwrap();
        assert_eq!(plan.changed().count(), 2);
        assert_eq!(plan.staged_paths.len(), 2);
        assert_eq!(fixture.lock(), installed);
        tx.abort().unwrap();
        assert_eq!(fixture.lock(), installed);

        let mut tx = fixture.transaction(PackageOperation::Update);
        let plan = fixture
            .plan("@me/studio", EditPolicy::Refuse, &mut tx)
            .unwrap();
        fixture.apply(&plan, tx);
        let updated = fixture.lock();
        assert_eq!(updated.generation, installed.generation + 1);
        assert_eq!(updated.bundles["@me/studio"].version, "1.1.0");
        for entry in updated.modules.values() {
            assert_eq!(entry.version, "1.1.0");
            assert_eq!(
                entry.revision.as_deref(),
                Some(rev_parse(&fixture.source, "HEAD").as_str())
            );
        }

        let mut tx = fixture.transaction(PackageOperation::Rollback);
        let restored = rollback(
            &fixture.root,
            &fixture.modules,
            &fixture.config,
            Some(installed.generation),
            &mut tx,
        )
        .unwrap();
        assert_eq!(
            restored,
            [
                "@me/studio-theme → 1.0.0".to_owned(),
                "@me/studio-tools → 1.0.0".to_owned(),
                format!("lock restored to generation {}", installed.generation),
            ]
        );
        tx.commit().unwrap();
        let reverted = fixture.lock();
        assert_eq!(reverted.modules, installed.modules);
        assert_eq!(reverted.bundles, installed.bundles);
        for (id, entry) in &reverted.modules {
            assert_eq!(
                module_tree_digest(&fixture.member(id)).unwrap(),
                entry.digest
            );
        }
    }

    #[test]
    fn bundle_path_updates_preserve_the_entire_edited_set_until_replace_is_explicit() {
        let fixture = BundleFixture::installed(false);
        let edited = fixture.member("@me/studio-theme").join("local.txt");
        fs::write(&edited, "an edit").unwrap();
        fixture.revise("1.1.0", &["theme", "tools"]);
        let installed = fixture.lock();
        for policy in [EditPolicy::Refuse, EditPolicy::Keep] {
            let mut tx = fixture.transaction(PackageOperation::Update);
            let plan = fixture.plan("@me/studio-tools", policy, &mut tx).unwrap();
            assert_eq!(plan.is_refused(), policy == EditPolicy::Refuse);
            assert_eq!(plan.kept.len(), usize::from(policy == EditPolicy::Keep));
            assert_eq!(plan.changed().count(), 0);
            tx.abort().unwrap();
            assert_eq!(fixture.lock(), installed);
            assert_eq!(fs::read_to_string(&edited).unwrap(), "an edit");
        }
        let mut tx = fixture.transaction(PackageOperation::Update);
        let plan = fixture
            .plan("@me/studio", EditPolicy::Replace, &mut tx)
            .unwrap();
        assert_eq!(plan.replaced, BTreeSet::from(["@me/studio-theme".into()]));
        fixture.apply(&plan, tx);
        assert!(!edited.exists());
        let updated = fixture.lock();
        assert!(updated.modules.values().all(|m| m.version == "1.1.0"));

        fixture.revise("1.2.0", &["theme", "extras"]);
        let mut tx = fixture.transaction(PackageOperation::Update);
        let message = fixture
            .plan("@me/studio", EditPolicy::Replace, &mut tx)
            .unwrap_err();
        assert!(message.contains("membership"), "{message}");
        tx.abort().unwrap();
        assert_eq!(fixture.lock(), updated);
        assert!(fixture.member("@me/studio-tools").exists());
    }

    /// A real repository with two revisions, so the update path is exercised
    /// end to end rather than only its classification helpers.
    fn fixture_repository(name: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("mesh-update-{name}-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "--quiet", "--initial-branch=main"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        git(&root, &["config", "user.name", "Test"]);

        let write_manifest = |version: &str, contract: &str| {
            std::fs::write(
                root.join("module.json"),
                format!(
                    r#"{{"name":"@me/audio","version":"{version}","mesh":{{"apiVersion":"0.1",
                       "kind":"backend","entry":"main.luau",
                       "implements":[{{"interface":"me.audio","version":"1.0"}}],
                       "interfaces":[{{"name":"me.audio","version":"1.0",
                         "contract":{contract}}}]}}}}"#
                ),
            )
            .unwrap();
        };
        write_manifest("1.0.0", BASE_CONTRACT);
        std::fs::write(root.join("main.luau"), "return {}").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "v1"]);

        let widened = r#"{
            "state": { "percent": "float", "muted": "boolean" },
            "methods": { "set_volume": "(percent: float) -> Result" },
            "events": {},
            "capabilities": { "required": ["service.audio.read"] }
        }"#;
        write_manifest("1.1.0", widened);
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "v2"]);
        root
    }

    fn external_contract_repository(name: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let workspace = std::env::temp_dir().join(format!("mesh-update-contract-{name}-{nonce}"));
        let root = workspace.join("source");
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        git(&root, &["init", "--quiet", "--initial-branch=main"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        git(&root, &["config", "user.name", "Test"]);

        let write_revision = |version: &str, contract: &str| {
            std::fs::write(
                root.join("module.json"),
                format!(
                    r#"{{"name":"@me/audio","version":"{version}","mesh":{{"apiVersion":"0.1",
                       "kind":"backend","entry":"main.luau",
                       "uses":{{"capabilities":["service.audio.read"]}},
                       "implements":[{{"interface":"me.audio","version":"1.0"}}],
                       "interfaces":[{{"name":"me.audio","version":"1.0",
                         "contract":"contracts/audio.json"}}]}}}}"#
                ),
            )
            .unwrap();
            std::fs::write(root.join("contracts/audio.json"), contract).unwrap();
            std::fs::write(root.join("main.luau"), "return {}").unwrap();
        };
        write_revision("1.0.0", BASE_CONTRACT);
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "v1"]);

        let narrowed = r#"{
            "state": { "percent": "float" },
            "methods": {},
            "events": {},
            "capabilities": { "required": ["service.audio.read"] }
        }"#;
        write_revision("2.0.0", narrowed);
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "v2"]);
        root
    }

    fn staged_graph_fixture(
        name: &str,
        relative_path: &str,
    ) -> (
        PathBuf,
        PathBuf,
        PathBuf,
        MeshLock,
        BTreeMap<String, ModuleManifest>,
    ) {
        let source = external_contract_repository(name);
        let workspace = source.parent().unwrap().to_path_buf();
        let config = workspace.join("config");
        let installed = config.join("modules").join(relative_path);
        std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
        std::fs::rename(&source, &installed).unwrap();

        let old_revision = std::process::Command::new("git")
            .arg("-C")
            .arg(&installed)
            .args(["rev-parse", "HEAD~1"])
            .output()
            .unwrap();
        let old_revision = String::from_utf8_lossy(&old_revision.stdout)
            .trim()
            .to_string();
        git(&installed, &["checkout", "--quiet", &old_revision]);

        let root_path = config.join("module.json");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            &root_path,
            serde_json::json!({"mesh": {
                "schemaVersion": 1,
                "modulesDir": "modules",
                "modules": {"@me/audio": {"kind": "backend", "path": relative_path}}
            }})
            .to_string(),
        )
        .unwrap();
        let digest = module_tree_digest(&installed).unwrap();
        let mut lock = MeshLock::new();
        lock.modules.insert(
            "@me/audio".into(),
            LockedModule {
                version: "1.0.0".into(),
                source: ModuleSource::Git {
                    url: installed.display().to_string(),
                    reference: Some("main".into()),
                },
                revision: Some(old_revision),
                digest,
                trust: Default::default(),
                signature: None,
                dependencies: BTreeMap::new(),
                requested_by: BTreeSet::new(),
            },
        );
        let installed_graph = load_authoring_snapshot(&root_path).unwrap();
        let installed_manifests = installed_graph
            .modules()
            .into_iter()
            .map(|module| (module.id.clone(), (*module.manifest).clone()))
            .collect();
        (workspace, root_path, installed, lock, installed_manifests)
    }

    fn rev_parse(repository: &Path, reference: &str) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(["rev-parse", reference])
            .output()
            .expect("git runs");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    #[test]
    fn rollback_staging_reproduces_the_locked_tree_or_fails_closed() {
        let upstream = fixture_repository("rollback-source");
        let v1 = rev_parse(&upstream, "HEAD~1");
        let config = upstream.with_file_name(format!(
            "{}-config",
            upstream.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir_all(&config).unwrap();

        // The digest of v1 as it would have been installed.
        let reference = config.join("reference");
        git(
            &config,
            &["clone", "--quiet", upstream.to_str().unwrap(), "reference"],
        );
        git(&reference, &["checkout", "--quiet", &v1]);
        let v1_digest = module_tree_digest(&reference).unwrap();

        // The installed checkout was rewritten locally and no longer
        // contains the locked revision.
        let installed = config.join("installed");
        std::fs::create_dir_all(&installed).unwrap();
        git(&installed, &["init", "--quiet", "--initial-branch=main"]);
        git(
            &installed,
            &["config", "user.email", "test@example.invalid"],
        );
        git(&installed, &["config", "user.name", "Test"]);
        std::fs::write(installed.join("module.json"), "{}").unwrap();
        git(&installed, &["add", "."]);
        git(&installed, &["commit", "--quiet", "-m", "local rewrite"]);

        let entry = |digest: &str| LockedModule {
            version: "1.0.0".into(),
            source: ModuleSource::Git {
                url: upstream.display().to_string(),
                reference: None,
            },
            revision: Some(v1.clone()),
            digest: digest.into(),
            trust: TrustTier::Local,
            signature: None,
            dependencies: Default::default(),
            requested_by: BTreeSet::new(),
        };
        let transaction =
            PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Rollback)
                .unwrap();

        let staged = transaction
            .stage_locked_module(
                &entry(&v1_digest),
                &installed,
                &transaction.staging_dir().join("restored"),
            )
            .expect("the locked URL reproduces the revision");
        assert_eq!(module_tree_digest(&staged).unwrap(), v1_digest);
        assert!(
            std::fs::read_to_string(staged.join("module.json"))
                .unwrap()
                .contains(r#""version":"1.0.0""#)
        );

        let error = transaction
            .stage_locked_module(
                &entry("sha256:0000"),
                &installed,
                &transaction.staging_dir().join("mismatch"),
            )
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("no source reproduces locked revision"),
            "{error}"
        );

        transaction.abort().unwrap();
        let _ = std::fs::remove_dir_all(&config);
        let _ = std::fs::remove_dir_all(&upstream);
    }

    #[test]
    fn staged_graph_reads_external_contracts_before_live_replacement() {
        let (workspace, root_path, installed, lock, installed_manifests) =
            staged_graph_fixture("external", "editable/audio");
        let config = root_path.parent().unwrap();
        let modules_dir = config.join("modules");
        let approvals = BTreeMap::from([(
            "@me/audio".to_string(),
            vec!["service.audio.read".to_string()],
        )]);
        let mut transaction =
            PackageTransaction::begin(config, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction
            .protect_package_state(&root_path, &modules_dir)
            .unwrap();

        let plan = plan_update_from_staged_graph(
            &root_path,
            &modules_dir,
            &lock,
            None,
            EditPolicy::Replace,
            &installed_manifests,
            &approvals,
            &mut transaction,
        )
        .unwrap();

        assert!(
            plan.breaking
                .iter()
                .any(|change| change.contains("set_volume")),
            "external contract change was not classified: {:?}",
            plan.breaking
        );
        assert!(plan.staged_paths.contains_key("@me/audio"));
        assert_eq!(
            ModuleManifest::from_path(&installed.join("module.json"))
                .unwrap()
                .version,
            "1.0.0"
        );
        assert_eq!(
            plan.capability_decisions["@me/audio"]
                .granted_ids()
                .collect::<Vec<_>>(),
            vec!["service.audio.read"]
        );
        transaction.abort().unwrap();
        std::fs::remove_dir_all(workspace).unwrap();
    }

    #[test]
    fn replace_policy_cleans_local_edits_even_when_revision_is_unchanged() {
        let (workspace, root_path, installed, mut lock, _) =
            staged_graph_fixture("replace", "editable/audio");
        let config = root_path.parent().unwrap();
        let modules_dir = config.join("modules");
        let root = RootModuleGraphManifest::from_path(&root_path).unwrap();
        let mut initial =
            PackageTransaction::begin(config, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let observe = |tx: &PackageTransaction, lock: &MeshLock| {
            tx.stage_git_revision(
                installed.to_str().unwrap(),
                lock.modules["@me/audio"].revision.as_deref(),
                &tx.staging_dir().join("checkout"),
            )
            .unwrap();
        };
        observe(&initial, &lock);
        initial.save_lock(&mut lock, &root, &modules_dir).unwrap();
        initial.commit().unwrap();
        assert_eq!(
            verify(&root, &modules_dir, &lock),
            [("@me/audio".into(), VerificationOutcome::Verified)]
        );

        git(&installed, &["checkout", "--quiet", "main"]);
        let current_revision = std::process::Command::new("git")
            .arg("-C")
            .arg(&installed)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let current_revision = String::from_utf8_lossy(&current_revision.stdout)
            .trim()
            .to_string();
        let current_manifest = ModuleManifest::from_path(&installed.join("module.json")).unwrap();
        let entry = lock.modules.get_mut("@me/audio").unwrap();
        entry.version = current_manifest.version.clone();
        entry.revision = Some(current_revision);
        entry.digest = module_tree_digest(&installed).unwrap();
        // Keep the installed contract snapshot at the same revision as the
        // lock. A reset of local edits must not also test a v1 → v2 upgrade.
        let mut current =
            PackageTransaction::begin(config, PackageOwner::Cli, PackageOperation::Update).unwrap();
        observe(&current, &lock);
        current.save_lock(&mut lock, &root, &modules_dir).unwrap();
        current.commit().unwrap();
        let installed_graph = load_authoring_snapshot(&root_path).unwrap();
        assert_eq!(
            installed_graph
                .module("@me/audio")
                .unwrap()
                .manifest
                .version,
            current_manifest.version
        );
        let installed_manifests = installed_graph
            .modules()
            .into_iter()
            .map(|module| (module.id.clone(), (*module.manifest).clone()))
            .collect::<BTreeMap<_, _>>();
        std::fs::write(installed.join("local-only.txt"), "discard me").unwrap();

        let approvals = BTreeMap::from([(
            "@me/audio".to_string(),
            vec!["service.audio.read".to_string()],
        )]);
        let mut transaction =
            PackageTransaction::begin(config, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction
            .protect_package_state(&root_path, &modules_dir)
            .unwrap();
        let plan = plan_update_from_staged_graph(
            &root_path,
            &modules_dir,
            &lock,
            None,
            EditPolicy::Replace,
            &installed_manifests,
            &approvals,
            &mut transaction,
        )
        .unwrap();

        assert_eq!(plan.replaced, BTreeSet::from(["@me/audio".to_string()]));
        assert_eq!(plan.changed().count(), 1);
        assert!(!plan.is_refused(), "{plan:?}");
        commit_update(
            &root_path,
            &root,
            &modules_dir,
            &mut lock,
            &plan,
            &mut transaction,
        )
        .unwrap();
        transaction.commit().unwrap();

        assert!(!installed.join("local-only.txt").exists());
        assert_eq!(
            ModuleManifest::from_path(&installed.join("module.json"))
                .unwrap()
                .version,
            current_manifest.version
        );
        let mut transaction =
            PackageTransaction::begin(config, PackageOwner::Cli, PackageOperation::Rollback)
                .unwrap();
        rollback(&root_path, &modules_dir, config, Some(1), &mut transaction).unwrap();
        transaction.commit().unwrap();
        let restored_root = RootModuleGraphManifest::from_path(&root_path).unwrap();
        assert_eq!(restored_root.modules["@me/audio"].path, "editable/audio");
        assert_eq!(
            ModuleManifest::from_path(&installed.join("module.json"))
                .unwrap()
                .version,
            "1.0.0"
        );
        assert!(!modules_dir.join("me/audio").exists());
        remove_test_workspace(&workspace);
    }

    #[test]
    fn revision_only_planning_reads_external_candidate_contracts() {
        let (workspace, root_path, _installed, lock, installed_manifests) =
            staged_graph_fixture("revision-only", "me/audio");
        let modules_dir = root_path.parent().unwrap().join("modules");
        let approvals = BTreeMap::from([(
            "@me/audio".to_string(),
            vec!["service.audio.read".to_string()],
        )]);

        let plan = plan_update(
            &modules_dir,
            &lock,
            None,
            EditPolicy::Replace,
            &installed_manifests,
            &approvals,
        )
        .unwrap();

        assert!(
            plan.breaking
                .iter()
                .any(|change| change.contains("set_volume")),
            "revision-only planning skipped the external candidate contract: {:?}",
            plan.breaking
        );
        std::fs::remove_dir_all(workspace).unwrap();
    }

    #[test]
    fn a_candidate_version_is_read_from_a_revision_without_checking_it_out() {
        let repository = fixture_repository("read");
        let head = resolve_revision(&repository, Some("main")).unwrap();
        let previous = {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(["rev-parse", "HEAD~1"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };

        assert_eq!(
            manifest_at_revision(&repository, &head).unwrap().version,
            "1.1.0"
        );
        // Reading the older revision must not move the working tree.
        assert_eq!(
            manifest_at_revision(&repository, &previous)
                .unwrap()
                .version,
            "1.0.0"
        );
        assert_eq!(
            ModuleManifest::from_path(&repository.join("module.json"))
                .unwrap()
                .version,
            "1.1.0"
        );

        std::fs::remove_dir_all(&repository).ok();
    }

    #[test]
    fn a_module_edited_since_install_is_refused_before_anything_is_fetched() {
        let repository = fixture_repository("edits");
        let modules_dir = repository.parent().unwrap().to_path_buf();
        let installed_name = repository
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let module_id = format!("@test/{installed_name}");
        let installed_at = modules_dir.join("test").join(&installed_name);
        std::fs::create_dir_all(installed_at.parent().unwrap()).unwrap();
        std::fs::rename(&repository, &installed_at).unwrap();
        let repository = installed_at;

        let mut lock = MeshLock::new();
        lock.modules.insert(
            module_id.clone(),
            LockedModule {
                version: "1.0.0".into(),
                source: ModuleSource::Git {
                    url: repository.display().to_string(),
                    reference: Some("main".into()),
                },
                revision: Some("irrelevant".into()),
                // A digest that cannot match: the tree reads as edited.
                digest: "sha256:0000".into(),
                trust: Default::default(),
                signature: None,
                dependencies: BTreeMap::new(),
                requested_by: BTreeSet::new(),
            },
        );

        let plan = plan_update(
            &modules_dir,
            &lock,
            None,
            EditPolicy::Refuse,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(plan.is_refused());
        assert_eq!(plan.edited, vec![module_id]);
        // --keep excludes it instead of refusing the whole update.
        let kept = plan_update(
            &modules_dir,
            &lock,
            None,
            EditPolicy::Keep,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(!kept.is_refused());
        assert_eq!(kept.changed().count(), 0);

        std::fs::remove_dir_all(&repository).ok();
    }
}

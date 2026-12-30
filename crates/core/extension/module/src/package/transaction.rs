//! Durable package transactions shared by the CLI and the running shell.
//!
//! Package operations touch several independently persisted objects: installed
//! module trees, the root graph, profiles, and the lock/history.  This module is
//! deliberately below both consumers so they cannot accidentally grow
//! different locking or recovery rules. A transaction takes advisory OS
//! package and control-plane locks, records byte-for-byte filesystem snapshots
//! in a durable journal before mutation, and restores those snapshots if the
//! operation fails or the next
//! package operation finds an unfinished journal.

use super::{
    LockedModule, MeshLock, ModuleManifest, ModuleManifestError, ModuleSource, ProfilePaths,
    RegistryStep, RootModuleGraphManifest, ShellProfile, contained_path, validate_module_tree,
};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, atomic::AtomicBool};

const JOURNAL_SCHEMA_VERSION: u32 = 2;
const JOURNAL_FILE: &str = ".mesh-package-transaction.json";
const LOCK_FILE: &str = ".mesh-package.lock";
const WORKSPACE_PREFIX: &str = ".mesh-package-transaction-";

#[cfg(test)]
thread_local! {
    static TEST_FAILURE_POINT: RefCell<Option<&'static str>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum JournalPhase {
    Prepared,
    Applying,
    Committed,
    Aborted,
}

/// The package authority that owns a transaction.
///
/// Package mutations may be requested by more than one MESH entry point, but
/// they all use the same durable transaction boundary. Recording the owner in
/// the journal makes that boundary explicit and gives recovery diagnostics a
/// stable source of provenance; it is not a second permission system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackageOwner {
    /// The command-line/package-management client.
    Cli,
    /// The running shell's `mesh.packages` service.
    Shell,
    /// A diagnostic or repair client.
    Doctor,
}

/// The package mutation represented by a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageOperation {
    Install,
    Update,
    Rollback,
    Uninstall,
}

/// A validated module source staged by the shared package engine.
///
/// Both the CLI and the running shell accept the same local-directory/Git
/// source syntax. Keeping the materialized source here makes it impossible
/// for one consumer to put a checkout in the discoverable module tree while
/// the other stages it privately.
#[derive(Debug, Clone)]
pub struct StagedModuleSource {
    path: PathBuf,
    source: ModuleSource,
    revision: Option<String>,
    bundle: Option<Arc<super::StagedBundle>>,
}

impl StagedModuleSource {
    /// The distribution record shared by all members of this checkout.
    pub fn bundle(&self) -> Option<&super::StagedBundle> {
        self.bundle.as_deref()
    }

    fn expand(mut self) -> Result<Vec<Self>, ModuleManifestError> {
        let bundle = match self.bundle.take() {
            Some(checked) => checked,
            None => {
                let Some(bundle) = super::StagedBundle::read(&self.path)? else {
                    return Ok(vec![self]);
                };
                Arc::new(bundle)
            }
        };
        let mut members = bundle.locked.members.iter().collect::<Vec<_>>();
        // The installer only activates the last entry in a dependency plan.
        members.sort_by_key(|(id, _)| Some(*id) == bundle.locked.shell.as_ref());
        members
            .into_iter()
            .map(|(_, directory)| {
                Ok(Self {
                    path: contained_path(&self.path, directory, "bundle member")?,
                    bundle: Some(bundle.clone()),
                    source: self.source.clone(),
                    revision: self.revision.clone(),
                })
            })
            .collect()
    }

    /// The private, validated candidate tree.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The source provenance to record in `mesh.lock`.
    pub fn source(&self) -> &ModuleSource {
        &self.source
    }

    /// The resolved Git revision, if this source came from a repository.
    pub fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }
}

impl PackageOperation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Rollback => "rollback",
            Self::Uninstall => "uninstall",
        }
    }
}

impl std::fmt::Display for PackageOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalTarget {
    /// Path relative to the transaction's configuration directory.
    target: String,
    /// Path relative to the transaction workspace, or absent when the target
    /// did not exist at protection time.
    backup: Option<String>,
    /// Absent ancestors below the configuration root. Abort removes only
    /// those still empty, so a sibling created meanwhile survives.
    #[serde(default)]
    missing_parents: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    schema_version: u32,
    operation: String,
    /// Optional for schema v1 journals so an interrupted pre-contract
    /// operation can still be recovered safely.
    #[serde(default)]
    owner: Option<PackageOwner>,
    workspace: String,
    phase: JournalPhase,
    targets: Vec<JournalTarget>,
}

/// One serialized package mutation.
pub struct PackageTransaction {
    config_dir: PathBuf,
    journal_path: PathBuf,
    workspace: PathBuf,
    journal: Journal,
    owner: PackageOwner,
    operation: PackageOperation,
    lock_file: File,
    control_plane_lock: super::profile::ControlPlaneLock,
    fetch_cancellation: Option<Arc<AtomicBool>>,
    revisions: super::content_store::RevisionEvidence,
    finished: bool,
}

impl std::fmt::Debug for PackageTransaction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PackageTransaction")
            .field("config_dir", &self.config_dir)
            .field("journal_path", &self.journal_path)
            .field("workspace", &self.workspace)
            .field("journal", &self.journal)
            .finish_non_exhaustive()
    }
}

impl PackageTransaction {
    /// Acquire the package lock and recover a prior interrupted operation.
    ///
    /// Package and control-plane locks are acquired in that order and held
    /// for the returned value's entire lifetime, including rollback. On
    /// Unix these are blocking `flock`s, so a second CLI invocation waits rather
    /// than racing a shell IPC request.  The journal is intentionally a fixed
    /// path: there can be at most one package transaction per configuration
    /// directory.
    pub fn begin(
        config_dir: &Path,
        owner: PackageOwner,
        operation: PackageOperation,
    ) -> Result<Self, ModuleManifestError> {
        Self::begin_with_cancellation(config_dir, owner, operation, None)
    }

    /// Like [`Self::begin`] with interruptible lock waits and Git fetches.
    /// A cancelled wait leaves the journal untouched. Callers still check
    /// for cancellation before publishing staged changes.
    pub fn begin_with_cancellation(
        config_dir: &Path,
        owner: PackageOwner,
        operation: PackageOperation,
        cancelled: Option<Arc<AtomicBool>>,
    ) -> Result<Self, ModuleManifestError> {
        let config_dir = canonical_config_dir(config_dir)?;
        fs::create_dir_all(&config_dir).map_err(|source| ModuleManifestError::Io {
            path: config_dir.clone(),
            source,
        })?;

        // Always acquire package before control-plane; profile writers never
        // acquire the package lock while holding the control-plane lock.
        let lock_file = open_package_lock(&config_dir, cancelled.as_deref())?;
        let control_plane_lock = if let Some(flag) = cancelled.as_deref() {
            wait_for_lock(flag, || {
                super::profile::ControlPlaneLock::try_acquire(&config_dir)
            })
            .map_err(|source| ModuleManifestError::Io {
                path: config_dir.join(".mesh-control-plane.lock"),
                source,
            })?
        } else {
            super::profile::acquire_control_plane_lock(&config_dir)?
        };
        if cancelled
            .as_deref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(ModuleManifestError::Validation(
                "package operation cancelled".into(),
            ));
        }

        let journal_path = config_dir.join(JOURNAL_FILE);
        recover_journal(&config_dir, &journal_path)?;

        let workspace_name = format!(
            "{WORKSPACE_PREFIX}{}-{}",
            std::process::id(),
            monotonic_nonce()
        );
        let workspace = contained_path(&config_dir, &workspace_name, "transaction workspace")
            .map_err(|error| error)?;
        let staging = workspace.join("staging");
        fs::create_dir_all(&staging).map_err(|source| ModuleManifestError::Io {
            path: staging,
            source,
        })?;

        let journal = Journal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            operation: operation.as_str().to_string(),
            owner: Some(owner),
            workspace: workspace_name,
            phase: JournalPhase::Prepared,
            targets: Vec::new(),
        };
        let transaction = Self {
            config_dir,
            journal_path,
            workspace,
            journal,
            owner,
            operation,
            lock_file,
            control_plane_lock,
            fetch_cancellation: cancelled,
            revisions: Default::default(),
            finished: false,
        };
        transaction.persist_journal()?;
        Ok(transaction)
    }

    /// Which package authority opened this transaction.
    pub fn owner(&self) -> PackageOwner {
        self.owner
    }

    /// Which package mutation this transaction is applying.
    pub fn operation(&self) -> PackageOperation {
        self.operation
    }

    /// Recover an interrupted package transaction without starting a new one.
    ///
    /// Shell startup calls this before loading the installed graph.  A missing
    /// journal is a no-op and does not create a lock file, while an existing
    /// journal is recovered under the same lock used by mutating commands.
    pub fn recover(config_dir: &Path) -> Result<(), ModuleManifestError> {
        let config_dir = canonical_config_dir(config_dir)?;
        let journal_path = config_dir.join(JOURNAL_FILE);
        match fs::symlink_metadata(&journal_path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(ModuleManifestError::Io {
                    path: journal_path,
                    source,
                });
            }
        }

        // Held until recovery returns; dropping it releases the lock.
        let _lock_file = open_package_lock(&config_dir, None)?;
        let _control_plane_lock = super::profile::acquire_control_plane_lock(&config_dir)?;
        recover_journal(&config_dir, &journal_path)
    }

    /// The directory for Git checkouts and other candidate materialization.
    /// It is never part of the live module tree.
    pub fn staging_dir(&self) -> PathBuf {
        self.workspace.join("staging")
    }

    /// Stage a single module or all members of a bundle for one review.
    pub fn stage_package_source(
        &self,
        source: &str,
    ) -> Result<Vec<StagedModuleSource>, ModuleManifestError> {
        self.stage_module_source(source)?.expand()
    }

    /// Stage a path recorded in the lock, resolving relative paths from the
    /// configuration directory. Missing paths never fall back to Git. The
    /// source must remain separate from every copy it will replace.
    pub fn stage_local_update(
        &self,
        source: &Path,
        installed: &[PathBuf],
    ) -> Result<Vec<StagedModuleSource>, ModuleManifestError> {
        let local = self.config_dir.join(source);
        super::validate_no_symlink_path(&local, "local package source")?;
        self.stage_local_source(&local, installed)?.expand()
    }

    fn local_source_path(&self, local: &Path) -> Result<PathBuf, ModuleManifestError> {
        let source = fs::canonicalize(local).map_err(|error| {
            ModuleManifestError::Validation(format!(
                "local package source {} is unavailable: {error}",
                local.display()
            ))
        })?;
        // Never recurse into the transaction while copying its own input.
        if self.workspace.starts_with(&source) || source.starts_with(&self.workspace) {
            return Err(ModuleManifestError::Validation(format!(
                "local package source {} overlaps the package workspace",
                local.display()
            )));
        }
        Ok(source)
    }

    fn stage_local_source(
        &self,
        local: &Path,
        installed: &[PathBuf],
    ) -> Result<StagedModuleSource, ModuleManifestError> {
        let source = self.local_source_path(local)?;
        for destination in installed {
            let path = fs::canonicalize(destination).map_err(|source| ModuleManifestError::Io {
                path: destination.clone(),
                source,
            })?;
            if path.starts_with(&source) || source.starts_with(&path) {
                return Err(ModuleManifestError::Validation(format!(
                    "local package source {} overlaps the installed copy {}",
                    local.display(),
                    destination.display()
                )));
            }
        }
        validate_module_tree(local)?;
        let staged = self
            .staging_dir()
            .join(format!("source-{}", monotonic_nonce()));
        self.copy_to_staging(local, &staged)?;
        validate_module_tree(&staged)?;
        Ok(StagedModuleSource {
            path: staged,
            source: ModuleSource::Path {
                path: source.display().to_string(),
            },
            revision: None,
            bundle: None,
        })
    }

    /// Materialize a local directory or Git source below the transaction
    /// workspace. The returned tree is validated before it can be installed.
    pub fn stage_module_source(
        &self,
        source: &str,
    ) -> Result<StagedModuleSource, ModuleManifestError> {
        let local = PathBuf::from(source);
        if fs::symlink_metadata(&local)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
        {
            return self.stage_local_source(&local, &[]);
        }

        let (url, reference) = parse_git_source(source)?;
        let staged = self
            .staging_dir()
            .join(format!("source-{}", monotonic_nonce()));
        let (revision, bundle) = self.checkout_git_revision(&url, reference.as_deref(), &staged)?;
        Ok(StagedModuleSource {
            path: staged,
            source: ModuleSource::Git { url, reference },
            revision: Some(revision),
            bundle,
        })
    }

    /// Fetch every step of a registry plan. Modules of one repository commit
    /// share a checkout. Each tree must be the one the index recorded.
    pub fn stage_registry_modules(
        &self,
        steps: &[RegistryStep],
    ) -> Result<Vec<StagedModuleSource>, ModuleManifestError> {
        self.stage_registry_modules_with_progress(steps, |_, _| Ok(()))
    }

    /// The callback runs before each checkout and once after all digests have
    /// matched. A callback error stops staging before any tree is published.
    pub fn stage_registry_modules_with_progress(
        &self,
        steps: &[RegistryStep],
        mut progress: impl FnMut(usize, usize) -> Result<(), ModuleManifestError>,
    ) -> Result<Vec<StagedModuleSource>, ModuleManifestError> {
        let mut checkouts = std::collections::BTreeMap::<(&str, &str), PathBuf>::new();
        let staged = steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                progress(index, steps.len())?;
                let ModuleSource::Registry {
                    registry,
                    repository,
                    path,
                } = &step.source
                else {
                    return Err(ModuleManifestError::Validation(format!(
                        "{} does not come from a registry",
                        step.module_id
                    )));
                };
                let key = (repository.as_str(), step.revision.as_str());
                let checkout = match checkouts.get(&key) {
                    Some(checkout) => checkout.clone(),
                    None => {
                        let checkout = self
                            .staging_dir()
                            .join(format!("repository-{}", monotonic_nonce()));
                        super::registry::validate_listed_repository(registry, repository)?;
                        let resolved = checkout_repository_cancellable(
                            repository,
                            Some(&step.revision),
                            &checkout,
                            self.fetch_cancellation.as_deref(),
                        )?;
                        if resolved != step.revision {
                            return Err(ModuleManifestError::Validation(format!(
                                "registry source revision for {} does not match the checked out commit", step.module_id
                            )));
                        }
                        checkouts.insert(key, checkout.clone());
                        checkout
                    }
                };
                let staged = self
                    .staging_dir()
                    .join(format!("source-{}", monotonic_nonce()));
                copy_module_from_checkout(&checkout, path, &staged)?;
                let bundle = super::StagedBundle::read(&staged)?.map(Arc::new);
                let digest = if let Some(bundle) = &bundle {
                    bundle.locked.digest.clone()
                } else {
                    super::module_tree_digest(&staged)?
                };
                if digest != step.digest {
                    return Err(ModuleManifestError::Validation(format!(
                        "{} {} does not match the registry (expected {}, got {digest})",
                        step.module_id, step.version, step.digest
                    )));
                }
                let (name, version) = if let Some(bundle) = &bundle {
                    (bundle.name.clone(), bundle.locked.version.clone())
                } else {
                    let manifest = ModuleManifest::from_path(&staged.join("module.json"))?;
                    (manifest.name, manifest.version)
                };
                if name != step.module_id || version != step.version {
                    return Err(ModuleManifestError::Validation(format!(
                        "the registry lists {} {}, but its source is {} {}",
                        step.module_id, step.version, name, version
                    )));
                }
                self.revisions.observe(
                    &step.source,
                    &step.revision,
                    &staged,
                    bundle.as_deref(),
                    Some(&digest),
                )?;
                Ok(StagedModuleSource {
                    path: staged,
                    source: step.source.clone(),
                    revision: Some(step.revision.clone()),
                    bundle,
                })
            })
            .collect::<Result<Vec<_>, ModuleManifestError>>()?;
        progress(steps.len(), steps.len())?;
        let mut expanded = Vec::new();
        for source in staged {
            expanded.extend(source.expand()?);
        }
        Ok(expanded)
    }

    fn stage_matching_copy(
        &self,
        entry: &LockedModule,
        installed_at: &Path,
        destination: &Path,
    ) -> Result<bool, ModuleManifestError> {
        if !installed_at.exists()
            || verify_locked_digest(entry, installed_at).is_err()
            || super::load_module_signature(installed_at)? != entry.signature
        {
            return Ok(false);
        }
        self.copy_to_staging(installed_at, destination)?;
        verify_locked_digest(entry, destination)?;
        Ok(true)
    }

    /// Reproduce a module in a locked bundle, checking the recorded directory
    /// and content identity even when the current install is missing.
    pub fn stage_locked_member(
        &self,
        entry: &LockedModule,
        member: &str,
        installed_at: &Path,
        destination: &Path,
    ) -> Result<PathBuf, ModuleManifestError> {
        if self.stage_matching_copy(entry, installed_at, destination)? {
            return Ok(destination.to_path_buf());
        }
        let source = match &entry.source {
            ModuleSource::Path { path } => {
                let root = self.config_dir.join(path);
                super::validate_no_symlink_path(&root, "local bundle source")?;
                let root = self.local_source_path(&root)?;
                contained_path(&root, member, "locked bundle member")?
            }
            ModuleSource::Git { url, .. } => {
                let revision = entry.revision.as_deref().ok_or_else(|| {
                    ModuleManifestError::Validation("locked bundle has no Git revision".into())
                })?;
                let checkout = self
                    .staging_dir()
                    .join(format!("bundle-{}", monotonic_nonce()));
                self.stage_git_revision(url, Some(revision), &checkout)?;
                contained_path(&checkout, member, "locked bundle member")?
            }
            ModuleSource::Registry {
                registry,
                repository,
                path,
            } => {
                let mut nested = entry.clone();
                nested.source = ModuleSource::Registry {
                    registry: registry.clone(),
                    repository: repository.clone(),
                    path: Path::new(path).join(member).display().to_string(),
                };
                return self.stage_locked_module(&nested, installed_at, destination);
            }
        };
        self.copy_to_staging(&source, destination)?;
        verify_locked_digest(entry, destination)?;
        Ok(destination.to_path_buf())
    }

    /// Stage a locked module at an exact revision or path for rollback.
    ///
    /// The staged tree must reproduce the lock's recorded digest. A Git
    /// entry is staged from the installed checkout when it still holds the
    /// locked revision (fast and offline), and from the locked URL otherwise;
    /// if neither reproduces the digest, rollback fails closed rather than
    /// restoring different content under the old lock entry.
    pub fn stage_locked_module(
        &self,
        entry: &LockedModule,
        installed_at: &Path,
        destination: &Path,
    ) -> Result<PathBuf, ModuleManifestError> {
        if let ModuleSource::Registry {
            registry,
            repository,
            path,
        } = &entry.source
        {
            let revision = entry.revision.as_deref().ok_or_else(|| {
                ModuleManifestError::Validation(format!(
                    "cannot materialize rollback entry without a revision: {}",
                    installed_at.display()
                ))
            })?;
            if self.stage_matching_copy(entry, installed_at, destination)? {
                return Ok(destination.to_path_buf());
            }
            super::registry::validate_listed_repository(registry, repository)?;
            let checkout = self
                .staging_dir()
                .join(format!("repository-{}", monotonic_nonce()));
            let resolved = checkout_repository(repository, Some(revision), &checkout)?;
            if resolved != revision {
                return Err(ModuleManifestError::Validation(
                    "locked source revision does not match the checked out commit".into(),
                ));
            }
            copy_module_from_checkout(&checkout, path, destination)?;
            verify_locked_digest(entry, destination)?;
            self.revisions.observe(
                &entry.source,
                &resolved,
                destination,
                None,
                Some(&entry.digest),
            )?;
            return Ok(destination.to_path_buf());
        }
        if let Some(revision) = &entry.revision {
            let url = match &entry.source {
                ModuleSource::Git { url, .. } => Some(url.clone()),
                ModuleSource::Path { .. } | ModuleSource::Registry { .. } => None,
            };
            let mut sources = Vec::new();
            if installed_at.exists() {
                sources.push(installed_at.display().to_string());
            }
            sources.extend(url);
            if sources.is_empty() {
                return Err(ModuleManifestError::Validation(format!(
                    "cannot materialize rollback entry without a Git source: {}",
                    installed_at.display()
                )));
            }
            let mut failures = Vec::new();
            for source in sources {
                let attempt = self
                    .stage_git_revision(&source, Some(revision), destination)
                    .and_then(|_| verify_locked_digest(entry, destination));
                match attempt {
                    Ok(()) => return Ok(destination.to_path_buf()),
                    Err(error) => {
                        failures.push(format!("{source}: {error}"));
                        remove_staged_tree(destination)?;
                    }
                }
            }
            return Err(ModuleManifestError::Validation(format!(
                "no source reproduces locked revision {revision} ({}): {}",
                entry.digest,
                failures.join("; ")
            )));
        }

        let ModuleSource::Path { path } = &entry.source else {
            return Err(ModuleManifestError::Validation(format!(
                "cannot materialize rollback entry without a revision: {}",
                installed_at.display()
            )));
        };
        if self.stage_matching_copy(entry, installed_at, destination)? {
            return Ok(destination.to_path_buf());
        }
        let source = self.config_dir.join(path);
        super::validate_no_symlink_path(&source, "local module source")?;
        let source = self.local_source_path(&source)?;
        self.copy_to_staging(&source, destination)?;
        validate_module_tree(destination)?;
        verify_locked_digest(entry, destination)?;
        Ok(destination.to_path_buf())
    }

    /// Move a fully validated staged module into the live module tree.
    pub fn place_staged_module(
        &mut self,
        source: &StagedModuleSource,
        destination: &Path,
    ) -> Result<(), ModuleManifestError> {
        validate_module_tree(&source.path)?;
        self.replace_with(destination, &source.path)
    }

    /// Copy a regular file or directory into the private staging area.
    pub fn copy_to_staging(
        &self,
        source: &Path,
        destination: &Path,
    ) -> Result<PathBuf, ModuleManifestError> {
        validate_staged_path(&self.workspace, destination)?;
        let metadata =
            fs::symlink_metadata(source).map_err(|source_error| ModuleManifestError::Io {
                path: source.to_path_buf(),
                source: source_error,
            })?;
        copy_path(source, destination, &metadata)?;
        make_directories_writable(destination)?;
        Ok(destination.to_path_buf())
    }

    /// Persist root graph state through this transaction's journal.
    pub fn save_root(
        &mut self,
        path: &Path,
        root: &RootModuleGraphManifest,
    ) -> Result<(), ModuleManifestError> {
        self.protect(path)?;
        root.save_locked(path, &self.control_plane_lock)
    }

    /// Persist a profile through this transaction's journal.
    pub fn save_profile(
        &mut self,
        paths: &ProfilePaths,
        profile_id: &str,
        profile: &ShellProfile,
    ) -> Result<(), ModuleManifestError> {
        let path = paths.profile_path(profile_id)?;
        self.protect(&path)?;
        paths.save_locked(profile_id, profile, &self.control_plane_lock)
    }

    /// Persist a profile only if no other package/profile writer changed its
    /// revision while the candidate was being prepared.
    pub fn save_profile_if_revision(
        &mut self,
        paths: &ProfilePaths,
        profile_id: &str,
        profile: &ShellProfile,
        expected_revision: u64,
    ) -> Result<ShellProfile, ModuleManifestError> {
        let path = paths.profile_path(profile_id)?;
        self.protect(&path)?;
        paths.save_if_revision_locked(
            profile_id,
            profile,
            expected_revision,
            &self.control_plane_lock,
        )
    }

    /// Persist the active profile pointer through this transaction's journal.
    pub fn set_active_profile(
        &mut self,
        paths: &ProfilePaths,
        profile_id: &str,
    ) -> Result<(), ModuleManifestError> {
        self.protect(&paths.active_profile_path())?;
        paths.set_active_locked(profile_id, &self.control_plane_lock)
    }

    /// Persist the pointer if it still matches the candidate's observed value.
    pub fn set_active_profile_if_current(
        &mut self,
        paths: &ProfilePaths,
        expected: Option<&str>,
        profile_id: &str,
    ) -> Result<bool, ModuleManifestError> {
        if paths.active_profile_id()?.as_deref() != expected {
            return Ok(false);
        }
        self.protect(&paths.active_profile_path())?;
        paths.set_active_if_current_locked(expected, profile_id, &self.control_plane_lock)
    }

    /// Archive and persist the next lock generation as part of this package
    /// transaction. The store snapshot is published before the lock bytes,
    /// and the transaction keeps the old durable state recoverable on error.
    pub fn save_lock(
        &mut self,
        lock: &mut MeshLock,
        root: &RootModuleGraphManifest,
        modules_dir: &Path,
    ) -> Result<(), ModuleManifestError> {
        let lock_path = self.config_dir.join("mesh.lock");
        self.protect(&lock_path)?;
        self.protect(&self.config_dir.join("lock-history"))?;
        self.protect(&self.config_dir.join(".mesh-store/active-generation"))?;
        MeshLock::archive(&lock_path, &self.config_dir.join("lock-history"))?;
        lock.save_with_store_locked(
            &lock_path,
            &self.config_dir.join(".mesh-store"),
            &self.control_plane_lock,
            &self.revisions,
            |module_id| root.installed_module_path(modules_dir, module_id),
        )
    }

    /// Persist a selected lock generation without advancing it, as required by
    /// rollback.
    pub fn save_exact_lock(
        &mut self,
        lock: &MeshLock,
        root: &RootModuleGraphManifest,
        modules_dir: &Path,
    ) -> Result<(), ModuleManifestError> {
        let lock_path = self.config_dir.join("mesh.lock");
        self.protect(&lock_path)?;
        self.protect(&self.config_dir.join("lock-history"))?;
        self.protect(&self.config_dir.join(".mesh-store/active-generation"))?;
        MeshLock::archive(&lock_path, &self.config_dir.join("lock-history"))?;
        lock.save_exact_with_store_locked(
            &lock_path,
            &self.config_dir.join(".mesh-store"),
            &self.control_plane_lock,
            &self.revisions,
            |module_id| root.installed_module_path(modules_dir, module_id),
        )
    }

    pub fn stage_git_revision(
        &self,
        source: &str,
        reference: Option<&str>,
        destination: &Path,
    ) -> Result<String, ModuleManifestError> {
        self.checkout_git_revision(source, reference, destination)
            .map(|(commit, _)| commit)
    }

    fn checkout_git_revision(
        &self,
        source: &str,
        reference: Option<&str>,
        destination: &Path,
    ) -> Result<(String, Option<Arc<super::StagedBundle>>), ModuleManifestError> {
        validate_staged_path(&self.workspace, destination)?;
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|source| ModuleManifestError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        if reference.is_some_and(|value| value.starts_with('-')) {
            return Err(ModuleManifestError::Validation(
                "Git reference cannot start with '-'".into(),
            ));
        }
        let run = |command: &mut Command| {
            git_output(command, destination, self.fetch_cancellation.as_deref())
        };
        let clone = run(Command::new("git")
            .args(["clone", "--quiet", "--no-hardlinks", "--", source])
            .arg(destination))?;
        if !clone.status.success() {
            return Err(ModuleManifestError::Validation(format!(
                "git clone failed: {}",
                command_error(&clone)
            )));
        }
        if let Some(reference) = reference {
            let checkout = run(Command::new("git")
                .args(["-C"])
                .arg(destination)
                .args(["checkout", "--quiet", reference]))?;
            if !checkout.status.success() {
                return Err(ModuleManifestError::Validation(format!(
                    "git checkout of {reference:?} failed: {}",
                    command_error(&checkout)
                )));
            }
        }
        let revision = run(Command::new("git")
            .args(["-C"])
            .arg(destination)
            .args(["rev-parse", "HEAD"]))?;
        if !revision.status.success() {
            return Err(ModuleManifestError::Validation(format!(
                "git rev-parse failed: {}",
                command_error(&revision)
            )));
        }
        validate_module_tree(destination)?;
        let resolved = String::from_utf8_lossy(&revision.stdout).trim().to_string();
        if reference.is_some_and(|expected| {
            matches!(expected.len(), 40 | 64)
                && expected.as_bytes().iter().all(u8::is_ascii_hexdigit)
                && !expected.eq_ignore_ascii_case(&resolved)
        }) {
            return Err(ModuleManifestError::Validation(
                "Git source revision does not match the checked out commit".into(),
            ));
        }
        let bundle = super::StagedBundle::read(destination)?.map(Arc::new);
        self.revisions.observe(
            &ModuleSource::Git {
                url: source.to_string(),
                reference: None,
            },
            &resolved,
            destination,
            bundle.as_deref(),
            None,
        )?;
        Ok((resolved, bundle))
    }

    /// Protect a file or directory before the caller mutates it.
    ///
    /// Protection is idempotent so callers can conservatively protect a whole
    /// package state set and then protect a more specific destination.
    pub fn protect(&mut self, path: &Path) -> Result<(), ModuleManifestError> {
        let relative = self.relative_target(path)?;
        if self
            .journal
            .targets
            .iter()
            .any(|target| target.target == relative)
        {
            return Ok(());
        }

        let target = self.config_dir.join(&relative);
        let metadata = match fs::symlink_metadata(&target) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(ModuleManifestError::Io {
                    path: target,
                    source,
                });
            }
        };
        let mut missing_parents = 0;
        let backup = if let Some(metadata) = metadata {
            if metadata.file_type().is_symlink() {
                return Err(ModuleManifestError::Validation(format!(
                    "transaction target {} must not be a symlink",
                    target.display()
                )));
            }
            let backup_relative = format!("backup/{}", self.journal.targets.len());
            let backup_path = self.workspace.join(&backup_relative);
            copy_path(&target, &backup_path, &metadata)?;
            sync_parent(&backup_path)?;
            Some(backup_relative)
        } else {
            for ancestor in target.ancestors().skip(1) {
                if ancestor == self.config_dir
                    || ancestor
                        .try_exists()
                        .map_err(|source| ModuleManifestError::Io {
                            path: ancestor.to_path_buf(),
                            source,
                        })?
                {
                    break;
                }
                missing_parents += 1;
            }
            None
        };

        self.journal.targets.push(JournalTarget {
            target: relative,
            backup,
            missing_parents,
        });
        self.journal.phase = JournalPhase::Applying;
        self.persist_journal()
    }

    /// Capture the entire package state for a caller making direct edits.
    /// The transaction's mutation methods protect their own targets.
    pub fn protect_package_state(
        &mut self,
        root_graph: &Path,
        modules_dir: &Path,
    ) -> Result<(), ModuleManifestError> {
        let config_dir = self.config_dir.clone();
        for path in [
            root_graph.to_path_buf(),
            modules_dir.to_path_buf(),
            config_dir.join("mesh.lock"),
            config_dir.join("lock-history"),
            config_dir.join("profiles"),
            config_dir.join("active-profile"),
            config_dir.join(".mesh-store/active-generation"),
        ] {
            self.protect(&path)?;
        }
        Ok(())
    }

    /// Replace a live path with a candidate staged under [`Self::staging_dir`].
    pub fn replace_with(
        &mut self,
        target: &Path,
        staged: &Path,
    ) -> Result<(), ModuleManifestError> {
        self.protect(target)?;
        validate_staged_path(&self.workspace, staged)?;
        maybe_inject_failure("replace.before")?;
        remove_path(target)?;
        maybe_inject_failure("replace.after_remove")?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| ModuleManifestError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        fs::rename(staged, target).map_err(|source| ModuleManifestError::Io {
            path: target.to_path_buf(),
            source,
        })?;
        sync_parent(target)?;
        maybe_inject_failure("replace.after_rename")
    }

    /// Remove a live path after recording it in the journal.
    pub fn remove(&mut self, target: &Path) -> Result<(), ModuleManifestError> {
        self.protect(target)?;
        maybe_inject_failure("remove.before")?;
        remove_path(target)?;
        maybe_inject_failure("remove.after")
    }

    /// Mark the durable state committed and remove the journal/workspace.
    pub fn commit(mut self) -> Result<(), ModuleManifestError> {
        maybe_inject_failure("commit.before")?;
        self.sync_targets()?;
        self.journal.phase = JournalPhase::Committed;
        if let Err(error) = self.persist_journal() {
            // The journal may have been replaced before its final sync or
            // failure-injection hook returned an error. Keep the in-memory
            // phase abortable so Drop restores the protected state instead
            // of treating a failed commit as an already-published success.
            self.journal.phase = JournalPhase::Applying;
            return Err(error);
        }
        self.finished = true;
        // The new state is durable, so an error here would make the caller
        // undo its half. The next transaction or start retries the cleanup.
        if let Err(error) = cleanup_workspace(&self.journal_path, &self.workspace) {
            tracing::warn!("committed package transaction left files behind: {error}");
        }
        Ok(())
    }

    /// Restore every protected target in reverse order.
    pub fn abort(mut self) -> Result<(), ModuleManifestError> {
        restore_journal(&self.config_dir, &self.journal, &self.workspace)?;
        self.journal.phase = JournalPhase::Aborted;
        self.persist_journal()?;
        self.finished = true;
        cleanup_workspace(&self.journal_path, &self.workspace)
    }

    fn relative_target(&self, path: &Path) -> Result<String, ModuleManifestError> {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|source| ModuleManifestError::Io {
                    path: PathBuf::from("."),
                    source,
                })?
                .join(path)
        };
        let relative = absolute.strip_prefix(&self.config_dir).map_err(|_| {
            ModuleManifestError::Validation(format!(
                "transaction target {} escapes {}",
                absolute.display(),
                self.config_dir.display()
            ))
        })?;
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(ModuleManifestError::Validation(format!(
                "transaction target {} is not a contained path",
                path.display()
            )));
        }
        let relative = relative.to_str().ok_or_else(|| {
            ModuleManifestError::Validation("transaction target must be valid UTF-8".into())
        })?;
        transaction_target(&self.config_dir, relative)?;
        Ok(relative.to_string())
    }

    fn persist_journal(&self) -> Result<(), ModuleManifestError> {
        let content = serde_json::to_vec_pretty(&self.journal).map_err(|source| {
            ModuleManifestError::Json {
                path: self.journal_path.clone(),
                source,
            }
        })?;
        maybe_inject_failure("journal.write.before")?;
        durable_replace(&self.journal_path, &content)?;
        sync_directory(Some(&self.workspace)).map_err(|source| ModuleManifestError::Io {
            path: self.workspace.clone(),
            source,
        })?;
        maybe_inject_failure("journal.write.after")
    }

    fn sync_targets(&self) -> Result<(), ModuleManifestError> {
        for target in &self.journal.targets {
            let path = contained_path(&self.config_dir, &target.target, "transaction target")
                .map_err(|error| error)?;
            sync_path(&path)?;
            for parent in path.ancestors().skip(1).take(target.missing_parents) {
                if parent
                    .try_exists()
                    .map_err(|source| ModuleManifestError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?
                {
                    sync_parent(parent)?;
                }
            }
        }
        Ok(())
    }
}

impl Drop for PackageTransaction {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if matches!(
            self.journal.phase,
            JournalPhase::Committed | JournalPhase::Aborted
        ) {
            let _ = cleanup_workspace(&self.journal_path, &self.workspace);
        } else if restore_journal(&self.config_dir, &self.journal, &self.workspace).is_ok() {
            // Persist the recovery marker before deleting the journal.  If a
            // process dies during cleanup, the next process can safely retry
            // cleanup instead of interpreting a half-restored Applying
            // journal as an operation that still needs live mutations.
            self.journal.phase = JournalPhase::Aborted;
            if self.persist_journal().is_ok() {
                let _ = cleanup_workspace(&self.journal_path, &self.workspace);
            }
        }
        // Both advisory locks outlive the restore, excluding package and
        // profile writers until rollback is complete.
        let _ = self.lock_file.sync_all();
    }
}

/// Fail unless a staged tree matches the digest its lock entry recorded.
fn verify_locked_digest(entry: &LockedModule, staged: &Path) -> Result<(), ModuleManifestError> {
    let digest = super::module_tree_digest(staged)?;
    if digest != entry.digest {
        return Err(ModuleManifestError::Validation(format!(
            "staged tree digest {digest} does not match the locked {}",
            entry.digest
        )));
    }
    Ok(())
}

/// Clear a failed staging attempt so the next source starts clean.
fn remove_staged_tree(path: &Path) -> Result<(), ModuleManifestError> {
    remove_workspace(path)
}

/// Open and exclusively lock the package lock file without following a
/// symlink: `O_NOFOLLOW` refuses a link atomically at open, so a link planted
/// at the lock path can never redirect lock creation or locking outside the
/// configuration directory. The opened file must also be a regular file.
fn open_package_lock(
    config_dir: &Path,
    cancelled: Option<&AtomicBool>,
) -> Result<File, ModuleManifestError> {
    use std::os::unix::fs::OpenOptionsExt;

    let lock_path = config_dir.join(LOCK_FILE);
    let io_error = |source| ModuleManifestError::Io {
        path: lock_path.clone(),
        source,
    };
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|source| {
            if source.raw_os_error() == Some(libc::ELOOP) {
                ModuleManifestError::Validation(format!(
                    "package lock {} is a symlink; refusing to follow it",
                    lock_path.display()
                ))
            } else {
                io_error(source)
            }
        })?;
    if !lock_file.metadata().map_err(io_error)?.is_file() {
        return Err(ModuleManifestError::Validation(format!(
            "package lock {} must be a regular file",
            lock_path.display()
        )));
    }
    if let Some(flag) = cancelled {
        wait_for_lock(flag, || lock_exclusive(&lock_file, true))
    } else {
        lock_exclusive(&lock_file, false)
    }
    .map_err(io_error)?;
    Ok(lock_file)
}

fn canonical_config_dir(path: &Path) -> Result<PathBuf, ModuleManifestError> {
    fs::create_dir_all(path).map_err(|source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let metadata = fs::symlink_metadata(path).map_err(|source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ModuleManifestError::Validation(format!(
            "transaction configuration directory {} must be a real directory",
            path.display()
        )));
    }
    fs::canonicalize(path).map_err(|source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn transaction_target(config: &Path, relative: &str) -> Result<PathBuf, ModuleManifestError> {
    let path = contained_path(config, relative, "transaction target")?;
    let first = relative.split('/').next().unwrap_or_default();
    if matches!(first, JOURNAL_FILE | LOCK_FILE | ".mesh-control-plane.lock")
        || first.starts_with(WORKSPACE_PREFIX)
        || (first == ".mesh-store" && relative != ".mesh-store/active-generation")
    {
        return Err(ModuleManifestError::Validation(format!(
            "transaction target {relative} belongs to reserved package state"
        )));
    }
    Ok(path)
}

fn recover_journal(config_dir: &Path, journal_path: &Path) -> Result<(), ModuleManifestError> {
    let metadata = match fs::symlink_metadata(journal_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(ModuleManifestError::Io {
                path: journal_path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ModuleManifestError::Validation(format!(
            "package transaction journal {} must be a regular file",
            journal_path.display()
        )));
    }
    let content = fs::read_to_string(journal_path).map_err(|source| ModuleManifestError::Io {
        path: journal_path.to_path_buf(),
        source,
    })?;
    let journal: Journal =
        serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
            path: journal_path.to_path_buf(),
            source,
        })?;
    if journal.schema_version != 1 && journal.schema_version != JOURNAL_SCHEMA_VERSION {
        return Err(ModuleManifestError::Validation(format!(
            "unsupported package transaction journal schemaVersion {}",
            journal.schema_version
        )));
    }
    if !journal
        .workspace
        .strip_prefix(WORKSPACE_PREFIX)
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(pid, nonce)| {
            pid.parse::<u32>()
                .is_ok_and(|v| v != 0 && pid == v.to_string())
                && nonce.parse::<u128>().is_ok_and(|v| nonce == v.to_string())
        })
    {
        return Err(ModuleManifestError::Validation(
            "invalid package transaction workspace name".into(),
        ));
    }
    let workspace = contained_path(config_dir, &journal.workspace, "transaction workspace")
        .map_err(|error| error)?;
    match journal.phase {
        JournalPhase::Committed | JournalPhase::Aborted => {
            cleanup_workspace(journal_path, &workspace)
        }
        JournalPhase::Prepared | JournalPhase::Applying => {
            restore_journal(config_dir, &journal, &workspace)?;
            let mut recovered = journal;
            recovered.phase = JournalPhase::Aborted;
            let content = serde_json::to_vec_pretty(&recovered).map_err(|source| {
                ModuleManifestError::Json {
                    path: journal_path.to_path_buf(),
                    source,
                }
            })?;
            durable_replace(journal_path, &content)?;
            sync_directory(Some(&workspace)).map_err(|source| ModuleManifestError::Io {
                path: workspace.clone(),
                source,
            })?;
            cleanup_workspace(journal_path, &workspace)
        }
    }
}

fn sync_parent(path: &Path) -> Result<(), ModuleManifestError> {
    sync_directory(path.parent()).map_err(|source| ModuleManifestError::Io {
        path: path.parent().unwrap_or(path).to_path_buf(),
        source,
    })
}

fn restore_journal(
    config_dir: &Path,
    journal: &Journal,
    workspace: &Path,
) -> Result<(), ModuleManifestError> {
    if !fs::symlink_metadata(workspace).is_ok_and(|m| m.is_dir()) {
        return Err(ModuleManifestError::Validation(
            "package recovery requires its original transaction workspace".into(),
        ));
    }
    // A damaged journal must fail before removing even the first live tree.
    let mut targets = Vec::with_capacity(journal.targets.len());
    for (index, target) in journal.targets.iter().enumerate() {
        let path = transaction_target(config_dir, &target.target)?;
        if target.missing_parents >= Path::new(&target.target).components().count()
            || (target.backup.is_some() && target.missing_parents != 0)
        {
            return Err(ModuleManifestError::Validation(
                "transaction journal has an invalid parent count".into(),
            ));
        }
        let backup = if let Some(backup) = &target.backup {
            if backup != &format!("backup/{index}") {
                return Err(ModuleManifestError::Validation(
                    "transaction journal has an invalid backup path".into(),
                ));
            }
            let from = contained_path(workspace, backup, "transaction backup")?;
            let metadata =
                fs::symlink_metadata(&from).map_err(|source| ModuleManifestError::Io {
                    path: from.clone(),
                    source,
                })?;
            if metadata.is_dir() {
                validate_module_tree(&from)?;
            } else if !metadata.is_file() {
                return Err(ModuleManifestError::Validation(
                    "transaction backup must be a regular file or directory".into(),
                ));
            }
            Some((from, metadata))
        } else {
            None
        };
        targets.push((path, backup, target.missing_parents));
    }
    for (path, backup, missing_parents) in targets.into_iter().rev() {
        remove_path(&path)?;
        if let Some((from, metadata)) = backup {
            copy_path(&from, &path, &metadata)?;
            sync_parent(&path)?;
            continue;
        }
        for parent in path.ancestors().skip(1).take(missing_parents) {
            match fs::remove_dir(parent) {
                Ok(()) => sync_parent(parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => break,
                Err(source) => {
                    return Err(ModuleManifestError::Io {
                        path: parent.to_path_buf(),
                        source,
                    });
                }
            }
        }
    }
    Ok(())
}

fn cleanup_workspace(journal_path: &Path, workspace: &Path) -> Result<(), ModuleManifestError> {
    maybe_inject_failure("cleanup.before")?;
    if fs::symlink_metadata(workspace).is_ok() {
        remove_workspace(workspace)?;
        sync_directory(workspace.parent()).map_err(|source| ModuleManifestError::Io {
            path: workspace
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| workspace.to_path_buf()),
            source,
        })?;
    }
    match fs::remove_file(journal_path) {
        Ok(()) => {
            sync_directory(journal_path.parent()).map_err(|source| ModuleManifestError::Io {
                path: journal_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| journal_path.to_path_buf()),
                source,
            })?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ModuleManifestError::Io {
            path: journal_path.to_path_buf(),
            source,
        }),
    }
}

/// Give the owner full access to a directory without following a symlink.
fn make_directory_writable(
    path: &Path,
    metadata: &fs::Metadata,
) -> Result<(), ModuleManifestError> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mode = metadata.permissions().mode() & 0o7777;
    if mode & 0o700 == 0o700 {
        return Ok(());
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .and_then(|directory| directory.set_permissions(fs::Permissions::from_mode(mode | 0o700)))
        .map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })
}

/// A directory can only be renamed into the module tree, and its children
/// replaced later, while its owner may write to it. File modes are kept.
fn make_directories_writable(path: &Path) -> Result<(), ModuleManifestError> {
    let io = |source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    };
    let metadata = fs::symlink_metadata(path).map_err(io)?;
    if !metadata.is_dir() {
        return Ok(());
    }
    make_directory_writable(path, &metadata)?;
    for entry in fs::read_dir(path).map_err(io)? {
        make_directories_writable(&entry.map_err(io)?.path())?;
    }
    Ok(())
}

/// Remove a tree without following symlinks, including read-only directories.
/// Live package paths use `remove_path`, which validates the entire module
/// tree first; cleanup must also handle a rejected candidate safely.
fn remove_workspace(path: &Path) -> Result<(), ModuleManifestError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || metadata.is_file() {
        fs::remove_file(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })
    } else if metadata.is_dir() {
        // A module copied from a read-only source keeps read-only directories,
        // whose children cannot be unlinked. Permissions are never changed
        // through a link or on individual files.
        make_directory_writable(path, &metadata)?;
        for entry in fs::read_dir(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })? {
            let entry = entry.map_err(|source| ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            remove_workspace(&entry.path())?;
        }
        fs::remove_dir(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })
    } else {
        Err(ModuleManifestError::Validation(format!(
            "transaction workspace path {} is not removable",
            path.display()
        )))
    }
}

fn validate_staged_path(workspace: &Path, staged: &Path) -> Result<(), ModuleManifestError> {
    let relative = staged.strip_prefix(workspace).map_err(|_| {
        ModuleManifestError::Validation(format!(
            "staged path {} escapes transaction workspace {}",
            staged.display(),
            workspace.display()
        ))
    })?;
    if relative.as_os_str().is_empty() {
        return Err(ModuleManifestError::Validation(
            "transaction cannot replace a workspace root".into(),
        ));
    }
    contained_path(workspace, &relative.to_string_lossy(), "staged path")
        .map(|_| ())
        .map_err(|error| error)
}

fn copy_path(
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
) -> Result<(), ModuleManifestError> {
    if metadata.file_type().is_symlink() {
        return Err(ModuleManifestError::Validation(format!(
            "transaction path {} must not be a symlink",
            source.display()
        )));
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination).map_err(|source_error| ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source: source_error,
        })?;
        for entry in fs::read_dir(source).map_err(|source_error| ModuleManifestError::Io {
            path: source.to_path_buf(),
            source: source_error,
        })? {
            let entry = entry.map_err(|source_error| ModuleManifestError::Io {
                path: source.to_path_buf(),
                source: source_error,
            })?;
            let child = entry.path();
            let child_metadata =
                fs::symlink_metadata(&child).map_err(|source_error| ModuleManifestError::Io {
                    path: child.clone(),
                    source: source_error,
                })?;
            copy_path(
                &child,
                &destination.join(entry.file_name()),
                &child_metadata,
            )?;
        }
    } else if metadata.is_file() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|source_error| ModuleManifestError::Io {
                path: parent.to_path_buf(),
                source: source_error,
            })?;
        }
        fs::copy(source, destination).map_err(|source_error| ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source: source_error,
        })?;
        File::open(destination)
            .and_then(|file| file.sync_all())
            .map_err(|source| ModuleManifestError::Io {
                path: destination.to_path_buf(),
                source,
            })?;
    } else {
        return Err(ModuleManifestError::Validation(format!(
            "transaction path {} must be a regular file or directory",
            source.display()
        )));
    }
    fs::set_permissions(destination, metadata.permissions()).map_err(|source| {
        ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source,
        }
    })?;
    if metadata.is_dir() {
        sync_directory(Some(destination)).map_err(|source| ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source,
        })?;
    }
    maybe_inject_failure("backup.copy.after")
}

fn remove_path(path: &Path) -> Result<(), ModuleManifestError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_file() => {
            fs::remove_file(path).map_err(|source| ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            })?
        }
        Ok(metadata) if metadata.is_dir() => {
            // A package removal must reject the complete tree before invoking
            // the recursive filesystem operation. This keeps symlinks and
            // unsupported special files from turning an uninstall into an
            // escape from the validated package path.
            validate_module_tree(path)?;
            remove_workspace(path)?
        }
        Ok(_) => {
            return Err(ModuleManifestError::Validation(format!(
                "transaction path {} is not removable",
                path.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    sync_parent(path)
}

fn durable_replace(path: &Path, content: &[u8]) -> Result<(), ModuleManifestError> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ModuleManifestError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let result = (|| {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        sync_directory(path.parent())
    })();
    if let Err(source) = result {
        let _ = fs::remove_file(&temporary);
        return Err(ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(())
}

pub(super) fn maybe_inject_failure(point: &str) -> Result<(), ModuleManifestError> {
    #[cfg(not(test))]
    let _ = point;
    #[cfg(test)]
    {
        let injected = TEST_FAILURE_POINT.with(|failure| {
            let mut failure = failure.borrow_mut();
            if failure.as_deref() == Some(point) {
                failure.take()
            } else {
                None
            }
        });
        if injected.is_some() {
            return Err(ModuleManifestError::Validation(format!(
                "injected package transaction failure at {point}"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) struct FailureInjectionGuard {
    previous: Option<&'static str>,
}

#[cfg(test)]
pub(super) fn inject_failure_at(point: &'static str) -> FailureInjectionGuard {
    let previous = TEST_FAILURE_POINT.with(|failure| failure.replace(Some(point)));
    FailureInjectionGuard { previous }
}

#[cfg(test)]
impl Drop for FailureInjectionGuard {
    fn drop(&mut self) {
        TEST_FAILURE_POINT.with(|failure| {
            failure.replace(self.previous.take());
        });
    }
}

fn sync_directory(path: Option<&Path>) -> std::io::Result<()> {
    let Some(path) = path else { return Ok(()) };
    File::open(path)?.sync_all()
}

fn sync_path(path: &Path) -> Result<(), ModuleManifestError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(ModuleManifestError::Validation(format!(
            "transaction target {} must not be a symlink",
            path.display()
        )));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })? {
            let entry = entry.map_err(|source| ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            sync_path(&entry.path())?;
        }
        sync_directory(Some(path)).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    } else if metadata.is_file() {
        File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(|source| ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            })?;
    } else {
        return Err(ModuleManifestError::Validation(format!(
            "transaction target {} is not syncable",
            path.display()
        )));
    }
    Ok(())
}

/// A process-unique value for staging names: wall-clock nanoseconds plus a
/// sequence number, so two calls on one clock tick still differ.
fn monotonic_nonce() -> u128 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    (nanos << 16) ^ u128::from(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Check out one commit, branch or tag of `url` into the new directory
/// `destination` without its history, and return the commit. Hooks and prompts
/// are off and line endings are kept, so every machine gets the same tree.
pub fn checkout_repository(
    url: &str,
    reference: Option<&str>,
    destination: &Path,
) -> Result<String, ModuleManifestError> {
    checkout_repository_cancellable(url, reference, destination, None)
}

fn git_output(
    command: &mut Command,
    destination: &Path,
    cancelled: Option<&AtomicBool>,
) -> Result<std::process::Output, ModuleManifestError> {
    if cancelled.is_some() {
        command.env("GIT_TERMINAL_PROMPT", "0");
    }
    super::fetch::output(command, cancelled, 1024 * 1024).map_err(|source| {
        ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source,
        }
    })
}

fn checkout_repository_cancellable(
    url: &str,
    reference: Option<&str>,
    destination: &Path,
    cancelled: Option<&AtomicBool>,
) -> Result<String, ModuleManifestError> {
    let git = |arguments: &[&str]| {
        let mut command = Command::new("git");
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .args(["-c", "core.hooksPath=/dev/null"])
            .args([
                "-c",
                "core.autocrlf=false",
                "-c",
                "advice.detachedHead=false",
            ])
            .arg("-C")
            .arg(destination)
            .args(arguments);
        let output = git_output(&mut command, destination, cancelled)?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(ModuleManifestError::Validation(format!(
                "git {} for {url} failed: {}",
                arguments[0],
                command_error(&output)
            )))
        }
    };
    let reference = reference.unwrap_or("HEAD");
    if reference.starts_with('-') || reference.contains(':') {
        return Err(ModuleManifestError::Validation(format!(
            "'{reference}' is not a Git reference"
        )));
    }
    fs::create_dir_all(destination).map_err(|source| ModuleManifestError::Io {
        path: destination.to_path_buf(),
        source,
    })?;
    git(&["init", "--quiet"])?;
    if let Err(shallow) = git(&[
        "fetch",
        "--quiet",
        "--depth",
        "1",
        "--no-tags",
        "--",
        url,
        reference,
    ]) {
        if !matches!(shallow, ModuleManifestError::Validation(_)) {
            return Err(shallow);
        }
        // Some servers only hand out the tips of branches and tags by name.
        git(&[
            "fetch",
            "--quiet",
            "--tags",
            "--",
            url,
            "+refs/heads/*:refs/remotes/origin/*",
        ])
        .map_err(|error| match error {
            ModuleManifestError::Validation(_) => shallow,
            error => error,
        })?;
        git(&["checkout", "--quiet", "--detach", reference])?;
    } else {
        git(&["checkout", "--quiet", "--detach", "FETCH_HEAD"])?;
    }
    git(&["rev-parse", "HEAD"])
}

/// Copy the module at `path` in a checkout, leaving out the repository data.
fn copy_module_from_checkout(
    checkout: &Path,
    path: &str,
    destination: &Path,
) -> Result<(), ModuleManifestError> {
    let module = if path.is_empty() {
        fs::remove_dir_all(checkout.join(".git")).ok();
        checkout.to_path_buf()
    } else {
        super::contained_path(checkout, path, "registry module path")?
    };
    super::validate_module_tree(&module)?;
    let metadata = fs::symlink_metadata(&module).map_err(|source| ModuleManifestError::Io {
        path: module.clone(),
        source,
    })?;
    copy_path(&module, destination, &metadata)
}

pub fn parse_git_source(source: &str) -> Result<(String, Option<String>), ModuleManifestError> {
    let (url, reference) = match source.rsplit_once('#') {
        Some((url, reference)) if !reference.is_empty() => (url, Some(reference.to_string())),
        Some(_) => {
            return Err(ModuleManifestError::Validation(
                "Git source has an empty ref after '#'; omit '#' or provide a ref".into(),
            ));
        }
        None => (source, None),
    };
    if url.trim().is_empty() {
        return Err(ModuleManifestError::Validation(
            "Git source URL cannot be empty".into(),
        ));
    }
    Ok((url.to_string(), reference))
}

fn command_error(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.is_empty() {
        format!("exit status {}", output.status)
    } else {
        stderr
    }
}

fn wait_for_lock<T>(
    cancelled: &AtomicBool,
    mut attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    use std::io::{Error, ErrorKind};
    use std::sync::atomic::Ordering;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(Error::other("package operation cancelled"));
        }
        match attempt() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

#[cfg(unix)]
fn lock_exclusive(file: &File, nonblocking: bool) -> std::io::Result<()> {
    let mode = libc::LOCK_EX | if nonblocking { libc::LOCK_NB } else { 0 };
    // SAFETY: the transaction holds the open descriptor through rollback.
    let result = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(file), mode) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn lock_exclusive(_file: &File, _nonblocking: bool) -> std::io::Result<()> {
    Ok(())
}

/// Both package-state locks with no transaction in flight: any interrupted
/// one has been recovered. Store maintenance holds this so that no package
/// or profile writer can publish or activate anything meanwhile.
pub(super) struct QuiescentPackageState {
    config_dir: PathBuf,
    _package_lock: File,
    _control_plane_lock: super::profile::ControlPlaneLock,
}

impl QuiescentPackageState {
    /// Waits for both locks in the order every package writer takes them.
    pub(super) fn acquire(config_dir: &Path) -> Result<Self, ModuleManifestError> {
        let config_dir = canonical_config_dir(config_dir)?;
        let package_lock = open_package_lock(&config_dir, None)?;
        let control_plane_lock = super::profile::acquire_control_plane_lock(&config_dir)?;
        recover_journal(&config_dir, &config_dir.join(JOURNAL_FILE))?;
        Ok(Self {
            config_dir,
            _package_lock: package_lock,
            _control_plane_lock: control_plane_lock,
        })
    }

    pub(super) fn config_dir(&self) -> &Path {
        &self.config_dir
    }
}

#[cfg(test)]
impl PackageTransaction {
    /// Ends the transaction as a killed process would: the journal and
    /// workspace stay, and the locks are released.
    pub(super) fn abandon(mut self) {
        self.finished = true;
    }
}

#[cfg(test)]
mod tests {
    mod journal;
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "mesh-package-transaction-{label}-{}",
            monotonic_nonce()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn package_cancellation_interrupts_both_lock_waits_before_journaling() {
        use std::sync::{atomic::Ordering, mpsc};
        use std::time::Duration;

        for hold_package in [true, false] {
            let root = temp_dir("cancel-lock");
            let cancelled = Arc::new(AtomicBool::new(false));
            std::thread::scope(|scope| {
                let package = hold_package.then(|| open_package_lock(&root, None).unwrap());
                let control = (!hold_package)
                    .then(|| super::super::profile::acquire_control_plane_lock(&root).unwrap());
                let token = Arc::clone(&cancelled);
                let dir = &root;
                let (started, ready) = mpsc::channel();
                let (done, completion) = mpsc::channel();
                scope.spawn(move || {
                    started.send(()).unwrap();
                    let result = PackageTransaction::begin_with_cancellation(
                        dir,
                        PackageOwner::Shell,
                        PackageOperation::Install,
                        Some(token),
                    );
                    let _ = done.send(result.map(drop).map_err(|error| error.to_string()));
                });
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(matches!(
                    completion.recv_timeout(Duration::from_millis(60)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ));
                cancelled.store(true, Ordering::Release);
                let error = completion
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .unwrap_err();
                assert!(error.contains("cancelled"), "{error}");
                assert!(!root.join(JOURNAL_FILE).exists());
                drop(package);
                let probe = File::open(root.join(LOCK_FILE)).unwrap();
                lock_exclusive(&probe, true).unwrap();
                drop(control);
            });
            fs::remove_dir_all(root).unwrap();
        }
    }

    fn cancel_stalled_fetch(
        load: impl FnOnce(&str, Arc<AtomicBool>) -> Result<(), ModuleManifestError> + Send,
    ) {
        use std::io::{ErrorKind, Read};
        use std::net::TcpListener;
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/fixture", listener.local_addr().unwrap());
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancelled);
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || load(&url, token));
            let timeout = Duration::from_secs(5);
            let deadline = Instant::now() + timeout;
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        if worker.is_finished() || Instant::now() >= deadline {
                            cancelled.store(true, Ordering::Release);
                            panic!("no loopback request: {:?}", worker.join());
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            drop(listener);
            socket.set_read_timeout(Some(timeout)).unwrap();
            socket.read_exact(&mut [0]).unwrap();
            cancelled.store(true, Ordering::Release);
            // A surviving git-remote-http helper would leave this connection open.
            let mut request = Vec::new();
            if let Err(error) = socket.read_to_end(&mut request) {
                assert_eq!(error.kind(), ErrorKind::ConnectionReset);
            }
            let error = worker.join().unwrap().unwrap_err();
            assert!(error.to_string().contains("cancelled"), "{error}");
        });
    }

    #[test]
    fn fetch_cancellation_interrupts_git_helpers_and_rolls_back() {
        let root = temp_dir("cancel-git");
        let graph = root.join("module.json");
        fs::write(&graph, "original graph").unwrap();
        cancel_stalled_fetch(|url, cancelled| {
            let transaction = PackageTransaction::begin_with_cancellation(
                &root,
                PackageOwner::Shell,
                PackageOperation::Install,
                Some(cancelled),
            )?;
            transaction.stage_module_source(url).map(|_| ())
        });
        assert_eq!(fs::read_to_string(graph).unwrap(), "original graph");
        assert!(!root.join(JOURNAL_FILE).exists());
        assert!(fs::read_dir(&root).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(WORKSPACE_PREFIX)
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fetch_cancellation_interrupts_curl_without_stale_fallback() {
        use crate::package::Registry;
        use sha2::{Digest, Sha256};

        let cache = temp_dir("cancel-registry");
        cancel_stalled_fetch(|url, cancelled| {
            let path = cache.join(format!("{:x}.json", Sha256::digest(url.as_bytes())));
            fs::write(path, r#"{"schemaVersion":1,"packages":{}}"#).unwrap();
            Registry::load_with_cancellation(url, Some(&cache), Some(&cancelled)).map(|_| ())
        });
        fs::remove_dir_all(cache).unwrap();
    }

    fn make_test_tree_writable(path: &Path) {
        let metadata = fs::symlink_metadata(path).unwrap();
        if metadata.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                make_test_tree_writable(&entry.unwrap().path());
            }
        }
        let mut permissions = metadata.permissions();
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[test]
    fn a_symlinked_package_lock_fails_closed_without_touching_its_target() {
        let root = temp_dir("lock-symlink");
        let outside = temp_dir("lock-symlink-outside");
        let target = outside.join("planted.lock");
        std::os::unix::fs::symlink(&target, root.join(LOCK_FILE)).unwrap();

        let begin = PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Install)
            .err()
            .expect("begin must refuse a symlinked lock");
        assert!(begin.to_string().contains("is a symlink"), "{begin}");
        // With no journal, recovery is a documented no-op that never opens
        // the lock; with one present it must refuse the link too.
        PackageTransaction::recover(&root).unwrap();
        fs::write(root.join(JOURNAL_FILE), "{}").unwrap();
        let recover = PackageTransaction::recover(&root).unwrap_err();
        assert!(recover.to_string().contains("is a symlink"), "{recover}");
        assert!(
            fs::symlink_metadata(&target).is_err(),
            "the link target outside the configuration directory must not be created"
        );

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn profile_commits_wait_for_package_commit_abort_and_drop() {
        use std::os::fd::AsRawFd;
        use std::sync::mpsc;
        use std::time::Duration;

        for completion in ["commit", "abort", "drop"] {
            let root = temp_dir(completion);
            let paths = ProfilePaths::from_root_graph(&root.join("module.json")).unwrap();
            let initial = paths
                .save_if_revision("work", &ShellProfile::new(), 0)
                .unwrap();
            paths.save("other", &ShellProfile::new()).unwrap();
            paths.set_active("work").unwrap();
            let mut transaction =
                PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update)
                    .unwrap();
            transaction.protect(&paths.profiles_dir()).unwrap();
            transaction.protect(&paths.active_profile_path()).unwrap();
            let package_profile = transaction
                .save_profile_if_revision(&paths, "work", &initial, 1)
                .unwrap();
            transaction.set_active_profile(&paths, "other").unwrap();

            let probe = OpenOptions::new()
                .read(true)
                .write(true)
                .open(root.join(".mesh-control-plane.lock"))
                .unwrap();
            assert_eq!(
                unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                -1
            );
            assert_eq!(
                std::io::Error::last_os_error().kind(),
                std::io::ErrorKind::WouldBlock
            );

            let expected = if completion == "commit" {
                package_profile
            } else {
                initial
            };
            let writer_paths = paths.clone();
            let (started_tx, started_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            let writer = std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                let committed = writer_paths
                    .save_if_revision("work", &expected, expected.revision)
                    .unwrap();
                writer_paths.set_active("work").unwrap();
                done_tx.send(committed.revision).unwrap();
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
            match completion {
                "commit" => transaction.commit().unwrap(),
                "abort" => transaction.abort().unwrap(),
                _ => drop(transaction),
            }
            let revision = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            writer.join().unwrap();
            assert_eq!(paths.load("work").unwrap().revision, revision);
            assert_eq!(revision, if completion == "commit" { 3 } else { 2 });
            assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("work"));
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn interrupted_package_recovery_waits_for_the_control_plane_lock() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = temp_dir("recovery-control-plane-lock");
        let paths = ProfilePaths::from_root_graph(&root.join("module.json")).unwrap();
        let initial = paths
            .save_if_revision("work", &ShellProfile::new(), 0)
            .unwrap();
        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction
            .save_profile_if_revision(&paths, "work", &initial, 1)
            .unwrap();
        transaction.finished = true;
        drop(transaction);

        let lock = paths.acquire_control_plane_lock().unwrap();
        let recovery_root = root.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let recovery = std::thread::spawn(move || {
            done_tx
                .send(PackageTransaction::recover(&recovery_root))
                .unwrap();
        });
        assert!(matches!(
            done_rx.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(paths.load("work").unwrap().revision, 2);
        drop(lock);
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        recovery.join().unwrap();
        assert_eq!(paths.load("work").unwrap().revision, 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn journal_records_the_shared_owner_and_operation_contract() {
        let root = temp_dir("contract");
        let transaction =
            PackageTransaction::begin(&root, PackageOwner::Shell, PackageOperation::Install)
                .unwrap();

        assert_eq!(transaction.owner(), PackageOwner::Shell);
        assert_eq!(transaction.operation(), PackageOperation::Install);
        let journal: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join(JOURNAL_FILE)).unwrap()).unwrap();
        assert_eq!(journal["owner"], "shell");
        assert_eq!(journal["operation"], "install");
        transaction.commit().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_sources_are_staged_outside_the_live_module_tree() {
        let root = temp_dir("source-stage");
        let source = root.join("authoring");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("module.json"),
            r#"{"name":"@mesh/example","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        )
        .unwrap();
        fs::write(source.join("main.mesh"), "<template><box/></template>").unwrap();
        let destination = root.join("modules/mesh/example");

        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Install).unwrap();
        let staged = transaction
            .stage_module_source(source.to_str().unwrap())
            .unwrap();
        assert!(staged.path().starts_with(transaction.staging_dir()));
        assert_ne!(staged.path(), source.as_path());
        transaction
            .place_staged_module(&staged, &destination)
            .unwrap();
        assert!(destination.join("module.json").exists());
        assert!(source.join("module.json").exists());
        transaction.abort().unwrap();
        assert!(!destination.exists());
        assert!(source.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn locked_local_updates_use_real_separate_trees_and_never_resolve_as_git() {
        let root = temp_dir("local-update");
        let config = root.join("config");
        let installed = config.join("modules/me/panel");
        fs::create_dir_all(&installed).unwrap();
        let source = root.join("source#main");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("module.json"), r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#).unwrap();
        let tx = PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Update)
            .unwrap();
        let destinations = std::slice::from_ref(&installed);
        let staged = tx
            .stage_local_update(Path::new("../source#main"), destinations)
            .unwrap();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].path().starts_with(tx.staging_dir()));
        assert_eq!(staged[0].revision(), None);
        assert_eq!(
            staged[0].source(),
            &ModuleSource::Path {
                path: source.to_string_lossy().into_owned()
            }
        );
        for (path, expected) in [
            (Path::new("../missing#main"), "unavailable"),
            (Path::new("."), "package workspace"),
            (installed.as_path(), "installed copy"),
            (Path::new("modules"), "installed copy"),
        ] {
            let error = tx
                .stage_local_update(path, destinations)
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{error}");
        }
        let link = config.join("linked");
        std::os::unix::fs::symlink(&source, &link).unwrap();
        let error = tx
            .stage_local_update(&link, destinations)
            .unwrap_err()
            .to_string();
        assert!(error.contains("symlink"), "{error}");
        fs::remove_file(link).unwrap();
        tx.abort().unwrap();
        assert!(source.join("module.json").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn git_source_splits_an_optional_ref() {
        assert_eq!(
            parse_git_source("https://example.test/mesh.git#v1").unwrap(),
            ("https://example.test/mesh.git".into(), Some("v1".into()))
        );
        assert_eq!(
            parse_git_source("git@example.test:group/mesh.git").unwrap(),
            ("git@example.test:group/mesh.git".into(), None)
        );
        assert!(parse_git_source("https://example.test/mesh.git#").is_err());
    }

    #[test]
    fn failed_transaction_restores_files_and_directories() {
        let root = temp_dir("restore");
        let modules = root.join("modules");
        fs::create_dir_all(&modules).unwrap();
        fs::write(modules.join("old.txt"), "old").unwrap();
        let graph = root.join("module.json");
        fs::write(&graph, "before").unwrap();

        {
            let mut transaction =
                PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Install)
                    .unwrap();
            transaction.protect_package_state(&graph, &modules).unwrap();
            fs::write(&graph, "after").unwrap();
            fs::remove_dir_all(&modules).unwrap();
            fs::create_dir_all(&modules).unwrap();
            fs::write(modules.join("new.txt"), "new").unwrap();
        }

        assert_eq!(fs::read_to_string(&graph).unwrap(), "before");
        assert_eq!(fs::read_to_string(modules.join("old.txt")).unwrap(), "old");
        assert!(!modules.join("new.txt").exists());
        assert!(!root.join(JOURNAL_FILE).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unfinished_journal_is_recovered_by_the_next_transaction() {
        let root = temp_dir("crash");
        let graph = root.join("module.json");
        fs::write(&graph, "before").unwrap();
        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction.protect(&graph).unwrap();
        fs::write(&graph, "after").unwrap();
        // Simulate a process dying after the mutation but before cleanup.  The
        // finished flag prevents this test's Drop implementation from doing
        // the recovery that a real crash would leave to the next process.
        transaction.finished = true;
        drop(transaction);

        let transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Rollback)
                .unwrap();
        assert_eq!(fs::read_to_string(&graph).unwrap(), "before");
        transaction.commit().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn public_recovery_restores_an_interrupted_transaction() {
        let root = temp_dir("public-recover");
        let graph = root.join("module.json");
        fs::write(&graph, "before").unwrap();
        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction.protect(&graph).unwrap();
        fs::write(&graph, "after").unwrap();
        transaction.finished = true;
        drop(transaction);

        PackageTransaction::recover(&root).unwrap();

        assert_eq!(fs::read_to_string(&graph).unwrap(), "before");
        assert!(!root.join(JOURNAL_FILE).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn injected_journal_write_failure_leaves_no_live_transaction() {
        let root = temp_dir("journal-failure");
        let failure = inject_failure_at("journal.write.after");
        assert!(
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update,).is_err()
        );
        drop(failure);

        assert!(!root.join(JOURNAL_FILE).exists());
        assert!(
            fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .all(|entry| !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(WORKSPACE_PREFIX))
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn injected_commit_journal_failure_aborts_and_restores() {
        let root = temp_dir("commit-failure");
        let graph = root.join("module.json");
        fs::write(&graph, "before").unwrap();
        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction.protect(&graph).unwrap();
        fs::write(&graph, "after").unwrap();

        let failure = inject_failure_at("journal.write.after");
        assert!(transaction.commit().is_err());
        drop(failure);

        assert_eq!(fs::read_to_string(&graph).unwrap(), "before");
        assert!(!root.join(JOURNAL_FILE).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn injected_commit_failure_aborts_and_restores() {
        let root = temp_dir("commit-before-failure");
        let graph = root.join("module.json");
        fs::write(&graph, "before").unwrap();
        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction.protect(&graph).unwrap();
        fs::write(&graph, "after").unwrap();

        let failure = inject_failure_at("commit.before");
        assert!(transaction.commit().is_err());
        drop(failure);

        assert_eq!(fs::read_to_string(&graph).unwrap(), "before");
        assert!(!root.join(JOURNAL_FILE).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn injected_failures_restore_each_live_mutation_boundary() {
        for (index, point) in [
            "replace.after_remove",
            "replace.after_rename",
            "remove.after",
            "package.write.after",
            "store.write.after",
            "store.activate.after",
        ]
        .into_iter()
        .enumerate()
        {
            let root = temp_dir(&format!("failure-{index}"));
            let graph = root.join("module.json");
            let modules = root.join("modules");
            let module = modules.join("widget");
            fs::create_dir_all(&module).unwrap();
            fs::write(&graph, "before").unwrap();
            fs::write(module.join("version"), "old").unwrap();

            let mut transaction =
                PackageTransaction::begin(&root, PackageOwner::Shell, PackageOperation::Update)
                    .unwrap();
            transaction.protect_package_state(&graph, &modules).unwrap();
            let staged = transaction.staging_dir().join("widget");
            fs::create_dir_all(&staged).unwrap();
            fs::write(staged.join("version"), "new").unwrap();

            let failure = inject_failure_at(point);
            let result = match point {
                "replace.after_remove" | "replace.after_rename" => {
                    transaction.replace_with(&module, &staged)
                }
                "remove.after" => transaction.remove(&module),
                "package.write.after" => {
                    super::super::profile::atomic_write_unlocked(&graph, b"after")
                }
                "store.write.after" | "store.activate.after" => {
                    let mut lock = super::super::MeshLock::new();
                    lock.save_with_store_locked(
                        &root.join("mesh.lock"),
                        &root.join(".mesh-store"),
                        &transaction.control_plane_lock,
                        &transaction.revisions,
                        |module_id| super::super::module_install_path(&modules, module_id),
                    )
                }
                _ => unreachable!(),
            };
            assert!(result.is_err(), "failure point {point} did not fail");
            drop(failure);
            drop(transaction);

            assert_eq!(fs::read_to_string(&graph).unwrap(), "before");
            assert_eq!(fs::read_to_string(module.join("version")).unwrap(), "old");
            if point == "store.activate.after" {
                assert!(!root.join(".mesh-store/active-generation").exists());
                // Journal recovery leaves immutable publications intact.
                let mut next = super::super::MeshLock::new();
                next.save_with_store(&root.join("mesh.lock"), &modules, &root.join(".mesh-store"))
                    .unwrap();
                assert_eq!(next.generation, 2);
                assert!(
                    root.join(".mesh-store/activations/1/snapshot.json")
                        .is_file()
                );
            }
            assert!(!root.join(JOURNAL_FILE).exists());
            assert!(
                fs::read_dir(&root)
                    .unwrap()
                    .filter_map(Result::ok)
                    .all(|entry| !entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(WORKSPACE_PREFIX))
            );
            make_test_tree_writable(&root);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn replacement_never_reads_a_candidate_from_the_live_tree() {
        let root = temp_dir("replace");
        let target = root.join("modules/widget");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("version"), "old").unwrap();

        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Cli, PackageOperation::Update).unwrap();
        transaction.protect(&root.join("modules")).unwrap();
        let staged = transaction.staging_dir().join("widget");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("version"), "new").unwrap();
        transaction.replace_with(&target, &staged).unwrap();
        assert_eq!(fs::read_to_string(target.join("version")).unwrap(), "new");
        transaction.commit().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removal_rejects_traversal_before_deleting_anything() {
        let root = temp_dir("remove-traversal");
        let modules = root.join("modules");
        let outside = root.join("outside");
        fs::create_dir_all(&modules).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let sentinel = outside.join("keep.txt");
        fs::write(&sentinel, "keep").unwrap();

        let traversal = modules.join("..").join("outside");
        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        let error = transaction.remove(&traversal).unwrap_err();

        assert!(error.to_string().contains("contained"));
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "keep");
        drop(transaction);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removal_deletes_a_valid_contained_module_tree() {
        let root = temp_dir("remove-valid");
        let modules = root.join("modules");
        let module = modules.join("module");
        fs::create_dir_all(module.join("src")).unwrap();
        fs::write(module.join("module.json"), "{}").unwrap();
        fs::write(module.join("src/main.mesh"), "<text />").unwrap();

        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        transaction.remove(&module).unwrap();

        assert!(!module.exists());
        transaction.commit().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn removal_rejects_nested_symlink_before_recursive_deletion() {
        let root = temp_dir("remove-symlink");
        let modules = root.join("modules");
        let outside = root.join("outside");
        let module = modules.join("module");
        fs::create_dir_all(&module).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let sentinel = outside.join("keep.txt");
        fs::write(&sentinel, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, module.join("escape")).unwrap();

        let mut transaction =
            PackageTransaction::begin(&root, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        let error = transaction.remove(&module).unwrap_err();

        assert!(error.to_string().contains("symlink"));
        assert!(module.exists());
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "keep");
        drop(transaction);
        fs::remove_dir_all(root).unwrap();
    }
}

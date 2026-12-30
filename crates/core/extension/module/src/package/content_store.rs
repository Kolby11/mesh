//! Immutable module objects and activation snapshots.
//!
//! Installed module directories are still kept as the editable authoring
//! surface.  Package mutations also publish each validated tree into this
//! store, however, so a generation can refer to an exact immutable object
//! instead of relying on a mutable checkout remaining unchanged.

mod collect;
mod pins;
mod revisions;
pub use collect::{StoreCollection, collect_package_garbage};
pub(super) use revisions::RevisionEvidence;

use super::{
    MeshLock, ModuleId, ModuleManifest, ModuleManifestError, module_install_path,
    module_tree_digest,
};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const OBJECTS_DIR: &str = "objects";
const SHA256_DIR: &str = "sha256";
const ACTIVATIONS_DIR: &str = "activations";
const ACTIVE_GENERATION: &str = "active-generation";
const STAGING_DIR: &str = "staging";
const SNAPSHOT_FILE: &str = "snapshot.json";
const SNAPSHOT_SCHEMA_VERSION: u32 = 2;

/// A SHA-256-addressed, immutable collection of validated module trees.
#[derive(Debug, Clone)]
pub struct ModuleStore {
    root: PathBuf,
}

impl ModuleStore {
    /// Open (and create) a module store below `root`.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, ModuleManifestError> {
        let root = root.into();
        ensure_real_directory(&root, "module store")?;
        let store = Self { root };
        store.ensure_layout()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Publish one source tree as an immutable content-addressed object.
    ///
    /// Existing objects are verified and reused.  A source tree is copied to
    /// a private staging directory, checked again, atomically renamed into its
    /// digest path, and only then made read-only.
    pub fn publish(&self, source: &Path) -> Result<StoredModule, ModuleManifestError> {
        super::validate_module_tree(source)?;
        let manifest = ModuleManifest::from_path(&source.join("module.json"))?;
        let digest = ContentDigest::parse(&module_tree_digest(source)?)?;
        let object = self.object_path(&digest)?;

        if object.exists() {
            self.verify_object(&object, &digest)?;
            return Ok(StoredModule {
                module_id: ModuleId::parse(&manifest.name)?,
                digest,
                path: object,
            });
        }

        let staging = self.staging_path("object")?;
        if let Err(error) = copy_tree(source, &staging) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        let staged_digest =
            match module_tree_digest(&staging).and_then(|digest| ContentDigest::parse(&digest)) {
                Ok(digest) => digest,
                Err(error) => {
                    let _ = fs::remove_dir_all(&staging);
                    return Err(error);
                }
            };
        if staged_digest != digest {
            let _ = fs::remove_dir_all(&staging);
            return Err(ModuleManifestError::Validation(format!(
                "module object changed while staging {}",
                source.display()
            )));
        }

        let rename_result = fs::rename(&staging, &object);
        if let Err(source_error) = rename_result {
            let _ = fs::remove_dir_all(&staging);
            if !object.exists() {
                return Err(ModuleManifestError::Io {
                    path: object,
                    source: source_error,
                });
            }
        }
        sync_directory(object.parent()).map_err(|source| ModuleManifestError::Io {
            path: object
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| object.to_path_buf()),
            source,
        })?;
        make_immutable(&object)?;
        self.verify_object(&object, &digest)?;

        Ok(StoredModule {
            module_id: ModuleId::parse(&manifest.name)?,
            digest,
            path: object,
        })
    }

    /// Return the immutable object path for a digest after verifying it.
    pub fn object(&self, digest: &ContentDigest) -> Result<PathBuf, ModuleManifestError> {
        let path = self.object_path(digest)?;
        self.verify_object(&path, digest)?;
        Ok(path)
    }

    /// Build a snapshot from the lock's installed trees.  Every lock digest
    /// must already match the source tree; edited source is never silently
    /// promoted into an activation generation.
    pub fn snapshot_from_lock(
        &self,
        generation: u64,
        lock: &MeshLock,
        modules_dir: &Path,
    ) -> Result<ActivationSnapshot, ModuleManifestError> {
        self.snapshot_from_installed_lock(
            generation,
            lock,
            &RevisionEvidence::default(),
            None,
            |module_id| module_install_path(modules_dir, module_id),
        )
    }

    fn snapshot_from_installed_lock(
        &self,
        generation: u64,
        lock: &MeshLock,
        evidence: &RevisionEvidence,
        previous_path: Option<&Path>,
        installed_path: impl Fn(&str) -> Result<PathBuf, ModuleManifestError>,
    ) -> Result<ActivationSnapshot, ModuleManifestError> {
        if generation == 0 {
            return Err(ModuleManifestError::Validation(
                "activation snapshot generation must be greater than zero".into(),
            ));
        }
        let directory = self.activation_generation_path(generation)?;
        if directory
            .try_exists()
            .map_err(|source| ModuleManifestError::Io {
                path: directory,
                source,
            })?
        {
            // Rollback selects the original evidence, including v1 snapshots.
            let snapshot = self.activation_snapshot(generation)?;
            snapshot.check_lock(lock)?;
            return Ok(snapshot);
        }
        let source_revisions = self.bind_revisions(lock, evidence, previous_path)?;
        let mut modules = std::collections::BTreeMap::new();
        for (module_id, locked) in &lock.modules {
            let id = ModuleId::parse(module_id)?;
            let expected = ContentDigest::parse(&locked.digest)?;
            let stored = {
                let object = self.object_path(&expected)?;
                if object.exists() {
                    self.verify_object(&object, &expected)?;
                    StoredModule {
                        module_id: id.clone(),
                        digest: expected.clone(),
                        path: object,
                    }
                } else {
                    let installed = installed_path(module_id)?;
                    if !installed.is_dir() {
                        return Err(ModuleManifestError::Validation(format!(
                            "locked module {module_id} is missing at {}",
                            installed.display()
                        )));
                    }
                    self.publish(&installed)?
                }
            };
            if stored.digest != expected {
                return Err(ModuleManifestError::Validation(format!(
                    "locked module {module_id} digest {} does not match installed content {}",
                    locked.digest, stored.digest
                )));
            }
            self.verified_activation_module(module_id, &locked.version, &stored.digest)?;
            modules.insert(
                id.as_str().to_string(),
                ActivationModule {
                    digest: stored.digest,
                    version: locked.version.clone(),
                },
            );
        }
        let mut snapshot = ActivationSnapshot::new(generation, modules, lock.composition.clone())?;
        snapshot.source_revisions = source_revisions;
        Ok(snapshot)
    }

    pub(super) fn publish_lock_snapshot(
        &self,
        generation: u64,
        lock: &MeshLock,
        evidence: &RevisionEvidence,
        previous_path: &Path,
        installed_path: impl Fn(&str) -> Result<PathBuf, ModuleManifestError>,
    ) -> Result<(), ModuleManifestError> {
        let snapshot = self.snapshot_from_installed_lock(
            generation,
            lock,
            evidence,
            Some(previous_path),
            installed_path,
        )?;
        self.publish_checked_snapshot(&snapshot)?;
        Ok(())
    }

    /// Publish a local snapshot or re-publish an identical generation.
    /// New repository records require a package transaction with evidence
    /// from a checkout. Deserializing a snapshot cannot create that evidence.
    pub fn publish_snapshot(
        &self,
        snapshot: &ActivationSnapshot,
    ) -> Result<PathBuf, ModuleManifestError> {
        if !snapshot.source_revisions.is_empty()
            && !self
                .activation_generation_path(snapshot.generation)?
                .join(SNAPSHOT_FILE)
                .exists()
        {
            return Err(ModuleManifestError::Validation(
                "new source revisions require a checked package transaction".into(),
            ));
        }
        self.publish_checked_snapshot(snapshot)
    }

    fn publish_checked_snapshot(
        &self,
        snapshot: &ActivationSnapshot,
    ) -> Result<PathBuf, ModuleManifestError> {
        snapshot.validate()?;
        for (module_id, module) in &snapshot.modules {
            self.verified_activation_module(module_id, &module.version, &module.digest)?;
        }

        let generation_dir = self.activation_generation_path(snapshot.generation)?;
        let snapshot_path = generation_dir.join(SNAPSHOT_FILE);
        if snapshot_path.exists() {
            ensure_published_snapshot(&snapshot_path, snapshot)?;
            return Ok(snapshot_path);
        }

        let staging = self.staging_path("activation")?;
        fs::create_dir_all(&staging).map_err(|source| ModuleManifestError::Io {
            path: staging.clone(),
            source,
        })?;
        let content =
            serde_json::to_vec_pretty(snapshot).map_err(|source| ModuleManifestError::Json {
                path: staging.join(SNAPSHOT_FILE),
                source,
            })?;
        if let Err(error) = write_new_file(&staging.join(SNAPSHOT_FILE), &content) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        if let Err(source) = fs::rename(&staging, &generation_dir) {
            let _ = fs::remove_dir_all(&staging);
            if !generation_dir.exists() {
                return Err(ModuleManifestError::Io {
                    path: generation_dir,
                    source,
                });
            }
            // A concurrent publisher won the rename; its snapshot must be ours.
            ensure_published_snapshot(&snapshot_path, snapshot)?;
            return Ok(snapshot_path);
        }
        sync_directory(generation_dir.parent()).map_err(|source| ModuleManifestError::Io {
            path: generation_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| generation_dir.to_path_buf()),
            source,
        })?;
        make_immutable(&generation_dir)?;
        super::validate_regular_file(&snapshot_path, "activation snapshot")?;
        Ok(snapshot_path)
    }

    /// Mark a published generation as the durable active generation.
    pub fn activate_generation(&self, generation: u64) -> Result<(), ModuleManifestError> {
        let snapshot = self.activation_snapshot(generation)?;
        let content = format!("{}\n", snapshot.generation);
        write_atomic(&self.active_generation_path(), content.as_bytes())?;
        super::transaction::maybe_inject_failure("store.activate.after")
    }

    pub fn active_snapshot(&self) -> Result<Option<ActivationSnapshot>, ModuleManifestError> {
        self.active_generation()?
            .map(|generation| self.activation_snapshot(generation))
            .transpose()
    }

    fn active_generation(&self) -> Result<Option<u64>, ModuleManifestError> {
        let path = self.active_generation_path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(ModuleManifestError::Io { path, source }),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ModuleManifestError::Validation(format!(
                "active module generation {} must be a regular, non-symlink file",
                path.display()
            )));
        }
        let content = fs::read_to_string(&path).map_err(|source| ModuleManifestError::Io {
            path: path.clone(),
            source,
        })?;
        let generation = content.trim().parse::<u64>().map_err(|_| {
            ModuleManifestError::Validation(format!(
                "active module generation in {} is not numeric",
                self.active_generation_path().display()
            ))
        })?;
        Ok(Some(generation))
    }

    /// Resolve the immutable object directories named by the active
    /// generation. A missing pointer means the installation predates the
    /// store and should use its legacy editable discovery path.
    pub fn active_module_dirs(&self) -> Result<Option<Vec<PathBuf>>, ModuleManifestError> {
        let Some(snapshot) = self.pinned_active_snapshot()? else {
            return Ok(None);
        };
        snapshot
            .modules
            .values()
            .map(|module| self.object(&module.digest))
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    pub fn activation_snapshot(
        &self,
        generation: u64,
    ) -> Result<ActivationSnapshot, ModuleManifestError> {
        let snapshot = self.snapshot_metadata(generation)?;
        for (module_id, module) in &snapshot.modules {
            self.verified_activation_module(module_id, &module.version, &module.digest)?;
        }
        Ok(snapshot)
    }

    fn snapshot_metadata(
        &self,
        generation: u64,
    ) -> Result<ActivationSnapshot, ModuleManifestError> {
        let path = self
            .activation_generation_path(generation)?
            .join(SNAPSHOT_FILE);
        super::validate_regular_file(&path, "activation snapshot")?;
        let content = fs::read_to_string(&path).map_err(|source| ModuleManifestError::Io {
            path: path.clone(),
            source,
        })?;
        let snapshot: ActivationSnapshot =
            serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
                path: path.clone(),
                source,
            })?;
        snapshot.validate()?;
        if snapshot.generation != generation {
            return Err(ModuleManifestError::Validation(format!(
                "activation generation {generation} contains snapshot generation {}",
                snapshot.generation
            )));
        }
        Ok(snapshot)
    }

    /// Materialize a snapshot into a new read-only module directory. The
    /// caller owns the directory lifecycle; this method never removes an
    /// existing path.
    pub fn materialize_snapshot(
        &self,
        snapshot: &ActivationSnapshot,
        destination: &Path,
    ) -> Result<(), ModuleManifestError> {
        snapshot.validate()?;
        for (module_id, module) in &snapshot.modules {
            self.verified_activation_module(module_id, &module.version, &module.digest)?;
        }
        if destination.exists() {
            return Err(ModuleManifestError::Validation(format!(
                "activation materialization destination {} already exists",
                destination.display()
            )));
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|source| ModuleManifestError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        fs::create_dir_all(destination).map_err(|source| ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source,
        })?;
        for (module_id, module) in &snapshot.modules {
            let source = self.object(&module.digest)?;
            let module_id = ModuleId::parse(module_id)?;
            let target = super::contained_path(
                destination,
                module_id.relative_path(),
                "activation module path",
            )?;
            copy_tree(&source, &target)?;
        }
        make_immutable(destination)?;
        Ok(())
    }

    fn verified_activation_module(
        &self,
        module_id: &str,
        version: &str,
        digest: &ContentDigest,
    ) -> Result<PathBuf, ModuleManifestError> {
        let path = self.object(digest)?;
        let manifest = ModuleManifest::from_path(&path.join("module.json"))?;
        if manifest.name != module_id || manifest.version != version {
            return Err(ModuleManifestError::Validation(format!(
                "activation module {module_id} {version} does not match stored manifest {} {} at {digest}",
                manifest.name, manifest.version
            )));
        }
        Ok(path)
    }

    fn ensure_layout(&self) -> Result<(), ModuleManifestError> {
        ensure_real_directory(
            &self.root.join(OBJECTS_DIR),
            "module store objects directory",
        )?;
        ensure_real_directory(
            &self.root.join(format!("{OBJECTS_DIR}/{SHA256_DIR}")),
            "module store object index",
        )?;
        ensure_real_directory(
            &self.root.join(ACTIVATIONS_DIR),
            "module store activations directory",
        )?;
        ensure_real_directory(
            &self.root.join(STAGING_DIR),
            "module store staging directory",
        )?;
        Ok(())
    }

    fn object_path(&self, digest: &ContentDigest) -> Result<PathBuf, ModuleManifestError> {
        super::contained_path(
            &self.root.join(format!("{OBJECTS_DIR}/{SHA256_DIR}")),
            digest.hex(),
            "module object path",
        )
    }

    pub(super) fn has_published_generation(
        root: &Path,
        generation: u64,
    ) -> Result<bool, ModuleManifestError> {
        let path = root.join(ACTIVATIONS_DIR).join(generation.to_string());
        super::validate_no_symlink_path(&path, "activation generation")?;
        path.try_exists()
            .map_err(|source| ModuleManifestError::Io { path, source })
    }

    /// Published snapshots reserve their numbers even if the transaction
    /// failed before it could switch the active pointer.
    pub(super) fn latest_published_generation(root: &Path) -> Result<u64, ModuleManifestError> {
        let path = root.join(ACTIVATIONS_DIR);
        super::validate_no_symlink_path(&path, "activation history")?;
        let io = |source| ModuleManifestError::Io {
            path: path.clone(),
            source,
        };
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(io(error)),
        };
        let mut latest = 0;
        for entry in entries {
            let entry = entry.map_err(io)?;
            let name = entry.file_name();
            let Some(number) = name.to_str().and_then(|name| name.parse::<u64>().ok()) else {
                continue;
            };
            if name != number.to_string().as_str() {
                continue;
            }
            if !entry.file_type().map_err(io)?.is_dir() {
                return Err(ModuleManifestError::Validation(format!(
                    "activation generation {} must be a real directory",
                    entry.path().display()
                )));
            }
            latest = latest.max(number);
        }
        Ok(latest)
    }

    fn activation_generation_path(&self, generation: u64) -> Result<PathBuf, ModuleManifestError> {
        if generation == 0 {
            return Err(ModuleManifestError::Validation(
                "activation snapshot generation must be greater than zero".into(),
            ));
        }
        super::contained_path(
            &self.root.join(ACTIVATIONS_DIR),
            &generation.to_string(),
            "activation generation path",
        )
    }

    fn active_generation_path(&self) -> PathBuf {
        self.root.join(ACTIVE_GENERATION)
    }

    fn staging_path(&self, label: &str) -> Result<PathBuf, ModuleManifestError> {
        // The sequence keeps two threads that read the same clock tick apart;
        // sharing a staging directory let one publisher delete the other's files.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = format!(
            "{label}-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        super::contained_path(
            &self.root.join(STAGING_DIR),
            &name,
            "module store staging path",
        )
    }

    fn verify_object(
        &self,
        object: &Path,
        digest: &ContentDigest,
    ) -> Result<(), ModuleManifestError> {
        super::validate_module_tree(object)?;
        let actual = ContentDigest::parse(&module_tree_digest(object)?)?;
        if actual != *digest {
            return Err(ModuleManifestError::Validation(format!(
                "module object {} has digest {}, expected {}",
                object.display(),
                actual,
                digest
            )));
        }
        Ok(())
    }
}

/// The result of publishing a module tree into [`ModuleStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredModule {
    pub module_id: ModuleId,
    pub digest: ContentDigest,
    pub path: PathBuf,
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), ModuleManifestError> {
    let metadata =
        fs::symlink_metadata(source).map_err(|source_error| ModuleManifestError::Io {
            path: source.to_path_buf(),
            source: source_error,
        })?;
    if metadata.file_type().is_symlink() {
        return Err(ModuleManifestError::Validation(format!(
            "module store source {} must not contain symlinks",
            source.display()
        )));
    }
    if !metadata.is_dir() {
        return Err(ModuleManifestError::Validation(format!(
            "module store source {} must be a directory",
            source.display()
        )));
    }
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
        let name = entry.file_name();
        if matches!(name.to_str(), Some(".git" | "node_modules" | "target")) {
            continue;
        }
        let child_source = entry.path();
        let child_destination = destination.join(&name);
        let metadata = fs::symlink_metadata(&child_source).map_err(|source_error| {
            ModuleManifestError::Io {
                path: child_source.clone(),
                source: source_error,
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(ModuleManifestError::Validation(format!(
                "module store source {} contains unsupported symlink",
                child_source.display()
            )));
        }
        if metadata.is_dir() {
            copy_tree(&child_source, &child_destination)?;
        } else if metadata.is_file() {
            fs::copy(&child_source, &child_destination).map_err(|source_error| {
                ModuleManifestError::Io {
                    path: child_destination.clone(),
                    source: source_error,
                }
            })?;
            std::fs::File::open(&child_destination)
                .and_then(|file| file.sync_all())
                .map_err(|source_error| ModuleManifestError::Io {
                    path: child_destination.clone(),
                    source: source_error,
                })?;
            fs::set_permissions(&child_destination, metadata.permissions()).map_err(
                |source_error| ModuleManifestError::Io {
                    path: child_destination,
                    source: source_error,
                },
            )?;
        } else {
            return Err(ModuleManifestError::Validation(format!(
                "module store source {} contains unsupported file type",
                child_source.display()
            )));
        }
    }
    fs::set_permissions(destination, metadata.permissions()).map_err(|source_error| {
        ModuleManifestError::Io {
            path: destination.to_path_buf(),
            source: source_error,
        }
    })?;
    sync_directory(Some(destination)).map_err(|source| ModuleManifestError::Io {
        path: destination.to_path_buf(),
        source,
    })?;
    Ok(())
}

fn ensure_real_directory(path: &Path, label: &str) -> Result<(), ModuleManifestError> {
    super::validate_no_symlink_path(path, label)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            Err(ModuleManifestError::Validation(format!(
                "{label} {} must be a real directory",
                path.display()
            )))
        }
        Ok(_) => super::validate_no_symlink_path(path, label),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|source| ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            super::validate_no_symlink_path(path, label)
        }
        Err(source) => Err(ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn make_immutable(path: &Path) -> Result<(), ModuleManifestError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() {
        return Err(ModuleManifestError::Validation(format!(
            "immutable module path {} must not be a symlink",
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
            make_immutable(&entry.path())?;
        }
    }
    let mut permissions = metadata.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).map_err(|source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Fails unless the snapshot already published at `snapshot_path` is exactly
/// `snapshot`: a generation's snapshot is immutable history.
fn ensure_published_snapshot(
    snapshot_path: &Path,
    snapshot: &ActivationSnapshot,
) -> Result<(), ModuleManifestError> {
    super::validate_regular_file(snapshot_path, "activation snapshot")?;
    let content = fs::read_to_string(snapshot_path).map_err(|source| ModuleManifestError::Io {
        path: snapshot_path.to_path_buf(),
        source,
    })?;
    let existing: ActivationSnapshot =
        serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
            path: snapshot_path.to_path_buf(),
            source,
        })?;
    existing.validate()?;
    if existing != *snapshot {
        return Err(ModuleManifestError::Validation(format!(
            "activation generation {} is immutable and already contains a different snapshot",
            snapshot.generation
        )));
    }
    Ok(())
}

fn write_new_file(path: &Path, content: &[u8]) -> Result<(), ModuleManifestError> {
    super::transaction::maybe_inject_failure("store.write.before")?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(content)
        .map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    file.sync_all().map_err(|source| ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    super::transaction::maybe_inject_failure("store.write.after")
}

fn write_atomic(path: &Path, content: &[u8]) -> Result<(), ModuleManifestError> {
    super::validate_no_symlink_path(path, "module store write target")?;
    super::transaction::maybe_inject_failure("store.write.before")?;
    let (temporary, mut file) = match create_unique_temporary(path) {
        Ok(created) => created,
        Err(source) => {
            return Err(ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let result = (|| {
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
    super::transaction::maybe_inject_failure("store.write.after")
}

/// Creates a fresh sibling of `path` for an atomic replace. `O_EXCL` with
/// `O_NOFOLLOW` never opens a planted file or symlink, and the per-call
/// counter keeps concurrent writers in one process on distinct names.
fn create_unique_temporary(path: &Path) -> std::io::Result<(std::path::PathBuf, fs::File)> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut last_error = None;
    for _ in 0..16 {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos());
        let temporary = path.with_extension(format!(
            "tmp-{}-{}-{nonce:08x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::from(std::io::ErrorKind::AlreadyExists)))
}

fn sync_directory(path: Option<&Path>) -> std::io::Result<()> {
    let Some(path) = path else { return Ok(()) };
    std::fs::File::open(path)?.sync_all()
}

#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct ContentDigest(String);

impl std::fmt::Display for ContentDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl ContentDigest {
    pub fn parse(value: &str) -> Result<Self, ModuleManifestError> {
        let Some(hex) = value.strip_prefix("sha256:") else {
            return Err(ModuleManifestError::Validation(format!(
                "content digest '{value}' must use the sha256:<hex> form"
            )));
        };
        if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ModuleManifestError::Validation(format!(
                "content digest '{value}' must contain exactly 64 hexadecimal characters"
            )));
        }
        Ok(Self(value.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn hex(&self) -> &str {
        &self.0[7..]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActivationModule {
    pub digest: ContentDigest,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActivationSnapshot {
    pub schema_version: u32,
    pub generation: u64,
    pub modules: std::collections::BTreeMap<String, ActivationModule>,
    pub composition: Option<super::LockedComposition>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    source_revisions: std::collections::BTreeMap<String, revisions::SourceRevision>,
}

impl ActivationSnapshot {
    pub fn new(
        generation: u64,
        modules: std::collections::BTreeMap<String, ActivationModule>,
        composition: Option<super::LockedComposition>,
    ) -> Result<Self, ModuleManifestError> {
        let snapshot = Self {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            generation,
            modules,
            composition,
            source_revisions: Default::default(),
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub fn validate(&self) -> Result<(), ModuleManifestError> {
        if !matches!(self.schema_version, 1 | SNAPSHOT_SCHEMA_VERSION) {
            return Err(ModuleManifestError::Validation(format!(
                "unsupported activation snapshot schemaVersion {}; supported versions are 1 and {SNAPSHOT_SCHEMA_VERSION}",
                self.schema_version
            )));
        }
        self.validate_revisions()?;
        if self.generation == 0 {
            return Err(ModuleManifestError::Validation(
                "activation snapshot generation must be greater than zero".into(),
            ));
        }
        for (module_id, module) in &self.modules {
            ModuleId::parse(module_id)?;
            ContentDigest::parse(module.digest.as_str())?;
            if module.version.trim().is_empty() {
                return Err(ModuleManifestError::Validation(format!(
                    "activation snapshot module {} has an empty version",
                    module_id.as_str()
                )));
            }
        }
        if let Some(composition) = &self.composition {
            ModuleId::parse(&composition.module)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    mod collect;
    mod revisions;
    use super::*;
    use std::collections::BTreeMap;

    /// Read-only snapshots cannot be removed by `remove_dir_all`, so make the
    /// tree writable before deleting it.
    fn remove_snapshot_tree(root: &Path) {
        fn make_writable(path: &Path) {
            if let Ok(metadata) = fs::symlink_metadata(path) {
                let mut permissions = metadata.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                let _ = fs::set_permissions(path, permissions);
                if metadata.is_dir() {
                    if let Ok(entries) = fs::read_dir(path) {
                        for entry in entries.flatten() {
                            make_writable(&entry.path());
                        }
                    }
                }
            }
        }
        make_writable(root);
        fs::remove_dir_all(root).unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "mesh-content-store-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        // A process with the same id may have left one behind.
        if path.exists() {
            remove_snapshot_tree(&path);
        }
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn atomic_writes_never_follow_a_planted_temporary_symlink() {
        let root = temp_dir("planted-temporary");
        let target = root.join("active");
        let victim = root.join("victim");
        fs::write(&victim, b"untouched").unwrap();
        let predictable = target.with_extension(format!("tmp-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &predictable).unwrap();

        let writers: Vec<_> = (0..8)
            .map(|index| {
                let target = target.clone();
                std::thread::spawn(move || {
                    write_atomic(&target, format!("generation-{index}").as_bytes()).unwrap()
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }

        assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        assert!(fs::read_to_string(&target).unwrap().starts_with("generation-"));
        let leftovers: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| *path != target && *path != victim && *path != predictable)
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        fs::remove_dir_all(root).unwrap();
    }

    fn module(root: &Path, body: &str) {
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("module.json"),
            r#"{"name":"@me/example","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"src/main.mesh"}}"#,
        )
        .unwrap();
        fs::write(root.join("src/main.mesh"), body).unwrap();
    }

    #[test]
    fn content_addressed_objects_are_reused_and_read_only() {
        let root = temp_dir("objects");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = ModuleStore::new(root.join("store")).unwrap();

        let first = store.publish(&source).unwrap();
        let second = store.publish(&source).unwrap();
        assert_eq!(first, second);
        assert!(first.path.join("module.json").is_file());
        assert!(fs::metadata(&first.path).unwrap().permissions().readonly());
        assert_eq!(store.object(&first.digest).unwrap(), first.path);

        remove_snapshot_tree(&root);
    }

    #[test]
    fn commits_skip_old_lock_archives_and_unactivated_snapshots() {
        let root = temp_dir("activation-gaps");
        let store = ModuleStore::new(root.join(".mesh-store")).unwrap();
        let modules = root.join("modules");
        let path = root.join("mesh.lock");
        let history = root.join("lock-history");
        let mut legacy = MeshLock::new();
        legacy.generation = 8;
        legacy.save_exact(&path).unwrap();
        MeshLock::archive(&path, &history).unwrap();
        fs::write(history.join("mesh-919.backup"), "unrelated").unwrap();
        let mut selected = MeshLock::new();
        selected.generation = 1;
        selected
            .save_exact_with_store(&path, &modules, store.root())
            .unwrap();
        selected
            .save_with_store(&path, &modules, store.root())
            .unwrap();
        assert_eq!(selected.generation, 9);
        assert_eq!(store.active_snapshot().unwrap().unwrap().generation, 9);
        assert_eq!(
            MeshLock::from_path(&history.join("mesh-8.lock")).unwrap(),
            legacy
        );

        let pending = ActivationSnapshot::new(15, BTreeMap::new(), None).unwrap();
        store.publish_snapshot(&pending).unwrap();
        assert_eq!(store.active_snapshot().unwrap().unwrap().generation, 9);
        selected
            .save_with_store(&path, &modules, store.root())
            .unwrap();
        assert_eq!(selected.generation, 16);
        assert_eq!(store.activation_snapshot(15).unwrap(), pending);
        assert_eq!(store.active_snapshot().unwrap().unwrap().generation, 16);
        remove_snapshot_tree(&root);
    }

    #[test]
    fn invalid_or_exhausted_activation_history_preserves_the_active_lock() {
        let root = temp_dir("activation-invalid");
        let store = ModuleStore::new(root.join(".mesh-store")).unwrap();
        let modules = root.join("modules");
        let path = root.join("mesh.lock");
        let mut lock = MeshLock::new();
        lock.save_with_store(&path, &modules, store.root()).unwrap();
        let before = fs::read(&path).unwrap();
        let link = store.root().join(ACTIVATIONS_DIR).join("2");
        std::os::unix::fs::symlink(store.root().join(ACTIVATIONS_DIR).join("1"), &link).unwrap();
        let reason = lock
            .save_with_store(&path, &modules, store.root())
            .unwrap_err()
            .to_string();
        assert!(reason.contains("real directory"), "{reason}");
        fs::remove_file(link).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);

        let last = ActivationSnapshot::new(u64::MAX, BTreeMap::new(), None).unwrap();
        store.publish_snapshot(&last).unwrap();
        let reason = lock
            .save_with_store(&path, &modules, store.root())
            .unwrap_err()
            .to_string();
        assert!(reason.contains("generation overflow"), "{reason}");
        assert_eq!(lock.generation, 1);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(store.active_snapshot().unwrap().unwrap().generation, 1);
        assert_eq!(store.activation_snapshot(u64::MAX).unwrap(), last);
        remove_snapshot_tree(&root);
    }

    #[test]
    fn snapshots_are_generation_stamped_and_immutable() {
        let root = temp_dir("snapshots");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = ModuleStore::new(root.join("store")).unwrap();
        let stored = store.publish(&source).unwrap();
        let snapshot = ActivationSnapshot::new(
            7,
            BTreeMap::from([(
                stored.module_id.as_str().to_string(),
                ActivationModule {
                    digest: stored.digest.clone(),
                    version: "1.0.0".into(),
                },
            )]),
            None,
        )
        .unwrap();

        let path = store.publish_snapshot(&snapshot).unwrap();
        assert_eq!(store.activation_snapshot(7).unwrap(), snapshot);
        store.activate_generation(7).unwrap();
        assert_eq!(store.active_snapshot().unwrap(), Some(snapshot.clone()));
        assert!(fs::metadata(path).unwrap().permissions().readonly());

        let changed = ActivationSnapshot::new(7, BTreeMap::new(), None).unwrap();
        assert!(store.publish_snapshot(&changed).is_err());
        remove_snapshot_tree(&root);
    }

    #[test]
    fn concurrent_publishers_of_one_generation_agree_on_its_snapshot() {
        let root = temp_dir("snapshot-race");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = std::sync::Arc::new(ModuleStore::new(root.join("store")).unwrap());
        let stored = store.publish(&source).unwrap();
        let with_module = |generation| {
            ActivationSnapshot::new(
                generation,
                BTreeMap::from([(
                    stored.module_id.as_str().to_string(),
                    ActivationModule {
                        digest: stored.digest.clone(),
                        version: "1.0.0".into(),
                    },
                )]),
                None,
            )
            .unwrap()
        };

        for generation in 1..=24 {
            let candidates = if generation % 2 == 0 {
                [with_module(generation), with_module(generation)]
            } else {
                [
                    with_module(generation),
                    ActivationSnapshot::new(generation, BTreeMap::new(), None).unwrap(),
                ]
            };
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let results = candidates
                .clone()
                .map(|snapshot| {
                    let store = std::sync::Arc::clone(&store);
                    let barrier = std::sync::Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        store.publish_snapshot(&snapshot).is_ok()
                    })
                })
                .map(|thread| thread.join().unwrap());
            let published = store.activation_snapshot(generation).unwrap();
            if candidates[0] == candidates[1] {
                assert_eq!(results, [true, true], "generation {generation}");
            } else {
                assert_eq!(
                    results.iter().filter(|ok| **ok).count(),
                    1,
                    "generation {generation}: {results:?}"
                );
                let winner = if results[0] { &candidates[0] } else { &candidates[1] };
                assert_eq!(&published, winner, "generation {generation}");
            }
        }
        remove_snapshot_tree(&root);
    }

    #[test]
    fn activation_rejects_content_under_a_different_module_identity() {
        let root = temp_dir("activation-identity");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = ModuleStore::new(root.join("store")).unwrap();
        let stored = store.publish(&source).unwrap();
        let valid = ActivationSnapshot::new(
            1,
            BTreeMap::from([(
                "@me/example".into(),
                ActivationModule {
                    digest: stored.digest.clone(),
                    version: "1.0.0".into(),
                },
            )]),
            None,
        )
        .unwrap();
        store.publish_snapshot(&valid).unwrap();
        store.activate_generation(1).unwrap();

        for (index, (module_id, version)) in [("@me/other", "1.0.0"), ("@me/example", "2.0.0")]
            .into_iter()
            .enumerate()
        {
            let snapshot = ActivationSnapshot::new(
                index as u64 + 2,
                BTreeMap::from([(
                    module_id.into(),
                    ActivationModule {
                        digest: stored.digest.clone(),
                        version: version.into(),
                    },
                )]),
                None,
            )
            .unwrap();
            let error = store.publish_snapshot(&snapshot).unwrap_err();
            assert!(error.to_string().contains("does not match stored manifest"));
            assert!(
                !store
                    .activation_generation_path(snapshot.generation)
                    .unwrap()
                    .exists()
            );
            let destination = root.join(format!("materialized-{index}"));
            assert!(store.materialize_snapshot(&snapshot, &destination).is_err());
            assert!(!destination.exists());
            assert_eq!(store.active_snapshot().unwrap(), Some(valid.clone()));
        }
        remove_snapshot_tree(&root);
    }

    #[test]
    fn lock_snapshot_rejects_a_stored_object_with_mismatched_identity() {
        let root = temp_dir("lock-identity");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = ModuleStore::new(root.join("store")).unwrap();
        let stored = store.publish(&source).unwrap();
        for (module_id, version) in [("@me/other", "1.0.0"), ("@me/example", "2.0.0")] {
            let mut lock = MeshLock::new();
            lock.modules.insert(
                module_id.into(),
                super::super::LockedModule {
                    version: version.into(),
                    source: super::super::ModuleSource::Path {
                        path: "source".into(),
                    },
                    revision: None,
                    digest: stored.digest.to_string(),
                    trust: Default::default(),
                    signature: None,
                    dependencies: Default::default(),
                    requested_by: Default::default(),
                },
            );
            let error = store
                .snapshot_from_lock(1, &lock, &root.join("missing-modules"))
                .unwrap_err();
            assert!(error.to_string().contains("does not match stored manifest"));
        }
        remove_snapshot_tree(&root);
    }

    #[test]
    fn activation_rejects_mismatched_identity_in_an_existing_snapshot() {
        let root = temp_dir("existing-snapshot-identity");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = ModuleStore::new(root.join("store")).unwrap();
        let stored = store.publish(&source).unwrap();
        let valid = ActivationSnapshot::new(
            1,
            BTreeMap::from([(
                "@me/example".into(),
                ActivationModule {
                    digest: stored.digest.clone(),
                    version: "1.0.0".into(),
                },
            )]),
            None,
        )
        .unwrap();
        store.publish_snapshot(&valid).unwrap();
        store.activate_generation(1).unwrap();
        let mut forged = valid.clone();
        forged.generation = 2;
        let module = forged.modules.remove("@me/example").unwrap();
        forged.modules.insert("@me/other".into(), module);
        let path = store.activation_generation_path(2).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join(SNAPSHOT_FILE),
            serde_json::to_vec(&forged).unwrap(),
        )
        .unwrap();
        assert!(
            store
                .activate_generation(2)
                .unwrap_err()
                .to_string()
                .contains("does not match stored manifest")
        );
        assert_eq!(store.active_snapshot().unwrap(), Some(valid));
        remove_snapshot_tree(&root);
    }

    #[cfg(unix)]
    #[test]
    fn active_generation_rejects_symlink_before_reading_the_pointer() {
        let root = temp_dir("active-generation-symlink");
        let store = ModuleStore::new(root.join("store")).unwrap();
        let outside = root.join("outside-generation");
        fs::write(&outside, "7\n").unwrap();
        std::os::unix::fs::symlink(&outside, store.root().join(ACTIVE_GENERATION)).unwrap();

        let error = store.active_snapshot().unwrap_err();

        assert!(error.to_string().contains("symlink"));
        remove_snapshot_tree(&root);
    }

    #[test]
    fn materialized_snapshot_is_contained_and_read_only() {
        let root = temp_dir("materialize");
        let source = root.join("source");
        module(&source, "<template><box/></template>");
        let store = ModuleStore::new(root.join("store")).unwrap();
        let stored = store.publish(&source).unwrap();
        let snapshot = ActivationSnapshot::new(
            1,
            BTreeMap::from([(
                stored.module_id.as_str().to_string(),
                ActivationModule {
                    digest: stored.digest,
                    version: "1.0.0".into(),
                },
            )]),
            None,
        )
        .unwrap();
        let destination = root.join("activation");
        store.materialize_snapshot(&snapshot, &destination).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join("me/example/module.json")).unwrap(),
            fs::read_to_string(source.join("module.json")).unwrap()
        );
        assert!(fs::metadata(destination).unwrap().permissions().readonly());
        remove_snapshot_tree(&root);
    }

    #[test]
    fn malformed_digests_are_rejected_before_path_use() {
        for value in ["deadbeef", "sha256:deadbeef", "sha256:GG"] {
            assert!(ContentDigest::parse(value).is_err(), "accepted {value}");
        }
    }

    #[test]
    fn lock_commit_publishes_and_activates_the_matching_generation() {
        let root = temp_dir("lock-generation");
        let modules_dir = root.join("modules").join("me/example");
        module(&modules_dir, "<template><box/></template>");
        let digest = module_tree_digest(&modules_dir).unwrap();
        let mut lock = MeshLock::new();
        lock.modules.insert(
            "@me/example".into(),
            super::super::LockedModule {
                version: "1.0.0".into(),
                source: super::super::ModuleSource::Path {
                    path: "modules/me/example".into(),
                },
                revision: None,
                digest,
                trust: Default::default(),
                signature: None,
                dependencies: Default::default(),
                requested_by: Default::default(),
            },
        );

        let lock_path = root.join("mesh.lock");
        let store_root = root.join(".mesh-store");
        lock.save_with_store(&lock_path, &root.join("modules"), &store_root)
            .unwrap();

        let store = ModuleStore::new(store_root).unwrap();
        let active = store.active_snapshot().unwrap().unwrap();
        assert_eq!(active.generation, 1);
        assert!(active.modules.contains_key("@me/example"));
        assert_eq!(MeshLock::from_path(&lock_path).unwrap().generation, 1);

        remove_snapshot_tree(&root);
    }
}

//! `mesh.lock` — what is installed, where it came from, and whether the user
//! has edited it since.
//!
//! The lock is graph state, not a CLI concern: update and rollback are
//! transactions over it, so it lives beside the manifest and profile types.
//!
//! Three fields carry the weight the previous git-provenance-only file could
//! not:
//!
//! - `digest` answers *"has the user edited this module?"*. Installed source is
//!   directly editable and updates promise to preserve edits
//!   ([`02-installation`](../../../../../docs/spec/02-installation.md) §1);
//!   without a content hash that promise is unenforceable.
//! - `version` gives update semantics. A git revision is reproducible but you
//!   cannot ask "is there a compatible newer release" from a commit.
//! - `requested_by` makes uninstall safe and explains version conflicts.

use super::{
    MODULE_SIGNATURE_FILE, ModuleId, ModuleKind, ModuleManifest, ModuleManifestError,
    SignedProvenance, TrustTier, atomic_write, dependency_spec_to_string, resolve_closure,
    validate_regular_file,
};
use mesh_core_service::{parse_contract_version, parse_version_req};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Version 4 groups modules that share one distribution source.
pub const LOCK_SCHEMA_VERSION: u32 = 4;
const LEGACY_LOCK_SCHEMA_VERSION: u32 = 2;

/// Directories never part of a module's content identity.
const DIGEST_EXCLUDED_DIRS: [&str; 3] = [".git", "node_modules", "target"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeshLock {
    #[serde(default = "default_lock_schema_version")]
    pub schema_version: u32,
    /// The selected revision. Rollback may select an older ID. Each new
    /// commit receives an ID above all retained revisions.
    #[serde(default)]
    pub generation: u64,
    /// The composition this lock was resolved for, when one is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<LockedComposition>,
    #[serde(default)]
    pub modules: BTreeMap<String, LockedModule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bundles: BTreeMap<String, super::LockedBundle>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockedComposition {
    pub module: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockedModule {
    pub version: String,
    pub source: ModuleSource,
    /// Resolved git revision, when the source is a repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// `sha256:<hex>` over the installed tree at install time.
    pub digest: String,
    /// Provenance classification selected by the package source.
    #[serde(default)]
    pub trust: TrustTier,
    /// Optional detached signature metadata for a verified provenance record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignedProvenance>,
    /// Direct module dependency requirements from the normalized manifest.
    /// BTreeMap keeps the serialized lock deterministic across discovery order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: BTreeMap<String, String>,
    /// Module ids that required this one; empty means the user asked directly.
    #[serde(default)]
    pub requested_by: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ModuleSource {
    Path {
        path: String,
    },
    Git {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference: Option<String>,
    },
    /// A version published in a registry index. The locked revision and
    /// digest say which one.
    Registry {
        registry: String,
        repository: String,
        /// The module's directory in the repository; empty for its root.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        path: String,
    },
}

impl ModuleSource {
    /// Whether the tree came from somebody else's repository.
    pub fn is_remote(&self) -> bool {
        !matches!(self, Self::Path { .. })
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Path { path } => path.clone(),
            Self::Git {
                url,
                reference: Some(reference),
            } => format!("{url}#{reference}"),
            Self::Git { url, .. } => url.clone(),
            Self::Registry {
                repository, path, ..
            } if path.is_empty() => repository.clone(),
            Self::Registry {
                repository, path, ..
            } => format!("{repository} ({path})"),
        }
    }
}

fn default_lock_schema_version() -> u32 {
    LOCK_SCHEMA_VERSION
}

fn validate_locked_version(
    kind: &str,
    module_id: &str,
    version: &str,
) -> Result<(), ModuleManifestError> {
    if parse_contract_version(version).is_none() {
        return Err(ModuleManifestError::Validation(format!(
            "mesh.lock {kind} '{module_id}' has invalid semantic version '{version}'"
        )));
    }
    Ok(())
}

impl Default for MeshLock {
    fn default() -> Self {
        Self {
            schema_version: LOCK_SCHEMA_VERSION,
            generation: 0,
            composition: None,
            modules: BTreeMap::new(),
            bundles: BTreeMap::new(),
        }
    }
}

impl MeshLock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add or replace one installed module using the same provenance and
    /// dependency bookkeeping for every package client.
    pub fn upsert_module(
        &mut self,
        manifest: &ModuleManifest,
        installed_at: &Path,
        source: &ModuleSource,
        revision: Option<&str>,
        installed_manifests: &[ModuleManifest],
        activate_composition: bool,
    ) -> Result<(), ModuleManifestError> {
        super::check_installable_module_id(&manifest.name)
            .map_err(ModuleManifestError::Validation)?;
        let digest = module_tree_digest(installed_at)?;
        let signature = super::load_module_signature(installed_at)?;
        let trust = if signature.is_some() {
            TrustTier::Verified
        } else {
            TrustTier::for_source(source.is_remote())
        };
        self.modules.insert(
            manifest.name.clone(),
            LockedModule {
                version: manifest.version.clone(),
                source: source.clone(),
                revision: revision.map(str::to_owned),
                digest,
                trust,
                signature,
                dependencies: Default::default(),
                requested_by: Default::default(),
            },
        );
        if activate_composition && manifest.mesh.kind == ModuleKind::Composition {
            self.composition = Some(LockedComposition {
                module: manifest.name.clone(),
                version: manifest.version.clone(),
            });
        }
        // Callers normally pass the post-install graph, but keeping the
        // module being upserted in this set makes the lock authoritative even
        // when a package client supplies the pre-install inventory.
        let mut manifests = installed_manifests
            .iter()
            .filter(|installed| installed.name != manifest.name)
            .collect::<Vec<_>>();
        manifests.push(manifest);
        self.refresh_metadata(manifests);
        Ok(())
    }

    /// Recompute lock provenance from the installed module set.
    ///
    /// Installers historically inserted every entry with an empty
    /// `requestedBy`, which made a dependency look directly removable. The
    /// installed manifests are the authoritative dependency closure, so keep
    /// the lock's uninstall guard synchronized with that graph after each
    /// package transaction.
    pub fn refresh_requested_by<'a>(
        &mut self,
        manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    ) {
        let manifests = manifests.into_iter().collect::<Vec<_>>();
        let roots = manifests
            .iter()
            .map(|manifest| manifest.name.as_str())
            .collect::<Vec<_>>();
        let resolution = resolve_closure(roots, manifests.iter().copied());
        for (module_id, entry) in &mut self.modules {
            entry.requested_by = resolution
                .modules
                .get(module_id)
                .map(|module| module.requirements.keys().cloned().collect())
                .unwrap_or_default();
        }
    }

    pub fn from_path(path: &Path) -> Result<Self, ModuleManifestError> {
        validate_regular_file(path, "mesh.lock")?;
        let content = fs::read_to_string(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut document: serde_json::Value =
            serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        migrate_lock_document(&mut document, path)?;
        let lock: Self =
            serde_json::from_value(document).map_err(|source| ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        lock.validate()?;
        Ok(lock)
    }

    pub fn load_or_default(path: &Path) -> Result<Self, ModuleManifestError> {
        if fs::symlink_metadata(path)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(ModuleManifestError::Validation(format!(
                "mesh.lock {} must not be a symlink",
                path.display()
            )));
        }
        if path.exists() {
            Self::from_path(path)
        } else {
            Ok(Self::new())
        }
    }

    pub fn validate(&self) -> Result<(), ModuleManifestError> {
        if self.schema_version != LOCK_SCHEMA_VERSION {
            return Err(ModuleManifestError::Validation(format!(
                "unsupported mesh.lock schemaVersion {}; supported version is {LOCK_SCHEMA_VERSION}",
                self.schema_version
            )));
        }
        self.validate_bundles()?;
        if let Some(composition) = &self.composition {
            ModuleId::parse(&composition.module)?;
            validate_locked_version("composition", &composition.module, &composition.version)?;
            let Some(entry) = self.modules.get(&composition.module) else {
                return Err(ModuleManifestError::Validation(format!(
                    "mesh.lock composition '{}' is not present in modules",
                    composition.module
                )));
            };
            if entry.version != composition.version {
                return Err(ModuleManifestError::Validation(format!(
                    "mesh.lock composition '{}' records version {}, but its module entry is {}",
                    composition.module, composition.version, entry.version
                )));
            }
        }
        for (module_id, entry) in &self.modules {
            ModuleId::parse(module_id).map_err(|_| {
                ModuleManifestError::Validation(format!(
                    "mesh.lock entry '{module_id}' must be a module id such as @scope/name"
                ))
            })?;
            validate_locked_version("module", module_id, &entry.version)?;
            for requester in &entry.requested_by {
                ModuleId::parse(requester)?;
            }
            for dependency_id in entry.dependencies.keys() {
                ModuleId::parse(dependency_id)?;
            }
            for (dependency_id, requirement) in &entry.dependencies {
                if parse_version_req(requirement).is_none() {
                    return Err(ModuleManifestError::Validation(format!(
                        "mesh.lock entry '{module_id}' dependency '{dependency_id}' has invalid version range '{requirement}'"
                    )));
                }
            }
            if !entry.digest.starts_with("sha256:") {
                return Err(ModuleManifestError::Validation(format!(
                    "mesh.lock entry '{module_id}' has a digest without its algorithm prefix"
                )));
            }
            if let Some(signature) = &entry.signature {
                signature.validate().map_err(|message| {
                    ModuleManifestError::Validation(format!(
                        "mesh.lock entry '{module_id}' has invalid signed provenance: {message}"
                    ))
                })?;
            }
            if entry.trust.requires_signature() && entry.signature.is_none() {
                return Err(ModuleManifestError::Validation(format!(
                    "mesh.lock entry '{module_id}' claims verified provenance without a signature"
                )));
            }
        }
        Ok(())
    }

    /// Rebuild both direct dependency requirements and reverse requester
    /// metadata from the normalized installed manifests.
    pub fn refresh_metadata<'a>(
        &mut self,
        manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    ) {
        let manifests = manifests.into_iter().collect::<Vec<_>>();
        for manifest in &manifests {
            if let Some(entry) = self.modules.get_mut(&manifest.name) {
                entry.dependencies = manifest
                    .mesh
                    .dependencies
                    .modules
                    .iter()
                    .map(|(module_id, spec)| (module_id.clone(), dependency_spec_to_string(spec)))
                    .collect();
                if manifest.mesh.kind == ModuleKind::Composition
                    && let Some(extends) = &manifest.mesh.extends
                    && !entry.dependencies.contains_key(extends)
                {
                    entry.dependencies.insert(extends.clone(), "*".into());
                }
            }
        }
        self.refresh_requested_by(manifests.iter().copied());
        for manifest in &manifests {
            if manifest.mesh.kind == ModuleKind::Composition
                && let Some(extends) = &manifest.mesh.extends
                && let Some(entry) = self.modules.get_mut(extends)
            {
                entry.requested_by.insert(manifest.name.clone());
            }
        }
    }

    /// Write the next generation.
    ///
    /// A lock write failure fails the caller's transaction rather than being
    /// downgraded to a warning: the lock *is* the rollback record, so a
    /// composition whose lock did not land cannot be rolled back.
    pub fn save(&mut self, path: &Path) -> Result<(), ModuleManifestError> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let _lock = super::profile::acquire_control_plane_lock(parent)?;
        let generation = self.next_generation(path, &super::module_store_dir(parent))?;
        self.save_generation(path, generation)
    }

    // Rollback selects a previous generation without deleting newer history.
    // Allocate under the control-plane lock, before publishing any objects.
    fn next_generation(&self, path: &Path, store_root: &Path) -> Result<u64, ModuleManifestError> {
        let archived = Self::read_history(&path.with_file_name("lock-history"))?
            .first()
            .map_or(0, |(number, _)| *number);
        let published = super::ModuleStore::latest_published_generation(store_root)?;
        let current = Self::load_or_default(path)?.generation;
        self.generation
            .max(current)
            .max(archived)
            .max(published)
            .checked_add(1)
            .ok_or_else(|| ModuleManifestError::Validation("mesh.lock generation overflow".into()))
    }

    fn save_generation(&mut self, path: &Path, generation: u64) -> Result<(), ModuleManifestError> {
        let previous = std::mem::replace(&mut self.generation, generation);
        if let Err(error) = self.save_exact_unlocked(path) {
            self.generation = previous;
            return Err(error);
        }
        Ok(())
    }

    /// Persist a lock generation together with the immutable module objects
    /// and activation snapshot it names.
    ///
    /// The editable module tree remains the authoring source, but a package
    /// commit is not considered publishable until every locked module has a
    /// matching content-addressed object. The snapshot is written before the
    /// lock and activated only after the lock bytes land, so a failed lock
    /// write cannot advance the active generation.
    pub fn save_with_store(
        &mut self,
        path: &Path,
        modules_dir: &Path,
        store_root: &Path,
    ) -> Result<(), ModuleManifestError> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let lock = super::profile::acquire_control_plane_lock(parent)?;
        self.save_with_store_locked(path, store_root, &lock, &Default::default(), |module_id| {
            super::module_install_path(modules_dir, module_id)
        })
    }

    pub(super) fn save_with_store_locked(
        &mut self,
        path: &Path,
        store_root: &Path,
        _lock: &super::profile::ControlPlaneLock,
        evidence: &super::content_store::RevisionEvidence,
        installed_path: impl Fn(&str) -> Result<PathBuf, ModuleManifestError>,
    ) -> Result<(), ModuleManifestError> {
        self.validate()?;
        let generation = self.next_generation(path, store_root)?;
        let store = super::ModuleStore::new(store_root.to_path_buf())?;
        store.publish_lock_snapshot(generation, self, evidence, path, installed_path)?;
        self.save_generation(path, generation)?;
        store.activate_generation(generation)
    }

    /// Persist an already-resolved generation without advancing it.
    ///
    /// Rollback restores the selected lock generation exactly.  Calling
    /// [`Self::save`] here would turn the restored snapshot into a new, subtly
    /// different generation and would make a second rollback ambiguous.
    pub fn save_exact(&self, path: &Path) -> Result<(), ModuleManifestError> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let _lock = super::profile::acquire_control_plane_lock(parent)?;
        self.save_exact_unlocked(path)
    }

    fn save_exact_unlocked(&self, path: &Path) -> Result<(), ModuleManifestError> {
        self.validate()?;
        if path.exists() {
            validate_regular_file(path, "mesh.lock")?;
        }
        let mut content =
            serde_json::to_string_pretty(self).map_err(|source| ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        content.push('\n');
        super::profile::atomic_write_unlocked(path, content.as_bytes())
    }

    /// Persist an already-selected generation and publish its matching
    /// activation snapshot. This is used by rollback, where advancing the
    /// generation would change the meaning of the archived lock.
    pub fn save_exact_with_store(
        &self,
        path: &Path,
        modules_dir: &Path,
        store_root: &Path,
    ) -> Result<(), ModuleManifestError> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let lock = super::profile::acquire_control_plane_lock(parent)?;
        self.save_exact_with_store_locked(
            path,
            store_root,
            &lock,
            &Default::default(),
            |module_id| super::module_install_path(modules_dir, module_id),
        )
    }

    pub(super) fn save_exact_with_store_locked(
        &self,
        path: &Path,
        store_root: &Path,
        _lock: &super::profile::ControlPlaneLock,
        evidence: &super::content_store::RevisionEvidence,
        installed_path: impl Fn(&str) -> Result<PathBuf, ModuleManifestError>,
    ) -> Result<(), ModuleManifestError> {
        self.validate()?;
        let store = super::ModuleStore::new(store_root.to_path_buf())?;
        store.publish_lock_snapshot(self.generation, self, evidence, path, installed_path)?;
        self.save_exact_unlocked(path)?;
        store.activate_generation(self.generation)
    }

    /// Archive the current on-disk lock before overwriting it, so
    /// `mesh rollback` has a previous generation to restore.
    pub fn archive(path: &Path, history_dir: &Path) -> Result<(), ModuleManifestError> {
        if fs::symlink_metadata(path)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(ModuleManifestError::Validation(format!(
                "mesh.lock {} must not be a symlink",
                path.display()
            )));
        }
        if !path.exists() {
            return Ok(());
        }
        validate_regular_file(path, "mesh.lock")?;
        let existing = Self::from_path(path)?;
        let content = fs::read(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let archived = history_dir.join(format!("mesh-{}.lock", existing.generation));
        atomic_write(&archived, &content)?;
        prune_history(history_dir, existing.generation, 10);
        Ok(())
    }

    /// Lock generations available for rollback, newest first.
    pub fn history(history_dir: &Path) -> Vec<(u64, PathBuf)> {
        Self::read_history(history_dir).unwrap_or_default()
    }

    fn read_history(history_dir: &Path) -> Result<Vec<(u64, PathBuf)>, ModuleManifestError> {
        super::validate_no_symlink_path(history_dir, "lock history")?;
        let io = |source| ModuleManifestError::Io {
            path: history_dir.to_path_buf(),
            source,
        };
        let entries = match fs::read_dir(history_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io(error)),
        };
        let mut generations = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io)?;
            let name = entry.file_name();
            let Some(number) = name
                .to_str()
                .and_then(|name| name.strip_prefix("mesh-"))
                .and_then(|name| name.strip_suffix(".lock"))
                .and_then(|digits| digits.parse::<u64>().ok())
            else {
                continue;
            };
            if name == format!("mesh-{number}.lock").as_str()
                && entry.file_type().map_err(io)?.is_file()
            {
                generations.push((number, entry.path()));
            }
        }
        generations.sort_by(|left, right| right.0.cmp(&left.0));
        Ok(generations)
    }
}

/// Keep `keep` generations: the newest, and the one just `archived`, which is
/// an old one after a rollback.
fn prune_history(history_dir: &Path, archived: u64, keep: usize) {
    let older = MeshLock::history(history_dir)
        .into_iter()
        .filter(|(generation, _)| *generation != archived);
    for (_, path) in older.skip(keep - 1) {
        let _ = fs::remove_file(path);
    }
}

/// Upgrade the previous lock format before strict deserialization.
///
/// Version 2 already carried source, revision, digest, requester, and
/// composition provenance. Version 3 makes direct dependency requirements
/// explicit, so old entries migrate with an empty map and are populated on the
/// next package operation when their manifests are available.
fn migrate_lock_document(
    document: &mut serde_json::Value,
    path: &Path,
) -> Result<(), ModuleManifestError> {
    let Some(object) = document.as_object_mut() else {
        // Let serde produce the normal shape error for malformed documents.
        return Ok(());
    };
    let schema_version = match object.get("schemaVersion") {
        None => LEGACY_LOCK_SCHEMA_VERSION,
        Some(value) => value.as_u64().ok_or_else(|| {
            ModuleManifestError::Validation(format!(
                "mesh.lock {} has a non-numeric schemaVersion",
                path.display()
            ))
        })? as u32,
    };
    if !matches!(schema_version, LEGACY_LOCK_SCHEMA_VERSION | 3) {
        return Ok(());
    }

    if object.contains_key("bundles") {
        return Err(ModuleManifestError::Validation(
            "bundle entries require mesh.lock schemaVersion 4".into(),
        ));
    }
    object.insert(
        "schemaVersion".into(),
        serde_json::Value::from(LOCK_SCHEMA_VERSION),
    );
    if let Some(modules) = object
        .get_mut("modules")
        .and_then(serde_json::Value::as_object_mut)
    {
        for module in modules.values_mut() {
            if let Some(module) = module.as_object_mut() {
                module
                    .entry("dependencies")
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            }
        }
    }
    Ok(())
}

/// Content digest of an installed module tree.
///
/// Hashes relative path, executable bit, and bytes of every file in sorted
/// order, so the value is stable across machines and checkout order. Only
/// source is hashed — compiled output lives in `~/.cache/mesh` and never inside
/// a module directory, so an ordinary shell run cannot make a module look
/// edited.
pub fn module_tree_digest(root: &Path) -> Result<String, ModuleManifestError> {
    module_tree_digest_excluding(root, None)
}

/// The identity of a distribution, including member manifests and signatures.
pub fn bundle_tree_digest(root: &Path) -> Result<String, ModuleManifestError> {
    module_tree_digest_excluding(root, Some(super::BUNDLE_SIGNATURE_FILE))
}

pub(crate) fn module_source_digest(root: &Path) -> Result<String, ModuleManifestError> {
    module_tree_digest_excluding(root, Some("module.json"))
}

/// A file's identity for the digest memo: relative path, length, modification
/// time in nanoseconds and the executable bit.
type FileStamp = (String, u64, i128, bool);

/// Entries whose newest file changed within this window are not trusted: an
/// edit that keeps the length and lands in the same timestamp tick would
/// otherwise be invisible (the "racy" case of stat-based change detection).
const DIGEST_MEMO_SETTLE: std::time::Duration = std::time::Duration::from_secs(2);
/// Far above any installed library: one graph load asks for every module's
/// digests, so a bound below that count evicts each entry before its reuse.
const DIGEST_MEMO_ENTRIES: usize = 16 * 1024;

/// Device and inode of a module root: one module reached through different
/// spellings of its path shares an entry. A reused inode is caught by the
/// stamps.
type RootId = (u64, u64);

struct DigestMemoEntry {
    stamps: Vec<FileStamp>,
    digest: String,
}

static DIGEST_MEMO: std::sync::Mutex<
    Option<std::collections::HashMap<(RootId, Option<String>), DigestMemoEntry>>,
> = std::sync::Mutex::new(None);

#[cfg(test)]
thread_local! {
    static DIGEST_FULL_COMPUTATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn root_id(root: &Path) -> Result<RootId, ModuleManifestError> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(root).map_err(|source| ModuleManifestError::Io {
        path: root.to_path_buf(),
        source,
    })?;
    Ok((metadata.dev(), metadata.ino()))
}

fn mtime_nanos(metadata: &fs::Metadata) -> i128 {
    match metadata.modified() {
        Ok(time) => match time.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        },
        Err(_) => 0,
    }
}

fn hash_file_contents(
    hasher: &mut Sha256,
    mut reader: impl std::io::Read,
    len: u64,
    scratch: &mut [u8],
) -> std::io::Result<()> {
    // The digest frames each file with its length. A concurrent resize must
    // never publish a digest whose framing disagrees with the bytes hashed.
    hasher.update(len.to_le_bytes());
    let mut remaining = len;
    loop {
        let count = match reader.read(scratch) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 && remaining == 0 {
            return Ok(());
        }
        if count == 0 || count as u64 > remaining {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "module file changed size during hashing",
            ));
        }
        hasher.update(&scratch[..count]);
        remaining -= count as u64;
    }
}

/// [`validate_module_tree`](super::validate_module_tree) and
/// [`module_source_digest`] in one walk. Fails only for an invalid tree; a file
/// that could not be read leaves the digest out.
pub(crate) fn validated_source_digest(root: &Path) -> Result<Option<String>, ModuleManifestError> {
    let excluded = Some("module.json");
    let files = digested_files(root, excluded)?;
    Ok(digest_files(root, excluded, files).ok())
}

fn module_tree_digest_excluding(
    root: &Path,
    excluded: Option<&str>,
) -> Result<String, ModuleManifestError> {
    digest_files(root, excluded, digested_files(root, excluded)?)
}

/// The files a digest covers, by relative path, after checking the whole tree.
fn digested_files(root: &Path, excluded: Option<&str>) -> Result<Vec<String>, ModuleManifestError> {
    collect_source_files(root, Some(excluded.unwrap_or(MODULE_SIGNATURE_FILE)))
}

/// Sorted relative source paths, including the detached signature. Generated
/// directories are omitted, but any link or special file invalidates the tree.
pub fn module_source_files(root: &Path) -> Result<Vec<String>, ModuleManifestError> {
    collect_source_files(root, None)
}

fn collect_source_files(
    root: &Path,
    excluded: Option<&str>,
) -> Result<Vec<String>, ModuleManifestError> {
    let mut files = Vec::new();
    super::paths::visit_module_files(root, |path| {
        let relative = path.strip_prefix(root).map_err(|_| {
            ModuleManifestError::Validation(format!(
                "module file {} escaped its module root",
                path.display()
            ))
        })?;
        // Exclusions affect hashing only. Validation still descends into
        // generated directories and rejects links and special files there.
        if relative.parent().is_some_and(|parent| {
            parent.iter().any(|part| {
                part.to_str()
                    .is_some_and(|name| DIGEST_EXCLUDED_DIRS.contains(&name))
            })
        }) {
            return Ok(());
        }
        let relative = relative.to_string_lossy().replace('\\', "/");
        if Some(relative.as_str()) != excluded {
            files.push(relative);
        }
        Ok(())
    })?;
    files.sort_unstable();
    Ok(files)
}

fn digest_files(
    root: &Path,
    excluded: Option<&str>,
    files: Vec<String>,
) -> Result<String, ModuleManifestError> {
    let mut stamps = Vec::with_capacity(files.len());
    for relative in files {
        let path = root.join(&relative);
        let metadata = fs::metadata(&path).map_err(|source| ModuleManifestError::Io {
            path: path.clone(),
            source,
        })?;
        stamps.push((
            relative,
            metadata.len(),
            mtime_nanos(&metadata),
            is_executable(&metadata),
        ));
    }
    let key = (root_id(root)?, excluded.map(str::to_owned));
    if let Ok(memo) = DIGEST_MEMO.lock()
        && let Some(entry) = memo.as_ref().and_then(|memo| memo.get(&key))
        && entry.stamps == stamps
    {
        return Ok(entry.digest.clone());
    }

    #[cfg(test)]
    DIGEST_FULL_COMPUTATIONS.with(|count| count.set(count.get() + 1));
    let mut hasher = Sha256::new();
    let largest = stamps.iter().map(|stamp| stamp.1).max().unwrap_or(0);
    let mut scratch = vec![0; largest.clamp(1, 64 * 1024) as usize];
    for (relative, len, _, executable) in &stamps {
        let path = root.join(relative);
        hasher.update((relative.len() as u64).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update([u8::from(*executable)]);
        fs::File::open(&path)
            .and_then(|file| hash_file_contents(&mut hasher, file, *len, &mut scratch))
            .map_err(|source| ModuleManifestError::Io { path, source })?;
    }
    let digest = format!("sha256:{:x}", hasher.finalize());

    let settled = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|now| now.as_nanos() as i128 - DIGEST_MEMO_SETTLE.as_nanos() as i128)
        .ok()
        .is_some_and(|cutoff| stamps.iter().all(|stamp| stamp.2 <= cutoff));
    if settled && let Ok(mut memo) = DIGEST_MEMO.lock() {
        let memo = memo.get_or_insert_with(Default::default);
        if memo.len() >= DIGEST_MEMO_ENTRIES {
            memo.clear();
        }
        memo.insert(
            key,
            DigestMemoEntry {
                stamps,
                digest: digest.clone(),
            },
        );
    }
    Ok(digest)
}

#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &fs::Metadata) -> bool {
    false
}

/// Whether the installed tree still matches what the lock recorded.
pub fn has_local_edits(root: &Path, locked: &LockedModule) -> Result<bool, ModuleManifestError> {
    Ok(module_tree_digest(root)? != locked.digest)
}

#[cfg(test)]
mod tests {

    fn full_computations() -> usize {
        DIGEST_FULL_COMPUTATIONS.with(std::cell::Cell::get)
    }

    fn age(path: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    #[test]
    fn streamed_digest_preserves_framing_across_chunks_and_empty_files() {
        let root = temp_dir("streamed");
        let mut expected = Sha256::new();
        for (name, size) in [("a", 0), ("b", 65_536), ("c", 131_079)] {
            let bytes = vec![42; size];
            fs::write(root.join(name), &bytes).unwrap();
            expected.update((name.len() as u64).to_le_bytes());
            expected.update(name.as_bytes());
            expected.update([0]);
            expected.update((size as u64).to_le_bytes());
            expected.update(bytes);
        }
        assert_eq!(
            module_tree_digest(&root).unwrap(),
            format!("sha256:{:x}", expected.finalize())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn streamed_digest_rejects_growth_and_truncation() {
        for len in [2, 4] {
            let result = hash_file_contents(&mut Sha256::new(), &b"abc"[..], len, &mut [0; 2]);
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn tree_digest_memo_skips_unchanged_settled_trees_and_sees_edits() {
        let dir = temp_dir("digest-memo");
        fs::write(dir.join("module.json"), "{}").unwrap();
        fs::write(dir.join("a.mesh"), "one").unwrap();
        age(&dir.join("module.json"));
        age(&dir.join("a.mesh"));

        let first = module_tree_digest(&dir).unwrap();
        let computed = full_computations();
        assert_eq!(module_tree_digest(&dir).unwrap(), first);
        assert_eq!(full_computations(), computed, "settled tree is not re-read");

        fs::write(dir.join("a.mesh"), "three").unwrap();
        age(&dir.join("a.mesh"));
        let edited = module_tree_digest(&dir).unwrap();
        assert_ne!(edited, first);
        assert_eq!(full_computations(), computed + 1);

        fs::write(dir.join("b.mesh"), "added").unwrap();
        age(&dir.join("b.mesh"));
        assert_ne!(module_tree_digest(&dir).unwrap(), edited);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn tree_digest_memo_is_shared_by_every_spelling_of_a_path() {
        let dir = temp_dir("digest-memo-spelling");
        fs::create_dir_all(dir.join("other")).unwrap();
        fs::write(dir.join("module.json"), "{}").unwrap();
        fs::write(dir.join("a.mesh"), "one").unwrap();
        age(&dir.join("module.json"));
        age(&dir.join("a.mesh"));

        let first = module_tree_digest(&dir).unwrap();
        let computed = full_computations();
        let detour = dir
            .join("other/..")
            .join("..")
            .join(dir.file_name().unwrap());
        assert_eq!(module_tree_digest(&detour).unwrap(), first);
        assert_eq!(
            full_computations(),
            computed,
            "a detour path reuses the entry"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn digest_memo_holds_both_digests_of_a_large_library() {
        let library = temp_dir("digest-memo-library");
        let modules: Vec<_> = (0..600)
            .map(|index| {
                let module = library.join(index.to_string());
                fs::create_dir(&module).unwrap();
                fs::write(module.join("module.json"), index.to_string()).unwrap();
                age(&module.join("module.json"));
                module
            })
            .collect();
        let digest_all = || {
            for module in &modules {
                module_source_digest(module).unwrap();
                module_tree_digest(module).unwrap();
            }
        };
        digest_all();
        let computed = full_computations();
        digest_all();
        assert_eq!(full_computations(), computed);
        fs::remove_dir_all(library).unwrap();
    }

    #[test]
    fn tree_digest_memo_does_not_trust_recent_edits() {
        let dir = temp_dir("digest-memo-racy");
        fs::write(dir.join("module.json"), "{}").unwrap();
        fs::write(dir.join("a.mesh"), "one").unwrap();
        let first = module_tree_digest(&dir).unwrap();
        let computed = full_computations();
        fs::write(dir.join("a.mesh"), "two").unwrap();
        let second = module_tree_digest(&dir).unwrap();
        assert_ne!(second, first, "same-length edit inside the settle window");
        assert_eq!(full_computations(), computed + 1);
        let _ = fs::remove_dir_all(dir);
    }
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("mesh-lock-{name}-{nonce}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn locked(digest: &str) -> LockedModule {
        LockedModule {
            version: "1.0.0".into(),
            source: ModuleSource::Path {
                path: "../local".into(),
            },
            revision: None,
            digest: digest.into(),
            trust: Default::default(),
            signature: None,
            dependencies: BTreeMap::new(),
            requested_by: BTreeSet::new(),
        }
    }

    #[test]
    fn digest_is_stable_across_reinstall_and_changes_on_a_one_byte_edit() {
        let a = temp_dir("stable-a");
        let b = temp_dir("stable-b");
        for root in [&a, &b] {
            write(root, "module.json", r#"{"name":"@me/x"}"#);
            write(root, "src/main.mesh", "<template><box/></template>");
        }

        let first = module_tree_digest(&a).unwrap();
        assert_eq!(first, module_tree_digest(&b).unwrap());
        assert!(first.starts_with("sha256:"));

        write(&b, "src/main.mesh", "<template><box /></template>");
        assert_ne!(first, module_tree_digest(&b).unwrap());
    }

    #[test]
    fn digest_filters_only_directory_components_and_root_sidecars() {
        let root = temp_dir("nested-digest");
        write(&root, "module.json", "manifest");
        write(&root, MODULE_SIGNATURE_FILE, "signature");
        write(&root, "src/module.sig", "nested");
        write(&root, "src/target", "ordinary file");
        let tree = module_tree_digest(&root).unwrap();
        let source = module_source_digest(&root).unwrap();
        for excluded in DIGEST_EXCLUDED_DIRS {
            write(&root, &format!("assets/{excluded}/file"), "ignored");
        }
        assert_eq!(
            module_source_files(&root).unwrap(),
            [
                "module.json",
                MODULE_SIGNATURE_FILE,
                "src/module.sig",
                "src/target"
            ]
        );
        assert_eq!(module_tree_digest(&root).unwrap(), tree);
        assert_eq!(module_source_digest(&root).unwrap(), source);
        write(&root, "module.json", "changed");
        assert_eq!(module_source_digest(&root).unwrap(), source);
        assert_ne!(module_tree_digest(&root).unwrap(), tree);
        write(&root, MODULE_SIGNATURE_FILE, "changed");
        assert_ne!(module_source_digest(&root).unwrap(), source);
        for file in ["src/module.sig", "src/target"] {
            let before = module_tree_digest(&root).unwrap();
            write(&root, file, "edited");
            assert_ne!(module_tree_digest(&root).unwrap(), before);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn digest_validates_excluded_subtrees_even_on_memo_hits() {
        let root = temp_dir("excluded-link");
        write(&root, "module.json", "{}");
        age(&root.join("module.json"));
        module_tree_digest(&root).unwrap();
        let ignored = root.join("src/target");
        fs::create_dir_all(&ignored).unwrap();
        std::os::unix::fs::symlink(&root, ignored.join("link")).unwrap();
        assert!(
            module_tree_digest(&root)
                .unwrap_err()
                .to_string()
                .contains("symlink")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "release module digest walk comparison"]
    fn settled_tree_digest_profile() {
        let root = temp_dir("walk");
        for i in 0..128 {
            let name = format!("src/group{}/file{i}.mesh", i / 8);
            write(&root, &name, "<template><box/></template>");
            age(&root.join(name));
        }
        let expected = module_tree_digest(&root).unwrap();
        let computed = full_computations();
        for _ in 0..6 {
            let start = std::time::Instant::now();
            for _ in 0..40 {
                assert_eq!(module_tree_digest(&root).unwrap(), expected);
            }
            eprintln!("walk {}", start.elapsed().as_nanos());
        }
        assert_eq!(full_computations(), computed);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn digest_ignores_git_metadata_but_not_source() {
        let root = temp_dir("git");
        write(&root, "module.json", "{}");
        let before = module_tree_digest(&root).unwrap();

        write(&root, ".git/HEAD", "ref: refs/heads/main");
        assert_eq!(before, module_tree_digest(&root).unwrap());

        write(&root, "src/extra.mesh", "<template/>");
        assert_ne!(before, module_tree_digest(&root).unwrap());
    }

    #[test]
    fn digest_excludes_the_detached_signature_sidecar() {
        let root = temp_dir("signature");
        write(&root, "module.json", "{}");
        let before = module_tree_digest(&root).unwrap();
        write(
            &root,
            MODULE_SIGNATURE_FILE,
            r#"{"keyId":"release","algorithm":"ed25519","signature":"AAAA"}"#,
        );
        assert_eq!(before, module_tree_digest(&root).unwrap());
    }

    #[test]
    fn a_renamed_file_changes_the_digest() {
        let root = temp_dir("rename");
        write(&root, "a.txt", "same");
        let before = module_tree_digest(&root).unwrap();
        fs::remove_file(root.join("a.txt")).unwrap();
        write(&root, "b.txt", "same");
        assert_ne!(before, module_tree_digest(&root).unwrap());
    }

    #[test]
    fn local_edits_are_detected_against_the_recorded_digest() {
        let root = temp_dir("edits");
        write(&root, "module.json", "{}");
        let entry = locked(&module_tree_digest(&root).unwrap());
        assert!(!has_local_edits(&root, &entry).unwrap());

        write(&root, "module.json", "{ }");
        assert!(has_local_edits(&root, &entry).unwrap());
    }

    #[test]
    fn saving_advances_the_generation_and_round_trips() {
        let dir = temp_dir("save");
        let path = dir.join("mesh.lock");
        let mut lock = MeshLock::new();
        lock.modules.insert(
            "@me/x".into(),
            LockedModule {
                version: "1.2.3".into(),
                source: ModuleSource::Git {
                    url: "https://example.invalid/x".into(),
                    reference: Some("v1".into()),
                },
                revision: Some("abc123".into()),
                digest: "sha256:deadbeef".into(),
                trust: Default::default(),
                signature: None,
                dependencies: BTreeMap::new(),
                requested_by: BTreeSet::from(["@me/desk".to_string()]),
            },
        );
        lock.save(&path).unwrap();
        assert_eq!(lock.generation, 1);

        let reloaded = MeshLock::from_path(&path).unwrap();
        assert_eq!(reloaded.generation, 1);
        assert_eq!(reloaded.modules["@me/x"].version, "1.2.3");
        assert_eq!(
            reloaded.modules["@me/x"].revision.as_deref(),
            Some("abc123")
        );
    }

    #[test]
    fn standalone_lock_writes_advance_past_archives_and_reject_overflow() {
        let dir = temp_dir("save-after-rollback");
        let path = dir.join("mesh.lock");
        let history = dir.join("lock-history");
        let mut first = MeshLock::new();
        first.save(&path).unwrap();
        let mut second = first.clone();
        second.save(&path).unwrap();
        MeshLock::archive(&path, &history).unwrap();
        first.save_exact(&path).unwrap();
        first.save(&path).unwrap();
        assert_eq!(first.generation, 3);
        assert_eq!(
            MeshLock::from_path(&history.join("mesh-2.lock")).unwrap(),
            second
        );
        let mut stale = MeshLock::new();
        stale.save(&path).unwrap();
        assert_eq!(stale.generation, 4);
        first.generation = u64::MAX;
        assert!(
            first
                .save(&path)
                .unwrap_err()
                .to_string()
                .contains("generation overflow")
        );
        assert_eq!(MeshLock::from_path(&path).unwrap(), stale);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archiving_keeps_generations_for_rollback() {
        let dir = temp_dir("archive");
        let path = dir.join("mesh.lock");
        let history = dir.join("lock-history");

        let mut lock = MeshLock::new();
        for _ in 0..3 {
            MeshLock::archive(&path, &history).unwrap();
            lock.save(&path).unwrap();
        }

        let generations: Vec<u64> = MeshLock::history(&history)
            .into_iter()
            .map(|(generation, _)| generation)
            .collect();
        assert_eq!(generations, vec![2, 1]);
    }

    #[test]
    fn pruning_keeps_the_generation_that_was_just_replaced() {
        let dir = temp_dir("archive-prune");
        let path = dir.join("mesh.lock");
        let history = dir.join("lock-history");
        let mut lock = MeshLock::new();
        for _ in 0..14 {
            MeshLock::archive(&path, &history).unwrap();
            lock.save(&path).unwrap();
        }

        // Roll back to the oldest archived generation, then change a package.
        let (oldest, archived) = MeshLock::history(&history).pop().unwrap();
        let mut restored = MeshLock::from_path(&archived).unwrap();
        MeshLock::archive(&path, &history).unwrap();
        restored.save_exact(&path).unwrap();
        MeshLock::archive(&path, &history).unwrap();
        restored.save(&path).unwrap();

        let generations = MeshLock::history(&history)
            .into_iter()
            .map(|(generation, _)| generation)
            .collect::<Vec<_>>();
        assert!(
            generations.contains(&oldest),
            "generation {oldest} was active before the change: {generations:?}"
        );
        assert_eq!(generations.len(), 10);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn requested_by_is_rebuilt_from_the_installed_dependency_closure() {
        let requester = ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","dependencies":{"modules":{"@me/shared":"^1.0.0"}}}}"#,
        )
        .unwrap();
        let shared = ModuleManifest::from_json_str(
            r#"{"name":"@me/shared","version":"1.2.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        )
        .unwrap();
        let mut lock = MeshLock::new();
        lock.modules
            .insert("@me/desk".into(), locked("sha256:desk"));
        lock.modules
            .insert("@me/shared".into(), locked("sha256:shared"));

        lock.refresh_metadata([&requester, &shared]);

        assert_eq!(
            lock.modules["@me/shared"].requested_by,
            BTreeSet::from(["@me/desk".to_string()])
        );
        assert_eq!(
            lock.modules["@me/desk"].dependencies,
            BTreeMap::from([("@me/shared".to_string(), "^1.0.0".to_string())])
        );
        assert!(lock.modules["@me/desk"].requested_by.is_empty());
    }

    #[test]
    fn upsert_includes_the_new_module_when_inventory_is_pre_install() {
        let dir = temp_dir("upsert-inventory");
        let installed = dir.join("desk");
        let module_json = r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","dependencies":{"modules":{"@me/shared":"^1.0.0"}}}}"#;
        write(&installed, "module.json", module_json);
        write(&installed, "main.mesh", "<template><box/></template>");
        let manifest = ModuleManifest::from_json_str(module_json).unwrap();
        let shared = ModuleManifest::from_json_str(
            r#"{"name":"@me/shared","version":"1.2.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        )
        .unwrap();
        let mut lock = MeshLock::new();
        lock.modules
            .insert("@me/shared".into(), locked("sha256:shared"));

        lock.upsert_module(
            &manifest,
            &installed,
            &ModuleSource::Path {
                path: "desk".into(),
            },
            None,
            &[shared],
            false,
        )
        .unwrap();

        assert_eq!(
            lock.modules["@me/desk"].dependencies,
            BTreeMap::from([("@me/shared".to_string(), "^1.0.0".to_string())])
        );
        assert_eq!(
            lock.modules["@me/shared"].requested_by,
            BTreeSet::from(["@me/desk".to_string()])
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn schema_v2_lock_is_migrated_to_the_authoritative_v3_format() {
        let dir = temp_dir("migrate-v2");
        let path = dir.join("mesh.lock");
        write(
            &dir,
            "mesh.lock",
            r#"{
              "schemaVersion": 2,
              "generation": 4,
              "modules": {
                "@me/x": {
                  "version": "1.0.0",
                  "source": {"kind":"path","path":"modules/x"},
                  "digest": "sha256:deadbeef",
                  "requestedBy": []
                }
              }
            }"#,
        );

        let lock = MeshLock::from_path(&path).unwrap();

        assert_eq!(lock.schema_version, LOCK_SCHEMA_VERSION);
        assert!(lock.modules["@me/x"].dependencies.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn composition_extends_edges_are_locked_as_dependency_provenance() {
        let derived = ModuleManifest::from_json_str(
            r#"{"name":"@me/derived","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition","extends":"@me/base","dependencies":{"modules":{"@me/base":"^1.0.0"}},"compose":{}}}"#,
        )
        .unwrap();
        let base = ModuleManifest::from_json_str(
            r#"{"name":"@me/base","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition","compose":{}}}"#,
        )
        .unwrap();
        let mut lock = MeshLock::new();
        lock.modules
            .insert("@me/derived".into(), locked("sha256:derived"));
        lock.modules
            .insert("@me/base".into(), locked("sha256:base"));

        lock.refresh_metadata([&derived, &base]);

        assert_eq!(
            lock.modules["@me/derived"].dependencies,
            BTreeMap::from([("@me/base".to_string(), "^1.0.0".to_string())])
        );
        assert_eq!(
            lock.modules["@me/base"].requested_by,
            BTreeSet::from(["@me/derived".to_string()])
        );
    }

    #[test]
    fn composition_provenance_must_match_a_locked_module_version() {
        let mut lock = MeshLock::new();
        lock.modules
            .insert("@me/desk".into(), locked("sha256:desk"));
        lock.composition = Some(LockedComposition {
            module: "@me/desk".into(),
            version: "2.0.0".into(),
        });

        let error = lock.validate().unwrap_err().to_string();

        assert!(error.contains("records version 2.0.0"), "{error}");
    }

    #[test]
    fn a_digest_without_its_algorithm_prefix_is_rejected() {
        let mut lock = MeshLock::new();
        lock.modules.insert("@me/x".into(), locked("deadbeef"));
        assert!(lock.validate().is_err());
    }
}

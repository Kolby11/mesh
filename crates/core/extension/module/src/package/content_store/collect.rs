//! Reclaims activation generations and objects that nothing can read again.
//!
//! Roots are the active pointer, `mesh.lock`, every archived lock, the
//! generations pinned by running processes and the highest published
//! generation, whose number stays reserved. A kept generation keeps every
//! object its snapshot names. Anything the collector cannot read or does not
//! recognize stops it before the first removal, or is left in place.

use super::{
    ACTIVATIONS_DIR, ContentDigest, ModuleManifestError as Error, ModuleStore, OBJECTS_DIR,
    SHA256_DIR, STAGING_DIR, ensure_real_directory, sync_directory,
};
use crate::package::transaction::{QuiescentPackageState, maybe_inject_failure};
use crate::package::{MeshLock, module_store_dir, validate_no_symlink_path};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const TRASH_DIR: &str = "trash";

/// Store writers hold the control-plane lock, so a staging directory seen
/// under it is abandoned. The age margin covers a publisher that does not.
const STAGING_GRACE: Duration = Duration::from_secs(60 * 60);

/// What one collection removed, or with `dry_run` would remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreCollection {
    pub dry_run: bool,
    pub retained_generations: Vec<u64>,
    pub removed_generations: Vec<u64>,
    pub retained_objects: usize,
    pub removed_objects: Vec<ContentDigest>,
    /// Abandoned staging directories and the remains of an interrupted
    /// collection.
    pub removed_leftovers: usize,
    pub reclaimed_bytes: u64,
}

/// Remove the activation generations and module objects under `config_dir`
/// that no lock, archived lock, running process or pending generation number
/// refers to.
///
/// Waits for the package and control-plane locks like any package operation
/// and recovers an interrupted transaction first, so the roots are the state
/// a new transaction would start from. With `dry_run` nothing in the store
/// changes.
///
/// # Errors
///
/// Fails without removing anything when a lock, archived lock, kept snapshot
/// or pin cannot be read, or when the store holds an entry of the wrong type.
pub fn collect_package_garbage(config_dir: &Path, dry_run: bool) -> Result<StoreCollection, Error> {
    let store_root = module_store_dir(config_dir);
    match fs::symlink_metadata(&store_root) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StoreCollection {
                dry_run,
                ..Default::default()
            });
        }
        Err(source) => {
            return Err(Error::Io {
                path: store_root,
                source,
            });
        }
    }
    let state = QuiescentPackageState::acquire(config_dir)?;
    let store = ModuleStore::new(module_store_dir(state.config_dir()))?;
    store.collect(state.config_dir(), dry_run)
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.to_path_buf();
    move |source| Error::Io { path, source }
}

struct Roots {
    generations: BTreeSet<u64>,
    digests: BTreeSet<ContentDigest>,
}

impl Roots {
    fn add_lock(&mut self, lock: &MeshLock) -> Result<(), Error> {
        if lock.generation > 0 {
            self.generations.insert(lock.generation);
        }
        for module in lock.modules.values() {
            self.digests.insert(ContentDigest::parse(&module.digest)?);
        }
        Ok(())
    }
}

fn archived_locks(history_dir: &Path) -> Result<Vec<(u64, MeshLock)>, Error> {
    validate_no_symlink_path(history_dir, "lock history")?;
    let entries = match fs::read_dir(history_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(history_dir)(error)),
    };
    let mut locks = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error(history_dir))?;
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|name| name.strip_prefix("mesh-"))
            .and_then(|name| name.strip_suffix(".lock"))
            .and_then(|digits| digits.parse::<u64>().ok())
        else {
            continue;
        };
        if name == format!("mesh-{number}.lock").as_str() {
            locks.push((number, MeshLock::from_path(&entry.path())?));
        }
    }
    Ok(locks)
}

/// Entries of `directory` whose names `parse` accepts, each of which must be
/// a real directory. Other names are not the store's and are left alone.
fn named_directories<T: Ord>(
    directory: &Path,
    label: &str,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<BTreeSet<T>, Error> {
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(directory).map_err(io_error(directory))? {
        let entry = entry.map_err(io_error(directory))?;
        let Some(parsed) = entry.file_name().to_str().and_then(&parse) else {
            continue;
        };
        if !entry.file_type().map_err(io_error(directory))?.is_dir() {
            return Err(Error::Validation(format!(
                "{label} {} must be a real directory",
                entry.path().display()
            )));
        }
        found.insert(parsed);
    }
    Ok(found)
}

fn tree_bytes(path: &Path) -> Result<u64, Error> {
    let metadata = fs::symlink_metadata(path).map_err(io_error(path))?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut bytes = 0;
    for entry in fs::read_dir(path).map_err(io_error(path))? {
        bytes += tree_bytes(&entry.map_err(io_error(path))?.path())?;
    }
    Ok(bytes)
}

fn make_writable(directory: &Path) -> Result<(), Error> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(directory)
        .and_then(|directory| directory.set_permissions(fs::Permissions::from_mode(0o700)))
        .map_err(io_error(directory))
}

/// Delete a tree of read-only directories without following a link or
/// changing permissions through one.
fn remove_tree(path: &Path) -> Result<(), Error> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error(path)(error)),
    };
    if !metadata.is_dir() {
        return fs::remove_file(path).map_err(io_error(path));
    }
    if metadata.permissions().mode() & 0o700 != 0o700 {
        make_writable(path)?;
    }
    for entry in fs::read_dir(path).map_err(io_error(path))? {
        remove_tree(&entry.map_err(io_error(path))?.path())?;
    }
    fs::remove_dir(path).map_err(io_error(path))
}

fn directory_entries(directory: &Path) -> Result<Vec<PathBuf>, Error> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(directory)(error)),
    };
    entries
        .map(|entry| Ok(entry.map_err(io_error(directory))?.path()))
        .collect()
}

impl ModuleStore {
    fn roots(&self, config_dir: &Path, dry_run: bool) -> Result<Roots, Error> {
        let mut roots = Roots {
            generations: BTreeSet::new(),
            digests: BTreeSet::new(),
        };
        roots.generations.extend(self.active_generation()?);
        let lock_path = config_dir.join("mesh.lock");
        match fs::symlink_metadata(&lock_path) {
            Ok(_) => roots.add_lock(&MeshLock::from_path(&lock_path)?)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&lock_path)(error)),
        }
        for (number, lock) in archived_locks(&config_dir.join("lock-history"))? {
            roots.generations.insert(number);
            roots.add_lock(&lock)?;
        }
        roots.generations.extend(self.pinned_generations(!dry_run)?);
        Ok(roots)
    }

    fn abandoned_staging(&self) -> Result<Vec<PathBuf>, Error> {
        let now = SystemTime::now();
        let mut abandoned = Vec::new();
        for path in directory_entries(&self.root.join(STAGING_DIR))? {
            let modified = fs::symlink_metadata(&path)
                .and_then(|metadata| metadata.modified())
                .map_err(io_error(&path))?;
            if now
                .duration_since(modified)
                .is_ok_and(|age| age >= STAGING_GRACE)
            {
                abandoned.push(path);
            }
        }
        Ok(abandoned)
    }

    fn collect(&self, config_dir: &Path, dry_run: bool) -> Result<StoreCollection, Error> {
        let activations = self.root.join(ACTIVATIONS_DIR);
        let objects = self.root.join(OBJECTS_DIR).join(SHA256_DIR);
        let trash = self.root.join(TRASH_DIR);

        let mut roots = self.roots(config_dir, dry_run)?;
        let published = named_directories(&activations, "activation generation", |name| {
            name.parse::<u64>()
                .ok()
                .filter(|number| name == number.to_string())
        })?;
        if let Some(active) = self.active_generation()?
            && !published.contains(&active)
        {
            return Err(Error::Validation(format!(
                "active module generation {active} has no snapshot in {}",
                activations.display()
            )));
        }
        // `MeshLock::next_generation` never reuses a published number.
        roots.generations.extend(published.last().copied());

        let mut report = StoreCollection {
            dry_run,
            ..Default::default()
        };
        for generation in published {
            if roots.generations.contains(&generation) {
                let snapshot = self.snapshot_metadata(generation)?;
                roots
                    .digests
                    .extend(snapshot.modules.into_values().map(|module| module.digest));
                report.retained_generations.push(generation);
            } else {
                report.reclaimed_bytes += tree_bytes(&activations.join(generation.to_string()))?;
                report.removed_generations.push(generation);
            }
        }
        let stored = named_directories(&objects, "module object", |name| {
            ContentDigest::parse(&format!("sha256:{name}"))
                .ok()
                .filter(|digest| digest.hex() == name)
        })?;
        for digest in stored {
            if roots.digests.contains(&digest) {
                report.retained_objects += 1;
            } else {
                report.reclaimed_bytes += tree_bytes(&objects.join(digest.hex()))?;
                report.removed_objects.push(digest);
            }
        }
        let mut leftovers = self.abandoned_staging()?;
        leftovers.extend(directory_entries(&trash)?);
        for path in &leftovers {
            report.reclaimed_bytes += tree_bytes(path)?;
        }
        report.removed_leftovers = leftovers.len();
        if dry_run {
            return Ok(report);
        }

        // Each entry leaves the store in one rename, so an interrupted
        // collection never leaves a partly deleted object under its digest.
        // Generations go first: no surviving snapshot names a removed object.
        ensure_real_directory(&trash, "module store trash")?;
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let discard = |from: PathBuf, label: &str| {
            let to = trash.join(format!("{label}-{}-{nonce}", std::process::id()));
            // Moving a directory to another parent rewrites its `..` entry,
            // which a read-only directory refuses. Its files stay read-only.
            make_writable(&from)?;
            fs::rename(&from, to).map_err(io_error(&from))
        };
        for generation in &report.removed_generations {
            discard(
                activations.join(generation.to_string()),
                &format!("activation-{generation}"),
            )?;
        }
        sync_directory(Some(&activations)).map_err(io_error(&activations))?;
        maybe_inject_failure("store.collect.after_generations")?;
        for digest in &report.removed_objects {
            discard(
                objects.join(digest.hex()),
                &format!("object-{}", digest.hex()),
            )?;
        }
        sync_directory(Some(&objects)).map_err(io_error(&objects))?;
        sync_directory(Some(&trash)).map_err(io_error(&trash))?;
        maybe_inject_failure("store.collect.after_objects")?;

        for path in leftovers.into_iter().chain(directory_entries(&trash)?) {
            remove_tree(&path)?;
        }
        sync_directory(Some(&trash)).map_err(io_error(&trash))?;
        Ok(report)
    }
}

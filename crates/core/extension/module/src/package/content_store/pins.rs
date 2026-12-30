//! Reader leases on activation generations.
//!
//! A process that loads a generation reads that generation's objects for as
//! long as it runs, without holding a package lock. It records the generation
//! in a pin file and keeps a shared `flock` on it until it exits, so a pin
//! outlives its process only as an unlocked file. Collection treats every
//! locked pin as a root; it and the next process to pin remove the unlocked
//! ones.

use super::{ActivationSnapshot, ModuleManifestError as Error, ModuleStore};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const PINS_DIR: &str = "pins";
const ACTIVE_READ_ATTEMPTS: usize = 8;

struct ProcessPin {
    path: PathBuf,
    file: File,
    generations: BTreeSet<u64>,
}

static PROCESS_PINS: Mutex<BTreeMap<PathBuf, ProcessPin>> = Mutex::new(BTreeMap::new());

fn same_file(path: &Path, file: &File) -> bool {
    match (fs::symlink_metadata(path), file.metadata()) {
        (Ok(linked), Ok(open)) => linked.ino() == open.ino() && linked.dev() == open.dev(),
        _ => false,
    }
}

fn flock(file: &File, mode: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: `file` is an open descriptor for the duration of the call.
        if unsafe { libc::flock(file.as_raw_fd(), mode) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Unlink the pins no process holds. Every new pin does this, so abandoned
/// ones do not accumulate between collections.
fn remove_abandoned(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            && file.metadata().is_ok_and(|metadata| metadata.is_file())
            && flock(&file, libc::LOCK_EX | libc::LOCK_NB).is_ok()
        {
            let _ = fs::remove_file(&path);
        }
    }
}

impl ProcessPin {
    fn create(directory: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);

        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !fs::symlink_metadata(directory)?.is_dir() {
            return Err(io::Error::other("module store pins must be a directory"));
        }
        for _ in 0..ACTIVE_READ_ATTEMPTS {
            let path = directory.join(format!(
                "{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let file = OpenOptions::new()
                .append(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)?;
            flock(&file, libc::LOCK_SH)?;
            // Whoever saw the file before it was locked took it for an
            // abandoned pin and unlinked it.
            if same_file(&path, &file) {
                remove_abandoned(directory);
                return Ok(Self {
                    path,
                    file,
                    generations: BTreeSet::new(),
                });
            }
        }
        Err(io::Error::other(
            "module store pin was removed repeatedly while it was created",
        ))
    }
}

impl ModuleStore {
    fn pins_dir(&self) -> PathBuf {
        self.root.join(PINS_DIR)
    }

    /// Keep `generation` and its objects out of collection until this
    /// process exits.
    pub(super) fn pin_generation(&self, generation: u64) -> io::Result<()> {
        let mut pins = PROCESS_PINS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A store that was deleted and created again has lost the pin file.
        if !pins
            .get(&self.root)
            .is_some_and(|pin| same_file(&pin.path, &pin.file))
        {
            pins.remove(&self.root);
            pins.insert(self.root.clone(), ProcessPin::create(&self.pins_dir())?);
        }
        let pin = pins.get_mut(&self.root).expect("inserted above");
        if pin.generations.contains(&generation) {
            return Ok(());
        }
        pin.file.write_all(format!("{generation}\n").as_bytes())?;
        pin.generations.insert(generation);
        Ok(())
    }

    /// The active snapshot, pinned for this process before its objects are
    /// verified.
    ///
    /// The pointer is read again after the pin is written. A collection that
    /// missed the pin holds the package locks, so the pointer it saw is the
    /// one read here and it kept that generation; one that starts later sees
    /// the pin.
    pub(in crate::package) fn pinned_active_snapshot(
        &self,
    ) -> Result<Option<ActivationSnapshot>, Error> {
        for _ in 0..ACTIVE_READ_ATTEMPTS {
            let Some(generation) = self.active_generation()? else {
                return Ok(None);
            };
            if let Err(error) = self.pin_generation(generation) {
                // A store this process cannot write to is one it cannot
                // collect either; reading it stays possible.
                if error.kind() == io::ErrorKind::PermissionDenied
                    || error.kind() == io::ErrorKind::ReadOnlyFilesystem
                {
                    tracing::debug!(store = %self.root.display(), %error, "module store generation is not pinned");
                } else {
                    tracing::warn!(store = %self.root.display(), %error, "module store generation is not pinned");
                }
                return self.activation_snapshot(generation).map(Some);
            }
            if self.active_generation()? == Some(generation) {
                return self.activation_snapshot(generation).map(Some);
            }
        }
        Err(Error::Validation(format!(
            "active module generation in {} kept changing while it was read",
            self.root.display()
        )))
    }

    /// Generations pinned by running processes. Pins whose process is gone
    /// are deleted when `remove_abandoned` is set.
    pub(super) fn pinned_generations(
        &self,
        remove_abandoned: bool,
    ) -> Result<BTreeSet<u64>, Error> {
        let directory = self.pins_dir();
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| Error::Io { path, source }
        };
        let mut generations = BTreeSet::new();
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(generations),
            Err(error) => return Err(io(&directory)(error)),
        };
        for entry in entries {
            let path = entry.map_err(io(&directory))?.path();
            let mut file = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io(&path)(error)),
            };
            if !file.metadata().map_err(io(&path))?.is_file() {
                return Err(Error::Validation(format!(
                    "module store pin {} must be a regular file",
                    path.display()
                )));
            }
            match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
                Ok(()) => {
                    if remove_abandoned {
                        fs::remove_file(&path).map_err(io(&path))?;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let mut content = String::new();
                    file.read_to_string(&mut content).map_err(io(&path))?;
                    for line in content.lines() {
                        generations.insert(line.parse::<u64>().map_err(|_| {
                            Error::Validation(format!(
                                "module store pin {} names an invalid generation",
                                path.display()
                            ))
                        })?);
                    }
                }
                Err(error) => return Err(io(&path)(error)),
            }
        }
        Ok(generations)
    }
}

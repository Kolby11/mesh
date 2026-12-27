use mesh_core_runtime::SandboxConfig;
use serde_json::{Map, Value};
use std::cell::{Cell, OnceCell};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use mlua::{Lua, LuaSerdeExt, Table, Value as LuaValue, Variadic};
use sha2::{Digest, Sha256};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const UNSUPPORTED_STORAGE_KEY: &str = "storage keys must be strings or numbers";
const STORAGE_SCHEMA_VERSION: u64 = 1;
const STORAGE_SCHEMA_KEY: &str = "schemaVersion";
const STORAGE_REVISION_KEY: &str = "revision";
const STORAGE_DATA_KEY: &str = "data";
const MAX_STORAGE_KEY_BYTES: usize = 256;

/// The least time between two writes of one document while its owner runs.
/// Each one syncs a file and its directory, and a script may change storage in
/// every callback.
pub(crate) const STORAGE_FLUSH_INTERVAL: Duration = Duration::from_secs(5);
/// How long a failed storage write waits before it is tried again.
pub(crate) const STORAGE_RETRY_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageKind {
    Frontend,
    Backend,
}

impl StorageKind {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Frontend => "frontend",
            Self::Backend => "backend",
        }
    }
}

impl fmt::Display for StorageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageScope {
    module_id: String,
    owner_id: String,
    kind: StorageKind,
    instance_id: String,
}

impl StorageScope {
    pub fn frontend(
        module_id: impl Into<String>,
        component_id: impl Into<String>,
        instance_id: impl Into<String>,
    ) -> Self {
        Self {
            module_id: module_id.into(),
            owner_id: component_id.into(),
            kind: StorageKind::Frontend,
            instance_id: instance_id.into(),
        }
    }

    pub fn backend(
        module_id: impl Into<String>,
        provider_id: impl Into<String>,
        instance_id: impl Into<String>,
    ) -> Self {
        Self {
            module_id: module_id.into(),
            owner_id: provider_id.into(),
            kind: StorageKind::Backend,
            instance_id: instance_id.into(),
        }
    }

    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn kind(&self) -> &StorageKind {
        &self.kind
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageDiagnostic {
    pub scope: StorageScope,
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct StorageManager {
    root: PathBuf,
    max_document_bytes: u64,
}

impl StorageManager {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::new_with_limit(root, SandboxConfig::default().storage_budget)
    }

    pub fn new_with_limit(root: impl Into<PathBuf>, max_document_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_document_bytes,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path_for_scope(&self, scope: &StorageScope) -> PathBuf {
        self.root
            .join("storage")
            .join("v1")
            .join(scope.kind.as_str())
            .join(scope_segment(&scope.module_id))
            .join(scope_segment(&scope.owner_id))
            .join(format!("{}.json", scope_segment(&scope.instance_id)))
    }

    /// The storage for `scope`. Its document is read on first use, so a
    /// component that never touches its storage costs no file access.
    pub fn open(&self, scope: StorageScope) -> ScopedStorage {
        ScopedStorage {
            root: self.root.clone(),
            path: self.path_for_scope(&scope),
            scope,
            state: OnceCell::new(),
            reported_diagnostics: Cell::new(0),
            dirty: false,
            scheduled: false,
            next_write: None,
            write_gate: Arc::default(),
            max_document_bytes: self.max_document_bytes,
        }
    }
}

impl ScopedStorage {
    fn load(&self) -> StorageState {
        let (scope, path) = (&self.scope, &self.path);
        let mut diagnostics = Vec::new();
        let (mut document, revision) = match ensure_storage_parent(&self.root, path.parent())
            .and_then(|_| StorageLock::acquire(&lock_path(path)))
        {
            Ok(_lock) => match load_or_recover(path, self.max_document_bytes) {
                Ok(loaded) => {
                    diagnostics.extend(loaded.diagnostics.into_iter().map(|reason| {
                        StorageDiagnostic {
                            scope: scope.clone(),
                            path: path.clone(),
                            reason,
                        }
                    }));
                    (loaded.document, loaded.revision)
                }
                Err(error) => {
                    diagnostics.push(StorageDiagnostic {
                        scope: scope.clone(),
                        path: path.clone(),
                        reason: format!("storage document could not be read: {error}"),
                    });
                    (Map::new(), 0)
                }
            },
            Err(error) => {
                diagnostics.push(StorageDiagnostic {
                    scope: scope.clone(),
                    path: path.clone(),
                    reason: format!("storage directory or lock is not secure: {error}"),
                });
                (Map::new(), 0)
            }
        };

        let oversized_keys = document
            .keys()
            .filter(|key| key.len() > MAX_STORAGE_KEY_BYTES)
            .count();
        if oversized_keys > 0 {
            document.retain(|key, _| key.len() <= MAX_STORAGE_KEY_BYTES);
            diagnostics.push(StorageDiagnostic {
                scope: scope.clone(),
                path: path.clone(),
                reason: format!(
                    "storage document discarded {oversized_keys} key(s) exceeding {MAX_STORAGE_KEY_BYTES} bytes"
                ),
            });
        }

        if serialized_document(&document, revision)
            .map(|bytes| bytes.len() as u64 > self.max_document_bytes)
            .unwrap_or(true)
        {
            diagnostics.push(StorageDiagnostic {
                scope: scope.clone(),
                path: path.clone(),
                reason: format!(
                    "storage document exceeds {} byte budget",
                    self.max_document_bytes
                ),
            });
            document = Map::new();
        }

        StorageState {
            revision,
            document,
            diagnostics,
        }
    }

    fn state(&self) -> &StorageState {
        self.state.get_or_init(|| self.load())
    }

    fn state_mut(&mut self) -> &mut StorageState {
        self.state();
        self.state.get_mut().expect("storage state was just loaded")
    }
}

#[derive(Debug, Clone)]
pub struct ScopedStorage {
    root: PathBuf,
    scope: StorageScope,
    path: PathBuf,
    state: OnceCell<StorageState>,
    /// Diagnostics already handed out, by [`Self::diagnostics`] or
    /// [`Self::take_unreported_diagnostics`].
    reported_diagnostics: Cell<usize>,
    dirty: bool,
    /// Queued on the writer thread and not yet picked up.
    scheduled: bool,
    /// The writer thread does not write again before this.
    next_write: Option<Instant>,
    /// Held for a whole [`flush_shared`], so a second flush waits for the first
    /// instead of failing on its revision.
    write_gate: Arc<Mutex<()>>,
    max_document_bytes: u64,
}

#[derive(Debug, Clone)]
struct StorageState {
    revision: u64,
    document: Map<String, Value>,
    diagnostics: Vec<StorageDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    #[error("storage document exceeds {limit} byte budget (attempted {attempted} bytes)")]
    QuotaExceeded { limit: u64, attempted: u64 },
    #[error("storage key exceeds {limit} byte budget (attempted {attempted} bytes)")]
    KeyTooLarge { limit: usize, attempted: usize },
    #[error("storage revision conflict (expected {expected}, found {actual})")]
    RevisionConflict { expected: u64, actual: u64 },
    #[error("storage I/O error: {0}")]
    Io(String),
    #[error("storage value could not be serialized: {0}")]
    Serialization(String),
}

impl ScopedStorage {
    pub fn scope(&self) -> &StorageScope {
        &self.scope
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reading the diagnostics loads the document and marks them reported.
    pub fn diagnostics(&self) -> &[StorageDiagnostic] {
        let diagnostics = &self.state().diagnostics;
        self.reported_diagnostics.set(diagnostics.len());
        diagnostics
    }

    /// Diagnostics recorded since they were last read, without loading a
    /// document that has not been used yet.
    pub fn take_unreported_diagnostics(&self) -> Vec<StorageDiagnostic> {
        let Some(state) = self.state.get() else {
            return Vec::new();
        };
        let unreported = state.diagnostics[self.reported_diagnostics.get()..].to_vec();
        self.reported_diagnostics.set(state.diagnostics.len());
        unreported
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn revision(&self) -> u64 {
        self.state().revision
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.state().document.get(key)
    }

    pub fn set(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        self.try_set(key, value).ok().flatten()
    }

    pub fn try_set(
        &mut self,
        key: impl Into<String>,
        value: Value,
    ) -> Result<Option<Value>, StorageError> {
        let key = key.into();
        if key.len() > MAX_STORAGE_KEY_BYTES {
            return Err(StorageError::KeyTooLarge {
                limit: MAX_STORAGE_KEY_BYTES,
                attempted: key.len(),
            });
        }
        let state = self.state_mut();
        let mut candidate = state.document.clone();
        let previous = candidate.insert(key.clone(), value);
        let attempted = serialized_document(&candidate, state.revision.saturating_add(1))
            .map_err(|error| StorageError::Serialization(error.to_string()))?;
        if attempted.len() as u64 > self.max_document_bytes {
            return Err(StorageError::QuotaExceeded {
                limit: self.max_document_bytes,
                attempted: attempted.len() as u64,
            });
        }
        let changed = candidate.get(&key) != previous.as_ref();
        self.state_mut().document = candidate;
        self.dirty |= changed;
        Ok(previous)
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let previous = self.state_mut().document.remove(key);
        if previous.is_some() {
            self.dirty = true;
        }
        previous
    }

    pub fn clear(&mut self) {
        let document = &mut self.state_mut().document;
        let had_entries = !document.is_empty();
        document.clear();
        if had_entries {
            self.dirty = true;
        }
    }

    pub fn snapshot(&self) -> Value {
        Value::Object(self.state().document.clone())
    }

    /// Replay candidate edits over the previous runtime's final revision.
    /// A later edit to the same key in the active runtime takes priority
    /// over speculative startup code. A foreign disk writer must still fail
    /// the ordinary revision check in StorageWrite::run.
    pub(crate) fn adopt_predecessor(&mut self, latest: &Self, baseline: Value) -> Vec<String> {
        let candidate = std::mem::replace(self, latest.clone());
        let Some(baseline) = baseline.as_object().filter(|_| candidate.dirty) else {
            return Vec::new();
        };
        let edits = &candidate.state().document;
        let mut merged = self.state().document.clone();
        let mut problems = Vec::new();
        for key in baseline.keys().chain(edits.keys().filter(|key| !baseline.contains_key(*key))) {
            let before = baseline.get(key);
            let staged = edits.get(key);
            if staged == before || staged == merged.get(key) {
                continue;
            }
            if merged.get(key) != before {
                problems.push(format!(
                    "storage handoff conflict for key {key:?}. Kept the active provider's later edit"
                ));
                continue;
            }
            match staged {
                Some(value) => { merged.insert(key.clone(), value.clone()); }
                None => { merged.remove(key); }
            }
        }
        if merged != self.state().document {
            match serialized_document(&merged, self.revision().saturating_add(1)) {
                Ok(bytes) if bytes.len() as u64 <= self.max_document_bytes => {
                    self.state_mut().document = merged;
                    self.dirty = true;
                }
                Ok(bytes) => problems.push(format!("storage handoff failed: {}", StorageError::QuotaExceeded {
                    limit: self.max_document_bytes,
                    attempted: bytes.len() as u64,
                })),
                Err(error) => problems.push(format!("storage handoff failed: {error}")),
            }
        }
        problems
    }

    pub fn persist(&mut self) -> Result<(), StorageError> {
        let mut diagnostics = Vec::new();
        let result = self.begin_write().run(&mut diagnostics);
        self.finish_write(result, diagnostics)
    }

    /// Detach the current document for writing. Changes made from here on are
    /// not part of it and mark the storage dirty again.
    fn begin_write(&mut self) -> StorageWrite {
        self.dirty = false;
        let state = self.state();
        StorageWrite {
            root: self.root.clone(),
            path: self.path.clone(),
            revision: state.revision,
            document: state.document.clone(),
            max_document_bytes: self.max_document_bytes,
        }
    }

    fn finish_write(
        &mut self,
        result: Result<u64, StorageError>,
        diagnostics: Vec<String>,
    ) -> Result<(), StorageError> {
        let (scope, path) = (self.scope.clone(), self.path.clone());
        let state = self.state_mut();
        state
            .diagnostics
            .extend(diagnostics.into_iter().map(|reason| StorageDiagnostic {
                scope: scope.clone(),
                path: path.clone(),
                reason,
            }));
        match result {
            Ok(revision) => {
                state.revision = revision;
                Ok(())
            }
            Err(error) => {
                self.dirty = true;
                Err(error)
            }
        }
    }

    /// Reserve the next background write. Returns when it is due, or `None`
    /// when nothing changed or a write is already queued.
    fn claim_write(&mut self, now: Instant) -> Option<Instant> {
        if !self.dirty || self.scheduled {
            return None;
        }
        self.scheduled = true;
        Some(self.next_write.map_or(now, |next| next.max(now)))
    }

    pub fn flush_if_dirty(&mut self) -> Result<bool, StorageError> {
        if !self.dirty {
            return Ok(false);
        }
        self.persist()?;
        Ok(true)
    }
}

/// A document detached from its [`ScopedStorage`], so that writing it does not
/// block the script that owns the storage.
struct StorageWrite {
    root: PathBuf,
    path: PathBuf,
    revision: u64,
    document: Map<String, Value>,
    max_document_bytes: u64,
}

impl StorageWrite {
    /// Replace the document on disk and return its new revision.
    fn run(&self, diagnostics: &mut Vec<String>) -> Result<u64, StorageError> {
        ensure_storage_parent(&self.root, self.path.parent()).map_err(storage_io)?;
        let _lock = StorageLock::acquire(&lock_path(&self.path)).map_err(storage_io)?;
        let loaded = load_or_recover(&self.path, self.max_document_bytes).map_err(storage_io)?;
        diagnostics.extend(loaded.diagnostics);
        if loaded.revision != self.revision {
            return Err(StorageError::RevisionConflict {
                expected: self.revision,
                actual: loaded.revision,
            });
        }

        let next_revision = self.revision.saturating_add(1);
        let bytes = serialized_document(&self.document, next_revision)
            .map_err(|error| StorageError::Serialization(error.to_string()))?;
        if bytes.len() as u64 > self.max_document_bytes {
            return Err(StorageError::QuotaExceeded {
                limit: self.max_document_bytes,
                attempted: bytes.len() as u64,
            });
        }
        let (temp_path, mut file) = create_storage_temporary(&self.path).map_err(storage_io)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);

            if fs::symlink_metadata(&self.path).is_ok() {
                ensure_secure_file(&self.path)?;
                fs::rename(&self.path, backup_path(&self.path))?;
            }
            fs::rename(&temp_path, &self.path)?;
            sync_storage_directory(self.path.parent().unwrap_or_else(|| Path::new(".")))
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&temp_path);
            return Err(storage_io(error));
        }
        Ok(next_revision)
    }
}

/// Write changed storage to disk on the calling thread, waiting for a
/// background write of the same storage first. The storage is locked only to
/// copy the document and to record the outcome.
pub(crate) fn flush_shared(storage: &Mutex<ScopedStorage>) -> Result<(), StorageError> {
    let gate = Arc::clone(&storage.lock().unwrap().write_gate);
    let _writing = gate.lock().unwrap_or_else(PoisonError::into_inner);
    let write = {
        let mut storage = storage.lock().unwrap();
        if !storage.dirty {
            return Ok(());
        }
        storage.begin_write()
    };
    let mut diagnostics = Vec::new();
    let result = write.run(&mut diagnostics);
    storage.lock().unwrap().finish_write(result, diagnostics)
}

/// Queue changed storage for the writer thread: at once, or
/// [`STORAGE_FLUSH_INTERVAL`] after its previous write. `report` receives
/// failures, which are retried after [`STORAGE_RETRY_INTERVAL`]. The writer
/// does not keep the storage alive; its owner flushes it when dropped.
pub(crate) fn schedule_write(storage: &Arc<Mutex<ScopedStorage>>, report: StorageDiagnosticSink) {
    let Some(due) = storage.lock().unwrap().claim_write(Instant::now()) else {
        return;
    };
    let write = ScheduledWrite {
        storage: Arc::downgrade(storage),
        report,
    };
    let queued = storage_writer().is_some_and(|writer| writer.send((due, write)).is_ok());
    if !queued {
        storage.lock().unwrap().scheduled = false;
    }
}

struct ScheduledWrite {
    storage: Weak<Mutex<ScopedStorage>>,
    report: StorageDiagnosticSink,
}

impl ScheduledWrite {
    /// Write the storage. Returns when to run again after a failure.
    fn run(&self, now: Instant) -> Option<Instant> {
        let storage = self.storage.upgrade()?;
        {
            let mut storage = storage.lock().unwrap();
            storage.scheduled = false;
            storage.next_write = Some(now + STORAGE_FLUSH_INTERVAL);
        }
        let error = flush_shared(&storage).err()?;
        (self.report)(format!("storage persistence failed: {error}"));
        let mut storage = storage.lock().unwrap();
        storage.next_write = Some(now + STORAGE_RETRY_INTERVAL);
        storage.claim_write(now)
    }
}

type WriteQueue = mpsc::Sender<(Instant, ScheduledWrite)>;

fn storage_writer() -> Option<&'static WriteQueue> {
    static WRITER: OnceLock<Option<WriteQueue>> = OnceLock::new();
    WRITER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .name("mesh-storage".into())
                .spawn(move || run_storage_writer(&receiver))
                .ok()
                .map(|_| sender)
        })
        .as_ref()
}

fn run_storage_writer(queue: &mpsc::Receiver<(Instant, ScheduledWrite)>) {
    let mut waiting: Vec<(Instant, ScheduledWrite)> = Vec::new();
    loop {
        let received = match waiting.iter().map(|(due, _)| *due).min() {
            None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(due) => queue.recv_timeout(due.saturating_duration_since(Instant::now())),
        };
        match received {
            Ok(write) => waiting.push(write),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) =
            waiting.into_iter().partition(|(due, _)| *due <= now);
        waiting = later;
        for (_, write) in due {
            if let Some(retry) = write.run(now) {
                waiting.push((retry, write));
            }
        }
    }
}

#[derive(Debug)]
struct LoadedStorage {
    document: Map<String, Value>,
    revision: u64,
    diagnostics: Vec<String>,
}

#[derive(Debug)]
struct PersistedStorage {
    document: Map<String, Value>,
    revision: u64,
}

#[derive(Debug)]
struct StorageLock {
    file: File,
}

impl StorageLock {
    fn acquire(path: &Path) -> io::Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(io::Error::other(format!(
                        "storage lock is not a regular file: {}",
                        path.display()
                    )));
                }
                ensure_owned(&metadata, path)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            options.mode(0o600);
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path)?;
        ensure_secure_file(path)?;
        #[cfg(unix)]
        {
            let result =
                unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_EX) };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self { file })
    }
}

impl Drop for StorageLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            let _ = libc::flock(std::os::fd::AsRawFd::as_raw_fd(&self.file), libc::LOCK_UN);
        }
    }
}

fn storage_io(error: io::Error) -> StorageError {
    StorageError::Io(error.to_string())
}

fn serialized_document(
    document: &Map<String, Value>,
    revision: u64,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(&serde_json::json!({
        STORAGE_SCHEMA_KEY: STORAGE_SCHEMA_VERSION,
        STORAGE_REVISION_KEY: revision,
        STORAGE_DATA_KEY: Value::Object(document.clone()),
    }))
}

fn decode_document(bytes: &[u8]) -> Result<PersistedStorage, String> {
    let value = serde_json::from_slice::<Value>(bytes).map_err(|error| error.to_string())?;
    let Value::Object(mut map) = value else {
        return Err("storage document root is not a JSON object".to_string());
    };

    let is_envelope = map
        .get(STORAGE_SCHEMA_KEY)
        .and_then(Value::as_u64)
        .is_some_and(|version| version == STORAGE_SCHEMA_VERSION)
        && map.contains_key(STORAGE_DATA_KEY);
    if !is_envelope {
        return Ok(PersistedStorage {
            document: map,
            revision: 0,
        });
    }

    let revision = map
        .remove(STORAGE_REVISION_KEY)
        .and_then(|value| value.as_u64())
        .ok_or_else(|| "storage envelope has no valid revision".to_string())?;
    let data = map
        .remove(STORAGE_DATA_KEY)
        .ok_or_else(|| "storage envelope has no data object".to_string())?;
    let Value::Object(document) = data else {
        return Err("storage envelope data is not a JSON object".to_string());
    };
    Ok(PersistedStorage { document, revision })
}

fn load_or_recover(path: &Path, max_document_bytes: u64) -> io::Result<LoadedStorage> {
    match read_storage_file(path, max_document_bytes) {
        Ok(Some(document)) => Ok(LoadedStorage {
            document: document.document,
            revision: document.revision,
            diagnostics: Vec::new(),
        }),
        Ok(None) => recover_missing_storage(path, max_document_bytes),
        Err(primary_error) => {
            let mut recovered = recover_missing_storage(path, max_document_bytes)?;
            if recovered.revision == 0 && recovered.document.is_empty() {
                recovered.diagnostics.insert(
                    0,
                    format!("primary storage document was unusable: {primary_error}"),
                );
            } else {
                recovered.diagnostics.insert(
                    0,
                    format!("storage document recovered after primary failure: {primary_error}"),
                );
            }
            Ok(recovered)
        }
    }
}

fn recover_missing_storage(path: &Path, max_document_bytes: u64) -> io::Result<LoadedStorage> {
    let backup = backup_path(path);
    if let Ok(Some(document)) = read_storage_file(&backup, max_document_bytes) {
        let mut diagnostics = vec!["storage document recovered from its backup".to_string()];
        if fs::symlink_metadata(path).is_ok() {
            let corrupt = corrupt_path(path);
            if let Err(error) = fs::rename(path, &corrupt) {
                diagnostics.push(format!(
                    "could not preserve the damaged primary storage document: {error}"
                ));
            }
        }
        fs::rename(&backup, path)?;
        sync_storage_directory(path.parent().unwrap_or_else(|| Path::new(".")))?;
        return Ok(LoadedStorage {
            document: document.document,
            revision: document.revision,
            diagnostics,
        });
    }

    if let Some((temporary, document)) = recover_temporary(path, max_document_bytes)? {
        fs::rename(&temporary, path)?;
        sync_storage_directory(path.parent().unwrap_or_else(|| Path::new(".")))?;
        return Ok(LoadedStorage {
            document: document.document,
            revision: document.revision,
            diagnostics: vec!["storage document recovered from an interrupted write".to_string()],
        });
    }

    if fs::symlink_metadata(path).is_ok() {
        let corrupt = corrupt_path(path);
        fs::rename(path, &corrupt)?;
    }

    Ok(LoadedStorage {
        document: Map::new(),
        revision: 0,
        diagnostics: Vec::new(),
    })
}

fn recover_temporary(
    path: &Path,
    max_document_bytes: u64,
) -> io::Result<Option<(PathBuf, PersistedStorage)>> {
    let Some(parent) = path.parent() else {
        return Ok(None);
    };
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let prefix = format!(".{file_name}.tmp-");
    let mut candidates = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if !entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(prefix.as_bytes())
        {
            continue;
        }
        let candidate = entry.path();
        if let Ok(Some(document)) = read_storage_file(&candidate, max_document_bytes) {
            candidates.push((candidate, document));
        }
    }
    Ok(candidates
        .into_iter()
        .max_by_key(|(_, document)| document.revision))
}

fn read_storage_file(path: &Path, max_document_bytes: u64) -> io::Result<Option<PersistedStorage>> {
    let Some(metadata) = secure_existing_file(path)? else {
        return Ok(None);
    };
    if metadata.len() > max_document_bytes {
        return Err(io::Error::other(format!(
            "storage document exceeds {max_document_bytes} byte budget"
        )));
    }
    let bytes = fs::read(path)?;
    decode_document(&bytes).map(Some).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("storage document could not be decoded: {error}"),
        )
    })
}

fn ensure_storage_parent(root: &Path, parent: Option<&Path>) -> io::Result<()> {
    let parent = parent.ok_or_else(|| io::Error::other("storage path has no parent"))?;
    ensure_secure_directory(root)?;
    let relative = parent
        .strip_prefix(root)
        .map_err(|_| io::Error::other("storage path escaped its root"))?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(component) = component else {
            return Err(io::Error::other(
                "storage path contains a non-normal component",
            ));
        };
        current.push(component);
        ensure_secure_directory(&current)?;
    }
    Ok(())
}

fn ensure_secure_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(io::Error::other(format!(
                    "storage directory is not a real directory: {}",
                    path.display()
                )));
            }
            ensure_owned(&metadata, path)?;
            set_directory_permissions(path)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => create_directory_tree(path),
        Err(error) => Err(error),
    }
}

fn create_directory_tree(path: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(io::Error::other(format!(
                        "storage directory ancestor is not a real directory: {}",
                        current.display()
                    )));
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(current.clone());
                current = current
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
            }
            Err(error) => return Err(error),
        }
    }

    for directory in missing.into_iter().rev() {
        match fs::create_dir(&directory) {
            Ok(()) => set_directory_permissions(&directory)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                ensure_secure_directory(&directory)?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn ensure_secure_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(io::Error::other(format!(
            "storage path is not a regular file: {}",
            path.display()
        )));
    }
    ensure_owned(&metadata, path)?;
    set_file_permissions(path)
}

fn secure_existing_file(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure_secure_file(path)?;
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn ensure_owned(metadata: &fs::Metadata, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let owner = unsafe { libc::geteuid() } as u32;
        if metadata.uid() != owner {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "storage path is not owned by the current user: {}",
                    path.display()
                ),
            ));
        }
    }
    let _ = metadata;
    let _ = path;
    Ok(())
}

fn set_directory_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    let _ = path;
    Ok(())
}

fn set_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    let _ = path;
    Ok(())
}

fn create_storage_temporary(path: &Path) -> io::Result<(PathBuf, File)> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("storage path has no parent"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("storage.json");
    for _ in 0..128 {
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(
            ".{file_name}.tmp-{}-{sequence}",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            options.mode(0o600);
        }
        match options.open(&temporary) {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "could not allocate a unique storage temporary file in {}",
            parent.display()
        ),
    ))
}

fn sync_storage_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

fn lock_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("storage.json");
    path.with_file_name(format!(".{file_name}.lock"))
}

fn backup_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("storage.json");
    path.with_file_name(format!(".{file_name}.bak"))
}

fn corrupt_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("storage.json");
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(
        ".{file_name}.corrupt-{}-{sequence}",
        std::process::id()
    ))
}

pub type StorageDiagnosticSink = Arc<dyn Fn(String) + Send + Sync>;
pub type StorageKeySink = Arc<dyn Fn(&str) + Send + Sync>;
pub type StorageWriteGuard = Arc<dyn Fn() -> mlua::Result<()> + Send + Sync>;
pub type StorageCharge = Arc<dyn Fn(usize) -> mlua::Result<()> + Send + Sync>;

pub fn create_lua_storage_table(
    lua: &Lua,
    storage: Arc<Mutex<ScopedStorage>>,
    diagnostic_sink: StorageDiagnosticSink,
    read_sink: StorageKeySink,
    write_sink: StorageKeySink,
) -> mlua::Result<Table> {
    create_lua_storage_table_with_write_guard(
        lua,
        storage,
        diagnostic_sink,
        read_sink,
        write_sink,
        Arc::new(|| Ok(())),
    )
}

pub fn create_lua_storage_table_with_write_guard(
    lua: &Lua,
    storage: Arc<Mutex<ScopedStorage>>,
    diagnostic_sink: StorageDiagnosticSink,
    read_sink: StorageKeySink,
    write_sink: StorageKeySink,
    write_guard: StorageWriteGuard,
) -> mlua::Result<Table> {
    create_lua_storage_table_with_write_guard_and_charge(
        lua,
        storage,
        diagnostic_sink,
        read_sink,
        write_sink,
        write_guard,
        Arc::new(|_| Ok(())),
    )
}

pub fn create_lua_storage_table_with_write_guard_and_charge(
    lua: &Lua,
    storage: Arc<Mutex<ScopedStorage>>,
    diagnostic_sink: StorageDiagnosticSink,
    read_sink: StorageKeySink,
    write_sink: StorageKeySink,
    write_guard: StorageWriteGuard,
    charge: StorageCharge,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;

    // The document loads on first use; its load diagnostics reach the sink
    // from whichever operation loaded it.
    let report = {
        let diagnostic_sink = Arc::clone(&diagnostic_sink);
        Arc::new(move |storage: &ScopedStorage| {
            for diagnostic in storage.take_unreported_diagnostics() {
                diagnostic_sink(diagnostic.reason);
            }
        })
    };
    let snapshot_storage = Arc::clone(&storage);
    let snapshot_report = Arc::clone(&report);
    table.set(
        "snapshot",
        lua.create_function(move |lua, _args: Variadic<LuaValue>| {
            let storage = snapshot_storage.lock().unwrap();
            let snapshot = storage.snapshot();
            snapshot_report(&storage);
            drop(storage);
            lua.to_value(&snapshot)
        })?,
    )?;

    let index_storage = Arc::clone(&storage);
    let index_diagnostics = Arc::clone(&diagnostic_sink);
    let index_report = Arc::clone(&report);
    metatable.set(
        "__index",
        lua.create_function(move |lua, (_table, key): (Table, LuaValue)| {
            with_storage_key_from_lua(&key, &index_diagnostics, |key| {
                read_sink(key);
                let storage = index_storage.lock().unwrap();
                let value = match storage.get(key) {
                    Some(value) => lua.to_value(value),
                    None => Ok(LuaValue::Nil),
                };
                index_report(&storage);
                value
            })?
            .map_or(Ok(LuaValue::Nil), Ok)
        })?,
    )?;

    let newindex_storage = Arc::clone(&storage);
    let charge_storage = Arc::clone(&storage);
    let charge = charge;
    metatable.set(
        "__newindex",
        lua.create_function(
            move |lua, (_table, key, value): (Table, LuaValue, LuaValue)| {
                write_guard()?;
                report(&newindex_storage.lock().unwrap());
                with_storage_key_from_lua(&key, &diagnostic_sink, |key| {
                    if matches!(value, LuaValue::Nil) {
                        let mut storage = newindex_storage.lock().unwrap();
                        let previous = storage.remove(key);
                        let attempted_bytes = serde_json::to_vec(&storage.snapshot())
                            .map_err(mlua::Error::external)?
                            .len();
                        if let Err(error) = charge(attempted_bytes) {
                            if let Some(previous) = previous {
                                let _ = storage.try_set(key, previous);
                            }
                            return Err(error);
                        }
                        drop(storage);
                        write_sink(key);
                        return Ok(());
                    }

                    match lua.from_value::<Value>(value) {
                        Ok(value) => {
                            let previous =
                                match newindex_storage.lock().unwrap().try_set(key, value) {
                                    Ok(previous) => previous,
                                    Err(error) => {
                                        diagnostic_sink(error.to_string());
                                        return Err(mlua::Error::external(error));
                                    }
                                };
                            let attempted = charge_storage.lock().unwrap().snapshot();
                            let attempted_bytes = serde_json::to_vec(&attempted)
                                .map_err(mlua::Error::external)?
                                .len();
                            if let Err(error) = charge(attempted_bytes) {
                                let mut storage = newindex_storage.lock().unwrap();
                                match previous {
                                    Some(previous) => {
                                        let _ = storage.try_set(key, previous);
                                    }
                                    None => {
                                        storage.remove(key);
                                    }
                                }
                                return Err(error);
                            }
                            write_sink(key)
                        }
                        Err(error) => {
                            let message =
                                format!("unsupported storage value for key '{key}': {error}");
                            diagnostic_sink(message.clone());
                            return Err(mlua::Error::runtime(message));
                        }
                    }
                    Ok(())
                })?
                .ok_or_else(|| mlua::Error::runtime(UNSUPPORTED_STORAGE_KEY))
            },
        )?,
    )?;

    table.set_metatable(Some(metatable))?;
    Ok(table)
}

fn with_storage_key_from_lua<R>(
    value: &LuaValue,
    diagnostic_sink: &StorageDiagnosticSink,
    f: impl FnOnce(&str) -> mlua::Result<R>,
) -> mlua::Result<Option<R>> {
    match value {
        LuaValue::String(value) => f(value.to_str()?.as_ref()).map(Some),
        LuaValue::Integer(value) => {
            let key = value.to_string();
            f(&key).map(Some)
        }
        LuaValue::Number(value) => {
            let key = value.to_string();
            f(&key).map(Some)
        }
        _ => {
            diagnostic_sink(UNSUPPORTED_STORAGE_KEY.to_string());
            Ok(None)
        }
    }
}

fn scope_segment(raw: &str) -> String {
    let mut readable = String::new();
    for character in raw.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            readable.push(character);
        } else {
            readable.push('_');
        }
        if readable.len() >= 48 {
            break;
        }
    }

    let readable = readable.trim_matches('.');
    let readable = if readable.is_empty() {
        "scope"
    } else {
        readable
    };
    let mut digest = Sha256::new();
    digest.update(raw.as_bytes());
    format!("{readable}--{:x}", digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn background_writes_keep_changes_made_while_one_runs() {
        let manager = StorageManager::new(temp_root("background-overlap"));
        let scope = StorageScope::frontend("notes", "island", "0");
        let mut storage = manager.open(scope.clone());
        storage.set("note", json!("first"));

        let write = storage.begin_write();
        storage.set("note", json!("second"));
        let result = write.run(&mut Vec::new());
        storage.finish_write(result, Vec::new()).unwrap();

        assert_eq!(manager.open(scope.clone()).get("note"), Some(&json!("first")));
        assert!(storage.flush_if_dirty().unwrap(), "the later change is unwritten");
        assert_eq!(manager.open(scope).get("note"), Some(&json!("second")));
    }

    #[test]
    fn background_writes_are_spaced_and_a_failed_one_is_retried_later() {
        let root = temp_root("background-interval");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::frontend("notes", "island", "0");
        let storage = Arc::new(Mutex::new(manager.open(scope.clone())));
        let reports = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&reports);
        let write = ScheduledWrite {
            storage: Arc::downgrade(&storage),
            report: Arc::new(move |reason| sink.lock().unwrap().push(reason)),
        };
        let claim = |now| storage.lock().unwrap().claim_write(now);
        let set = |value: i64| storage.lock().unwrap().set("count", json!(value));
        let start = Instant::now();

        assert_eq!(claim(start), None, "nothing changed");
        set(1);
        assert_eq!(claim(start), Some(start));
        assert_eq!(claim(start), None, "one queued write covers later changes");
        assert_eq!(write.run(start), None);
        assert_eq!(manager.open(scope.clone()).get("count"), Some(&json!(1)));

        set(2);
        let due = start + STORAGE_FLUSH_INTERVAL;
        assert_eq!(claim(start + Duration::from_secs(1)), Some(due));

        fs::remove_dir_all(&root).unwrap();
        fs::write(&root, "not a directory").unwrap();
        let retry = due + STORAGE_RETRY_INTERVAL;
        assert_eq!(write.run(due), Some(retry));
        assert!(reports.lock().unwrap()[0].contains("storage persistence failed"));
        set(3);
        assert_eq!(claim(due), None, "the retry covers later changes");

        drop(storage);
        assert_eq!(write.run(retry), None, "the owner flushes what it drops");
        let _ = fs::remove_file(root);
    }

    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mesh-storage-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn paths_are_deterministic_sanitized_and_scope_isolated() {
        let root = temp_root("paths");
        let manager = StorageManager::new(&root);
        let first = StorageScope::frontend("module/one", "component:main", "instance 1");
        let second = StorageScope::frontend("module/one", "component:main", "instance 2");
        let first_path = manager.path_for_scope(&first);

        assert_eq!(first_path, manager.path_for_scope(&first));
        assert_ne!(first_path, manager.path_for_scope(&second));
        assert!(first_path.starts_with(&root));
        assert!(!first_path.to_string_lossy().contains("module/one"));
        assert!(first_path.to_string_lossy().ends_with(".json"));
    }

    #[test]
    fn opening_storage_touches_no_files_until_it_is_used() {
        let root = temp_root("lazy-open");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::frontend("@mesh/settings", "glass-button", "7");
        let storage = manager.open(scope.clone());
        assert!(!root.exists(), "open alone creates nothing");
        assert!(storage.take_unreported_diagnostics().is_empty());
        assert_eq!(storage.get("missing"), None);
        assert!(manager.path_for_scope(&scope).parent().unwrap().exists());
    }

    #[test]
    fn document_operations_update_the_in_memory_snapshot() {
        let root = temp_root("ops");
        let manager = StorageManager::new(root);
        let mut storage = manager.open(StorageScope::backend("network", "wifi", "default"));

        assert!(storage.diagnostics().is_empty());
        assert_eq!(storage.get("enabled"), None);

        storage.set("enabled", json!(true));
        storage.set("name", json!("Home"));
        assert_eq!(storage.get("enabled"), Some(&json!(true)));
        assert_eq!(storage.remove("name"), Some(json!("Home")));
        assert_eq!(storage.snapshot(), json!({ "enabled": true }));

        storage.clear();
        assert_eq!(storage.snapshot(), json!({}));
    }

    #[test]
    fn persist_writes_document_that_can_be_reloaded() {
        let root = temp_root("persist");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::frontend("clock", "face", "panel-1");
        let mut storage = manager.open(scope.clone());

        storage.set("timezone", json!("Europe/Bratislava"));
        storage.set("show_seconds", json!(false));
        storage.persist().unwrap();

        let reloaded = manager.open(scope);
        assert!(reloaded.diagnostics().is_empty());
        assert_eq!(
            reloaded.snapshot(),
            json!({ "show_seconds": false, "timezone": "Europe/Bratislava" })
        );
    }

    #[test]
    fn corrupt_document_recovers_with_diagnostic_and_empty_state() {
        let root = temp_root("corrupt");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("audio", "pipewire", "default");
        let path = manager.path_for_scope(&scope);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not-json").unwrap();

        let storage = manager.open(scope);
        assert_eq!(storage.snapshot(), json!({}));
        assert_eq!(storage.diagnostics().len(), 1);
        assert!(
            storage.diagnostics()[0]
                .reason
                .contains("could not be decoded")
        );
    }

    #[test]
    fn persist_replaces_previous_valid_document_atomically() {
        let root = temp_root("atomic");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("theme", "palette", "default");
        let mut storage = manager.open(scope.clone());
        storage.set("version", json!(1));
        storage.persist().unwrap();

        let mut reloaded = manager.open(scope.clone());
        reloaded.set("version", json!(2));
        reloaded.persist().unwrap();

        let final_document = manager.open(scope);
        assert_eq!(final_document.get("version"), Some(&json!(2)));
        assert!(final_document.diagnostics().is_empty());
    }

    #[test]
    fn same_key_is_private_between_scopes() {
        let root = temp_root("private");
        let manager = StorageManager::new(&root);
        let first_scope = StorageScope::frontend("module", "component", "one");
        let second_scope = StorageScope::frontend("module", "component", "two");
        let mut first = manager.open(first_scope.clone());
        let mut second = manager.open(second_scope.clone());

        first.set("value", json!("first"));
        second.set("value", json!("second"));
        first.persist().unwrap();
        second.persist().unwrap();

        assert_eq!(
            manager.open(first_scope).get("value"),
            Some(&json!("first"))
        );
        assert_eq!(
            manager.open(second_scope).get("value"),
            Some(&json!("second"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn storage_paths_use_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_root("permissions");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("audio", "pipewire", "default");
        let mut storage = manager.open(scope);
        storage.set("volume", json!(42));
        storage.persist().unwrap();

        let path = storage.path().to_path_buf();
        assert_eq!(
            fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&lock_path(&path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&backup_path(&path)).is_err(),
            true,
            "the first committed document has no previous revision"
        );
    }

    #[test]
    fn storage_creates_missing_parent_directories_securely() {
        let root = temp_root("parent-chain").join("nested").join("runtime");
        let manager = StorageManager::new(&root);
        let mut storage = manager.open(StorageScope::backend("audio", "pipewire", "default"));
        storage.set("volume", json!(42));
        storage.persist().unwrap();

        assert!(root.is_dir());
        assert!(root.join("storage/v1/backend").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn storage_does_not_follow_a_symlinked_primary() {
        use std::os::unix::fs::symlink;

        let root = temp_root("symlink");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("audio", "pipewire", "default");
        let path = manager.path_for_scope(&scope);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = root.join("outside.json");
        fs::write(&target, "{\"outside\":true}").unwrap();
        symlink(&target, &path).unwrap();

        let storage = manager.open(scope);
        assert_eq!(storage.snapshot(), json!({}));
        assert!(
            storage
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.reason.contains("not a regular file"))
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"outside\":true}");
        assert!(!path.exists());
    }

    #[test]
    fn stale_writers_are_rejected_by_revision() {
        let root = temp_root("revision");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("network", "wifi", "default");
        let mut first = manager.open(scope.clone());
        let mut second = manager.open(scope.clone());
        // Both writers read the document before either writes.
        assert_eq!((first.revision(), second.revision()), (0, 0));

        first.set("owner", json!("first"));
        first.persist().unwrap();
        assert_eq!(first.revision(), 1);

        second.set("owner", json!("second"));
        let error = second.persist().unwrap_err();
        assert_eq!(
            error,
            StorageError::RevisionConflict {
                expected: 0,
                actual: 1
            }
        );
        assert_eq!(manager.open(scope).get("owner"), Some(&json!("first")));
    }

    #[test]
    fn interrupted_replace_recovers_the_last_committed_revision() {
        let root = temp_root("recovery");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("theme", "palette", "default");
        let mut storage = manager.open(scope.clone());
        storage.set("version", json!(1));
        storage.persist().unwrap();
        storage.set("version", json!(2));
        storage.persist().unwrap();

        let path = manager.path_for_scope(&scope);
        let backup = backup_path(&path);
        fs::remove_file(&backup).unwrap();
        fs::rename(&path, &backup).unwrap();

        let recovered = manager.open(scope);
        assert_eq!(recovered.revision(), 2);
        assert_eq!(recovered.get("version"), Some(&json!(2)));
        assert!(
            recovered
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.reason.contains("recovered from its backup"))
        );
    }

    #[test]
    fn interrupted_write_recovers_a_fully_written_temporary_revision() {
        let root = temp_root("temporary-recovery");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::backend("theme", "palette", "default");
        let path = manager.path_for_scope(&scope);
        // Loading creates the storage directory.
        let _ = manager.open(scope.clone()).revision();
        let (temporary, mut file) = create_storage_temporary(&path).unwrap();
        file.write_all(
            &serialized_document(&Map::from_iter([(String::from("version"), json!(2))]), 2)
                .unwrap(),
        )
        .unwrap();
        file.sync_all().unwrap();
        drop(file);

        let unrelated = path.parent().unwrap().join(".other.json.tmp-0-0");
        fs::write(
            unrelated,
            serialized_document(&Map::from_iter([(String::from("version"), json!(99))]), 99)
                .unwrap(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let name = std::ffi::OsString::from_vec(b".unrelated-\xff.json.tmp-0-0".to_vec());
            fs::write(path.parent().unwrap().join(name), b"invalid").unwrap();
        }

        let recovered = manager.open(scope);
        assert_eq!(recovered.revision(), 2);
        assert_eq!(recovered.get("version"), Some(&json!(2)));
        assert!(
            recovered
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.reason.contains("interrupted write"))
        );
        assert!(!temporary.exists());
    }

    #[test]
    fn key_and_path_bounds_are_enforced() {
        let root = temp_root("bounds");
        let manager = StorageManager::new_with_limit(&root, 256);
        let long_scope = "x".repeat(4_096);
        let scope = StorageScope::frontend(&long_scope, &long_scope, &long_scope);
        let path = manager.path_for_scope(&scope);
        assert!(path.to_string_lossy().len() < 512);

        let mut storage = manager.open(StorageScope::backend("module", "owner", "default"));
        let error = storage
            .try_set("k".repeat(MAX_STORAGE_KEY_BYTES + 1), json!(true))
            .unwrap_err();
        assert_eq!(
            error,
            StorageError::KeyTooLarge {
                limit: MAX_STORAGE_KEY_BYTES,
                attempted: MAX_STORAGE_KEY_BYTES + 1
            }
        );
    }

    #[test]
    fn legacy_documents_migrate_to_revisioned_envelopes() {
        let root = temp_root("migration");
        let manager = StorageManager::new(&root);
        let scope = StorageScope::frontend("module", "component", "default");
        let path = manager.path_for_scope(&scope);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            serde_json::to_vec(&json!({ "legacy": true })).unwrap(),
        )
        .unwrap();

        let mut storage = manager.open(scope.clone());
        assert_eq!(storage.revision(), 0);
        storage.persist().unwrap();
        let raw: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(raw[STORAGE_SCHEMA_KEY], json!(STORAGE_SCHEMA_VERSION));
        assert_eq!(raw[STORAGE_REVISION_KEY], json!(1));
        assert_eq!(raw[STORAGE_DATA_KEY]["legacy"], json!(true));
    }

    #[test]
    fn lua_snapshot_method_does_not_track_storage_key_read() {
        let lua = Lua::new();
        let root = temp_root("lua-snapshot-method");
        let manager = StorageManager::new(root);
        let mut scoped = manager.open(StorageScope::frontend("module", "component", "one"));
        scoped.set("theme", json!("dark"));
        let reads = Arc::new(Mutex::new(Vec::new()));
        let read_sink = {
            let reads = Arc::clone(&reads);
            Arc::new(move |key: &str| reads.lock().unwrap().push(key.to_string()))
        };
        let storage = create_lua_storage_table(
            &lua,
            Arc::new(Mutex::new(scoped)),
            Arc::new(|_| {}),
            read_sink,
            Arc::new(|_| {}),
        )
        .unwrap();
        lua.globals().set("storage", storage).unwrap();

        let theme: String = lua.load("return storage:snapshot().theme").eval().unwrap();

        assert_eq!(theme, "dark");
        assert!(
            reads.lock().unwrap().is_empty(),
            "looking up the table-owned snapshot method should not be tracked as a storage key read"
        );
    }

    #[test]
    fn lua_deletion_releases_storage_charge() {
        let lua = Lua::new();
        let manager = StorageManager::new(temp_root("lua-delete-charge"));
        let scoped = manager.open(StorageScope::backend("module", "provider", "one"));
        let charged = Arc::new(Mutex::new(0));
        let observed = Arc::clone(&charged);
        let storage = create_lua_storage_table_with_write_guard_and_charge(
            &lua, Arc::new(Mutex::new(scoped)), Arc::new(|_| {}), Arc::new(|_| {}),
            Arc::new(|_| {}), Arc::new(|| Ok(())), Arc::new(move |bytes| {
                *observed.lock().unwrap() = bytes;
                Ok(())
            }),
        ).unwrap();
        lua.globals().set("storage", storage).unwrap();
        lua.load("storage.value = string.rep('x', 100)").exec().unwrap();
        assert!(*charged.lock().unwrap() > 100);
        lua.load("storage.value = nil").exec().unwrap();
        assert_eq!(*charged.lock().unwrap(), 2);
        lua.load("storage.absent = nil").exec().unwrap();
        assert_eq!(*charged.lock().unwrap(), 2);
    }
}

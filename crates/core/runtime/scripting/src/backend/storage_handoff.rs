use crate::storage::{ScopedStorage, StorageManager, StorageScope};
use crate::util::default_runtime_storage_root;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// A shell-owned handle to one generation of a provider's storage.
#[derive(Clone, Debug)]
pub struct BackendStorage {
    module_id: String,
    document: Arc<Mutex<ScopedStorage>>,
    committed: watch::Sender<bool>,
    retired: watch::Receiver<()>,
}

/// The runtime side of a storage handoff. Its lifetime includes the stop hook
/// and final flush, even when the runtime task is cancelled.
pub struct BackendStorageSession {
    document: Arc<Mutex<ScopedStorage>>,
    predecessor: Option<BackendStorage>,
    baseline: Option<Value>,
    committed: watch::Receiver<bool>,
    _lifetime: watch::Sender<()>,
}

impl BackendStorage {
    /// Allocate a generation without reading disk or taking the outgoing
    /// provider's storage lock on the shell thread.
    pub fn prepare(module_id: &str, predecessor: Option<&Self>) -> (Self, BackendStorageSession) {
        Self::prepare_in(module_id, predecessor, default_runtime_storage_root())
    }

    /// Prepare a generation in an explicit storage root. Prior generations
    /// in a different root cannot supply the incoming document.
    pub fn prepare_in(
        module_id: &str,
        predecessor: Option<&Self>,
        root: PathBuf,
    ) -> (Self, BackendStorageSession) {
        let predecessor = predecessor
            .filter(|old| old.can_handoff_to(module_id))
            .cloned();
        let storage =
            StorageManager::new(root).open(StorageScope::backend(module_id, module_id, module_id));
        let document = Arc::new(Mutex::new(storage));
        let (committed, activation) = watch::channel(false);
        let (lifetime, retired) = watch::channel(());
        (
            Self {
                module_id: module_id.to_owned(),
                document: Arc::clone(&document),
                committed,
                retired,
            },
            BackendStorageSession {
                document,
                predecessor,
                baseline: None,
                committed: activation,
                _lifetime: lifetime,
            },
        )
    }

    /// Retiring committed runtimes still own the document until their final
    /// flush. A discarded candidate must never become a predecessor.
    pub fn can_handoff_to(&self, module_id: &str) -> bool {
        self.module_id == module_id
            && *self.committed.borrow()
            && self.retired.has_changed().is_ok()
    }

    /// Transfer write authority once this runtime replaces its predecessor.
    pub fn commit(&self) {
        self.committed.send_replace(true);
    }
}

impl BackendStorageSession {
    pub(super) fn open(&mut self, module_id: &str) -> Arc<Mutex<ScopedStorage>> {
        let mut document = self.document.lock().unwrap();
        assert_eq!(document.scope().module_id(), module_id);
        if let Some(old) = &self.predecessor {
            let previous = old.document.lock().unwrap();
            if previous.path() == document.path() {
                // start(self) sees even edits still waiting on the old
                // provider's five-second write timer.
                self.baseline = Some(previous.snapshot());
                *document = previous.clone();
            }
        }
        Arc::clone(&self.document)
    }

    pub(super) fn activation(&self) -> Option<watch::Receiver<bool>> {
        self.predecessor.as_ref().map(|_| self.committed.clone())
    }

    pub(super) fn is_pending(&self) -> bool {
        self.predecessor.is_some()
    }

    pub(super) async fn adopt_committed(&mut self) -> Vec<String> {
        if !*self.committed.borrow() {
            return Vec::new();
        }
        let Some(old) = self.predecessor.as_mut() else {
            return Vec::new();
        };
        // The sender is a lifetime guard, never a stream of revisions.
        let _ = old.retired.changed().await;
        let old = self.predecessor.take().unwrap();
        let Some(baseline) = self.baseline.take() else {
            return Vec::new();
        };
        let latest = old.document.lock().unwrap();
        self.document
            .lock()
            .unwrap()
            .adopt_predecessor(&latest, baseline)
    }
}

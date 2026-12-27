use super::{Shell, ShellMessage, WakeHandle};
use mesh_core_module::package::{
    ModuleManifestError, PackageOperation, PackageOwner, PackageTransaction, Registry,
    StagedModuleSource, load_authoring_snapshot, registry_cache_dir,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

struct Query {
    progress: Arc<Progress>,
    worker: JoinHandle<()>,
}

#[derive(Default)]
pub(in crate::shell) struct PackageJobs {
    pub(super) write: Option<Arc<Progress>>,
    queries: BTreeMap<u64, Query>,
}

impl PackageJobs {
    fn active(&self) -> impl Iterator<Item = &Arc<Progress>> {
        self.write
            .iter()
            .chain(self.queries.values().map(|query| &query.progress))
    }

    pub(in crate::shell) fn cancel_all(&mut self) {
        for job in self.active() {
            job.cancelled.store(true, Ordering::Release);
        }
        // Let subprocess owners kill and reap before the shell exits. A query
        // may also be waiting for a package lock held by a queued activation,
        // so never join a still-running query during shutdown.
        let deadline = Instant::now() + Duration::from_millis(100);
        for query in std::mem::take(&mut self.queries).into_values() {
            while !query.worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            if query.worker.is_finished() {
                let _ = query.worker.join();
            }
        }
    }

    pub(super) fn changed(&self) -> bool {
        self.active().any(|job| job.dirty.load(Ordering::Acquire))
    }

    pub(super) fn snapshot(&self) -> Value {
        Value::Array(self.active().map(|job| job.snapshot()).collect())
    }
}

pub(super) struct Progress {
    operation: &'static str,
    progress: Mutex<(&'static str, usize, usize)>,
    cancelled: Arc<AtomicBool>,
    dirty: AtomicBool,
    wake: Option<WakeHandle>,
}

impl Progress {
    pub(super) fn new(operation: &'static str, wake: Option<WakeHandle>) -> Self {
        Self {
            operation,
            progress: Mutex::new(("starting", 0, 0)),
            dirty: AtomicBool::new(true),
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
        }
    }

    fn snapshot(&self) -> Value {
        self.dirty.store(false, Ordering::Release);
        let (phase, completed, total) = *self.progress.lock().unwrap();
        json!({"operation":self.operation, "phase":phase, "completed":completed, "total":total})
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err("package operation cancelled".into());
        }
        Ok(())
    }

    pub(super) fn begin_package(
        &self,
        path: &Path,
        operation: PackageOperation,
    ) -> Result<PackageTransaction, String> {
        self.check()?;
        let dir = path
            .parent()
            .ok_or("root module graph has no parent directory")?;
        PackageTransaction::begin_with_cancellation(
            dir,
            PackageOwner::Shell,
            operation,
            Some(Arc::clone(&self.cancelled)),
        )
        .map_err(|error| error.to_string())
    }

    fn report(&self, phase: &'static str, completed: usize, total: usize) -> Result<(), String> {
        self.check()?;
        *self.progress.lock().unwrap() = (phase, completed, total);
        self.dirty.store(true, Ordering::Release);
        if let Some(wake) = &self.wake {
            wake.wake();
        }
        Ok(())
    }
}

impl Shell {
    pub(in crate::shell) fn query_packages(
        &mut self,
        command: &str,
        payload: &Value,
        call_id: u64,
    ) -> Value {
        let operation = match command {
            "search" => "search",
            "info" => "info",
            "plan_install" => "plan_install",
            _ => return json!({"ok":false, "status":"failed", "error":"unknown registry command"}),
        };
        let Some(tx) = self.file_watcher_tx.clone() else {
            return json!({"ok":false, "status":"failed", "error":"registry worker unavailable"});
        };
        if self.package_jobs.queries.len() >= 4 {
            return json!({"ok":false, "status":"failed", "error":"registry busy"});
        }
        let path = self.installed_module_graph_path();
        let wake = self.wake_handle.clone();
        let job = Arc::new(Progress::new(operation, wake.clone()));
        let worker = Arc::clone(&job);
        let payload = payload.clone();
        let spawned = std::thread::Builder::new()
            .name("mesh-registry".into())
            .spawn(move || {
                let result = registry_query(&path, operation, &payload, &worker);
                let _ = tx.send(ShellMessage::PackageQueryFinished { call_id, result });
                if let Some(wake) = wake {
                    wake.wake();
                }
            });
        let worker = match spawned {
            Ok(worker) => worker,
            Err(error) => return json!({"ok":false, "status":"failed", "error":error.to_string()}),
        };
        self.package_jobs.queries.insert(
            call_id,
            Query {
                progress: job,
                worker,
            },
        );
        json!({"ok":true, "queued":true, "status":"queued"})
    }

    pub(in crate::shell) fn finish_package_query(
        &mut self,
        call_id: u64,
        result: Result<Value, String>,
    ) {
        let Some(query) = self.package_jobs.queries.remove(&call_id) else {
            return;
        };
        self.packages_state_inputs = None;
        if query.progress.check().is_err() {
            return;
        }
        match result {
            Ok(mut response) => {
                response["call_id"] = call_id.into();
                self.complete_service_call_route(
                    mesh_core_backend::CallId::from_raw(call_id),
                    "applied",
                    &response,
                );
            }
            Err(error) => self.settle_core_service_call(call_id, Err(error)),
        }
    }

    pub(in crate::shell) fn cancel_package_job(&self, call_id: u64) {
        let job = self
            .package_jobs
            .queries
            .get(&call_id)
            .map(|query| &query.progress)
            .or_else(|| {
                self.pending_profile_write
                    .as_ref()
                    .filter(|pending| pending.call_ids.contains(&call_id))?;
                self.package_jobs.write.as_ref()
            });
        if let Some(job) = job {
            job.cancelled.store(true, Ordering::Release);
        }
    }

    pub(in crate::shell) fn finish_package_write(&mut self) -> Result<(), String> {
        self.packages_state_inputs = None;
        if let Some(job) = self.package_jobs.write.take() {
            job.check()?;
        }
        Ok(())
    }
}

fn load_registry(job: &Progress) -> Result<Registry, String> {
    job.report("index", 0, 0)?;
    Registry::load_with_cancellation(
        &Registry::default_location(),
        registry_cache_dir().as_deref(),
        Some(&job.cancelled),
    )
    .map_err(|error| error.to_string())
}

pub(super) fn stage_sources(
    path: &Path,
    source: &str,
    job: &Progress,
) -> Result<(PackageTransaction, Vec<StagedModuleSource>, Value), String> {
    let registry = source
        .starts_with('@')
        .then(|| load_registry(job))
        .transpose()?;
    let transaction = job.begin_package(path, PackageOperation::Install)?;
    let mut details = json!({});
    let staged = if let Some(registry) = registry {
        job.report("resolving", 0, 0)?;
        let graph = load_authoring_snapshot(path).map_err(|error| error.to_string())?;
        let manifests = graph
            .modules()
            .into_iter()
            .map(|node| (*node.manifest).clone())
            .collect::<Vec<_>>();
        let plan = registry
            .index
            .plan_install(&registry.location, source, &manifests)
            .map_err(|error| error.to_string())?;
        details["missing_interfaces"] = json!(plan.missing_interfaces);
        details["stale"] = json!(registry.stale);
        transaction
            .stage_registry_modules_with_progress(&plan.steps, |done, total| {
                job.report("fetching", done, total)
                    .map_err(ModuleManifestError::Validation)
            })
            .map_err(|error| error.to_string())?
    } else {
        job.report("fetching", 0, 1)?;
        transaction
            .stage_package_source(source)
            .map_err(|error| error.to_string())?
    };
    job.report("reviewing", staged.len(), staged.len())?;
    Ok((transaction, staged, details))
}

pub(super) fn reviewed_steps(
    transaction: &PackageTransaction,
    path: &Path,
    staged: &[StagedModuleSource],
) -> Result<(Vec<Value>, String), String> {
    use sha2::{Digest, Sha256};
    let reviewed = transaction
        .preview_install(path, staged)
        .map_err(|error| error.to_string())?;
    let steps = reviewed
        .iter()
        .zip(staged)
        .map(|((manifest, review), source)| {
            let permissions = review
                .capabilities
                .iter()
                .map(|cap| {
                    json!({
                        "id":cap.id, "level":cap.level.to_string(), "required":cap.required,
                        "description":mesh_core_capability::describe_capability(&cap.id)
                    })
                })
                .collect::<Vec<_>>();
            json!({"module_id":manifest.name,"version":manifest.version,"kind":manifest.mesh.kind,
                "source":source.source(), "revision":source.revision(), "digest":review.digest,
                "bundle":source.bundle().map(|b| json!({"name":b.name, "version":b.locked.version,
                    "digest":b.locked.digest, "shell":b.locked.shell,
                    "directory":b.locked.members.get(&manifest.name)})),
                "trust":review.trust,"permissions":permissions})
        })
        .collect::<Vec<_>>();
    let bytes = serde_json::to_vec(&steps).map_err(|error| error.to_string())?;
    let review_id = format!("{:x}", Sha256::digest(bytes));
    Ok((steps, review_id))
}

fn registry_query(
    path: &Path,
    command: &str,
    payload: &Value,
    job: &Progress,
) -> Result<Value, String> {
    let text = |field: &str| {
        payload[field]
            .as_str()
            .filter(|s| s.len() <= 4096)
            .ok_or_else(|| format!("{field} must be a string up to 4096 bytes"))
    };
    let mut result = json!({"ok":true,"status":"applied"});
    if command == "plan_install" {
        let source = text("source")?;
        if source.trim().is_empty() {
            return Err("module source cannot be empty".into());
        }
        let (transaction, staged, details) = stage_sources(path, source, job)?;
        let (steps, review_id) = reviewed_steps(&transaction, path, &staged)?;
        result["review_id"] = review_id.into();
        transaction.abort().map_err(|error| error.to_string())?;
        result["steps"] = Value::Array(steps);
        result["missing_interfaces"] = details["missing_interfaces"].clone();
        result["stale"] = details["stale"].clone();
    } else {
        let arg = text(if command == "search" {
            "query"
        } else {
            "module_id"
        })?;
        let registry = load_registry(job)?;
        job.check()?;
        result["stale"] = json!(registry.stale);
        if command == "search" {
            let matches = registry.index.search(arg, None);
            let offset = payload["offset"]
                .as_u64()
                .unwrap_or_default()
                .min(matches.len() as u64) as usize;
            let limit = payload["limit"].as_u64().unwrap_or(24).clamp(1, 50) as usize;
            let end = (offset + limit).min(matches.len());
            result["total"] = matches.len().into();
            result["next_offset"] = json!((end < matches.len()).then_some(end));
            result["packages"] = Value::Array(matches[offset..end].iter().map(|(id, package)| json!({
                "module_id":id, "kind":package.kind, "latest":package.latest, "description":package.description,
                "bundled":package.bundled
            })).collect());
        } else {
            let package = registry
                .index
                .packages
                .get(arg)
                .ok_or_else(|| format!("{arg} is not in the registry"))?;
            result["module_id"] = json!(arg);
            result["package"] = json!(package);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_package_shutdown_cancels_writes_and_queries_before_waiting() {
        let progress = Arc::new(Progress::new("plan_install", None));
        let write = Arc::new(Progress::new("install", None));
        let query = Arc::clone(&progress);
        let install = Arc::clone(&write);
        let (ready, started) = std::sync::mpsc::channel();
        let (done, completion) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while query.check().is_ok() || install.check().is_ok() {
                if Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = done.send(());
        });
        let mut jobs = PackageJobs {
            write: Some(write),
            queries: BTreeMap::from([(1, Query { progress, worker })]),
        };
        started.recv().unwrap();
        jobs.cancel_all();
        assert!(jobs.queries.is_empty());
        assert!(completion.try_recv().is_ok());
        jobs.cancel_all();
    }
}

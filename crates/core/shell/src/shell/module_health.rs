//! The module health authority ([02 §5](../../../../../docs/spec/02-installation.md)).
//!
//! Each [`ModuleInstance`] holds three health layers: dependencies (the
//! installed graph plus the dependency probe), supervision, and the running
//! script's own report. This file owns what feeds the first and third layers,
//! projects the effective record of every active module, and publishes the
//! changes: `ModuleHealth` and `InterfaceHealth` events and the `modules` and
//! `interfaces` lists on `mesh.diagnostics`, plus the `health` event of each
//! interface.
//!
//! Probes read the filesystem, so they run on a worker thread. One runs after
//! every graph commit; afterwards a timer exists only while a probed module is
//! missing a dependency.

use super::*;
use mesh_core_diagnostics::{DIAGNOSTICS_INTERFACE, readable_module_name};
use mesh_core_module::manifest::BinaryDependency;
use mesh_core_module::package::{
    RUNTIME_REVISION, RuntimeHold, RuntimeIncompatibility, binary_available,
};
use mesh_core_module::{
    MissingDependency, ModuleHealthRecord, ModuleHealthState, module_health_revision,
};
use super::runtime_compat::RuntimeRemedy;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Re-check interval while a module lacks a required dependency.
pub(in crate::shell) const UNAVAILABLE_RECHECK: Duration = Duration::from_secs(30);
/// Re-check interval while a module lacks only optional dependencies.
pub(in crate::shell) const DEGRADED_RECHECK: Duration = Duration::from_secs(300);
/// Most binaries one probe run looks up; later modules keep their last result.
const MAX_PROBED_BINARIES: usize = 256;
/// Most records each published list carries, unavailable first.
pub(in crate::shell) const MAX_PUBLISHED_HEALTH: usize = 50;

pub(in crate::shell) const MODULE_HEALTH_EVENT: &str = "ModuleHealth";
pub(in crate::shell) const INTERFACE_HEALTH_EVENT: &str = "InterfaceHealth";

type ProbeRequest = (String, Vec<BinaryDependency>);
pub(in crate::shell) type ProbeResults = Vec<(String, Vec<MissingDependency>)>;

#[derive(Debug, Clone)]
struct ProviderReport {
    /// Provider epoch of the runtime that sent it. A restarted provider has a
    /// later epoch, so the report of its previous run stops applying.
    epoch: u64,
    record: ModuleHealthRecord,
}

#[derive(Debug, Clone)]
struct ProbeRun {
    ticket: u64,
    graph_epoch: u64,
    /// Covers every active module that declares a binary, so modules absent
    /// from the result no longer declare one.
    full: bool,
}

/// The lifecycle-derived health of an interface, before its provider's
/// dependency layer and report are considered.
#[derive(Debug, Clone)]
struct InterfaceHealthBase {
    provider_id: String,
    state: ModuleHealthState,
    recoverable: bool,
    reason: String,
}

#[derive(Debug, Clone)]
struct PublishedModuleHealth {
    state: ModuleHealthState,
    since: SystemTime,
    json: serde_json::Value,
}

#[derive(Debug, Default)]
pub(in crate::shell) struct ModuleHealthAuthority {
    /// Something outside the module records changed: a report arrived, a
    /// provider slot changed or an interface's lifecycle health moved.
    dirty: bool,
    projected_revision: Option<u64>,
    reports: HashMap<(String, String), ProviderReport>,
    /// Missing dependencies of each active module that declares a binary.
    probes: HashMap<String, Vec<MissingDependency>>,
    load_probe_pending: bool,
    probe_in_flight: Option<ProbeRun>,
    probe_ticket: u64,
    unavailable_recheck_at: Option<Instant>,
    degraded_recheck_at: Option<Instant>,
    /// Providers whose dependency came back while their interface was busy.
    pending_revivals: BTreeSet<String>,
    interface_bases: HashMap<String, InterfaceHealthBase>,
    /// Modules the graph left out for needing a newer runtime. They have no
    /// module instance to hold a record.
    runtime_excluded: BTreeMap<String, ModuleHealthRecord>,
    /// Runtime revision of the MESH binary on disk: whether restarting is
    /// enough for a module that needs a newer runtime.
    installed_runtime: Option<u32>,
    published_modules: BTreeMap<String, PublishedModuleHealth>,
    published_interfaces: Vec<serde_json::Value>,
    /// Advances when either published list changes.
    revision: u64,
}

fn has_required(missing: &[MissingDependency]) -> bool {
    missing.iter().any(|dependency| !dependency.optional)
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn package_list(dependency: &MissingDependency) -> String {
    dependency
        .packages
        .iter()
        .map(|(manager, package)| format!("{manager}: {package}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The dependency-layer record for a module the probe found something
/// missing for. Required dependencies decide the state and are named first.
fn dependency_record(
    missing: &[MissingDependency],
    reasons: &HashMap<String, String>,
) -> Option<ModuleHealthRecord> {
    let required = has_required(missing);
    let relevant = missing
        .iter()
        .filter(|dependency| dependency.optional != required)
        .collect::<Vec<_>>();
    let first = relevant.first()?;
    let mut reason = format!("'{}' was not found on PATH", first.name);
    if let Some(purpose) = reasons.get(&first.name) {
        reason.push_str(&format!("; needed to: {purpose}"));
    }
    if relevant.len() > 1 {
        reason.push_str(&format!(" ({} more missing)", relevant.len() - 1));
    }
    let fix = relevant
        .iter()
        .map(|dependency| {
            let packages = package_list(dependency);
            if packages.is_empty() {
                format!("Install '{}'", dependency.name)
            } else {
                format!("Install '{}' ({packages})", dependency.name)
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    let record = if required {
        ModuleHealthRecord::unavailable(reason, true)
    } else {
        ModuleHealthRecord::degraded(reason)
    };
    Some(
        record
            .with_fix_suggestion(Some(fix))
            .with_missing(missing.to_vec()),
    )
}

/// The dependency-layer record of a module whose files on disk need a newer
/// runtime than this process ([01 §3.5](../../../../../docs/spec/01-module-system.md)).
/// Only a restart ends it, so it is not recoverable.
fn runtime_record(
    incompatibility: &RuntimeIncompatibility,
    installed: Option<u32>,
) -> ModuleHealthRecord {
    let required = incompatibility.required_revision;
    let fix = match RuntimeRemedy::for_requirement(required, installed) {
        RuntimeRemedy::Restart => "Restart MESH to load it",
        RuntimeRemedy::Update => "Update MESH, then restart it",
    };
    let record = match incompatibility.hold {
        RuntimeHold::Held => ModuleHealthRecord::degraded(format!(
            "its update needs MESH runtime revision {required}, this MESH provides revision {RUNTIME_REVISION}; the earlier version keeps running"
        ))
        .with_recoverable(false),
        RuntimeHold::Excluded => ModuleHealthRecord::unavailable(
            format!(
                "it needs MESH runtime revision {required}, this MESH provides revision {RUNTIME_REVISION}; it is not loaded"
            ),
            false,
        ),
    };
    record.with_fix_suggestion(Some(fix.to_string()))
}

/// Look up each declared binary. Runs on the probe worker.
fn probe_dependencies(requests: Vec<ProbeRequest>) -> ProbeResults {
    let mut budget = MAX_PROBED_BINARIES;
    let mut results = Vec::with_capacity(requests.len());
    for (module_id, binaries) in requests {
        if binaries.len() > budget {
            tracing::warn!(
                module_id,
                "dependency probe budget exhausted; keeping the previous result"
            );
            break;
        }
        budget -= binaries.len();
        let missing = binaries
            .iter()
            .filter(|binary| !binary_available(&binary.name))
            .map(|binary| MissingDependency {
                kind: "binary".to_string(),
                name: binary.name.clone(),
                version: binary.version.clone(),
                optional: binary.optional,
                packages: binary
                    .packages
                    .iter()
                    .map(|(manager, package)| (manager.clone(), package.clone()))
                    .collect(),
            })
            .collect();
        results.push((module_id, missing));
    }
    results
}

fn missing_json(missing: &[MissingDependency]) -> serde_json::Value {
    serde_json::Value::Array(
        missing
            .iter()
            .map(|dependency| {
                serde_json::json!({
                    "kind": dependency.kind,
                    "name": dependency.name,
                    "version": dependency.version,
                    "optional": dependency.optional,
                    "packages": dependency.packages,
                })
            })
            .collect(),
    )
}

fn module_health_json(
    module_id: &str,
    record: &ModuleHealthRecord,
    since: SystemTime,
) -> serde_json::Value {
    serde_json::json!({
        "module_id": module_id,
        "module_name": readable_module_name(module_id),
        "state": record.state.as_str(),
        "reason": record.reason,
        "fix_suggestion": record.fix_suggestion,
        "missing": missing_json(&record.missing),
        "degraded_features": record.degraded_features,
        "since": unix_seconds(since),
        "recoverable": record.recoverable,
    })
}

fn report_record(payload: &serde_json::Value) -> Option<(String, ModuleHealthRecord)> {
    let module_id = payload.get("module_id")?.as_str()?.to_string();
    let reason = payload
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let recoverable = payload
        .get("recoverable")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let record = match payload.get("state")?.as_str()? {
        "healthy" => return Some((module_id, ModuleHealthRecord::healthy())),
        "degraded" => ModuleHealthRecord::degraded(reason).with_recoverable(recoverable),
        "unavailable" => ModuleHealthRecord::unavailable(reason, recoverable),
        _ => return None,
    };
    let features = payload
        .get("degraded_features")
        .and_then(serde_json::Value::as_array)
        .map(|features| {
            features
                .iter()
                .filter_map(|feature| feature.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let fix = payload
        .get("fix_suggestion")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    Some((
        module_id,
        record
            .with_fix_suggestion(fix)
            .with_degraded_features(features),
    ))
}

impl ModuleHealthAuthority {
    pub(in crate::shell) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub(in crate::shell) fn revision(&self) -> u64 {
        self.revision
    }

    pub(in crate::shell) fn published_modules(&self) -> serde_json::Value {
        self.module_records(MAX_PUBLISHED_HEALTH)
    }

    /// The records of at most `limit` modules that are not healthy,
    /// unavailable first.
    fn module_records(&self, limit: usize) -> serde_json::Value {
        let mut records = self.published_modules.values().collect::<Vec<_>>();
        records.sort_by(|left, right| {
            right
                .state
                .severity()
                .cmp(&left.state.severity())
                .then(left.json["module_name"].as_str().cmp(&right.json["module_name"].as_str()))
        });
        serde_json::Value::Array(
            records
                .into_iter()
                .take(limit)
                .map(|record| record.json.clone())
                .collect(),
        )
    }

    pub(in crate::shell) fn published_interfaces(&self) -> serde_json::Value {
        serde_json::Value::Array(self.published_interfaces.clone())
    }

    pub(in crate::shell) fn unhealthy_module_count(&self) -> usize {
        self.published_modules.len()
    }

    /// A new graph was committed: its modules' declared dependencies are
    /// probed again.
    pub(in crate::shell) fn request_load_probe(&mut self) {
        self.load_probe_pending = true;
        self.dirty = true;
    }

    /// Whether the probe has a newer answer than a graph finding. The graph
    /// looks binaries up once, when it is built; a probed module's binaries
    /// are the probe's to report from then on.
    pub(in crate::shell) fn supersedes_graph_finding(
        &self,
        module_id: &str,
        status: &str,
        provider_id: Option<&str>,
    ) -> bool {
        match status {
            "missing_required_binary" | "provider_unavailable" => {
                self.probes.contains_key(module_id)
            }
            "interface_unavailable"
            | "required_interface_unavailable"
            | "optional_interface_unavailable" => provider_id.is_some_and(|provider| {
                self.probes
                    .get(provider)
                    .is_some_and(|missing| !has_required(missing))
            }),
            _ => false,
        }
    }

    /// A graph finding as the latest probe leaves it. The graph looks binaries
    /// up once, when it is built, so a finding that follows from a binary which
    /// has since returned or gone is rewritten; `None` drops it. Findings the
    /// probe says nothing about pass through.
    pub(in crate::shell) fn current_graph_status<'a>(
        &self,
        module_id: &str,
        status: &'a str,
        provider_id: Option<&str>,
    ) -> Option<&'a str> {
        let runnable = |module: &str| self.probes.get(module).map(|missing| !has_required(missing));
        match (status, provider_id) {
            ("missing_required_binary", _) if runnable(module_id) == Some(true) => None,
            ("provider_unavailable", _) if runnable(module_id) == Some(true) => {
                Some("provider_available")
            }
            ("provider_available", _) if runnable(module_id) == Some(false) => {
                Some("provider_unavailable")
            }
            ("interface_unavailable", Some(provider)) if runnable(provider) == Some(true) => {
                Some("interface_available")
            }
            ("interface_available", Some(provider)) if runnable(provider) == Some(false) => {
                Some("interface_unavailable")
            }
            ("required_interface_unavailable" | "optional_interface_unavailable", Some(provider))
                if runnable(provider) == Some(true) =>
            {
                None
            }
            _ => Some(status),
        }
    }

    /// Whether the latest probe found a required binary of `module_id` missing.
    pub(in crate::shell) fn lacks_required_binary(&self, module_id: &str) -> bool {
        self.probes.get(module_id).is_some_and(|missing| has_required(missing))
    }

    /// Fold the probe's finding for `module` into its graph-derived record.
    pub(in crate::shell) fn with_dependency_probe(
        &self,
        module: &ModuleInstance,
        graph_health: ModuleHealthRecord,
    ) -> ModuleHealthRecord {
        let Some(missing) = self.probes.get(module.id()) else {
            return graph_health;
        };
        let reasons = module
            .manifest
            .dependencies
            .binaries
            .iter()
            .filter_map(|binary| Some((binary.name.clone(), binary.reason.clone()?)))
            .collect();
        match dependency_record(missing, &reasons) {
            Some(record)
                if record.state.severity() > graph_health.state.severity()
                    || (record.state == graph_health.state && has_required(missing)) =>
            {
                record
            }
            Some(record) if graph_health.state == ModuleHealthState::Degraded => {
                // Same state from two findings: keep the one that says what to install.
                record
            }
            _ => graph_health,
        }
    }

    /// Fold a held update into `health`: the module runs, but not the version
    /// on disk. A finding that already degrades the module keeps its reason.
    pub(in crate::shell) fn with_runtime_hold(
        &self,
        held: Option<&RuntimeIncompatibility>,
        health: ModuleHealthRecord,
    ) -> ModuleHealthRecord {
        match held {
            Some(held) if health.state == ModuleHealthState::Healthy => {
                runtime_record(held, self.installed_runtime)
            }
            _ => health,
        }
    }

    /// Keep one record per module `incompatibilities` left out of the graph.
    pub(in crate::shell) fn set_runtime_excluded(
        &mut self,
        incompatibilities: &[RuntimeIncompatibility],
    ) {
        let excluded = incompatibilities
            .iter()
            .filter(|incompatibility| incompatibility.hold == RuntimeHold::Excluded)
            .map(|incompatibility| {
                let mut record = runtime_record(incompatibility, self.installed_runtime);
                if let Some(previous) = self.runtime_excluded.get(&incompatibility.module_id) {
                    record.since = previous.since;
                }
                (incompatibility.module_id.clone(), record)
            })
            .collect::<BTreeMap<_, _>>();
        if excluded != self.runtime_excluded {
            self.runtime_excluded = excluded;
            self.dirty = true;
        }
    }

    #[cfg(test)]
    pub(in crate::shell) fn make_rechecks_due(&mut self) {
        let now = Instant::now();
        for deadline in [&mut self.unavailable_recheck_at, &mut self.degraded_recheck_at] {
            if deadline.is_some() {
                *deadline = Some(now);
            }
        }
    }

    /// When the next dependency re-check is due. `None` while every probed
    /// module has its dependencies, so a healthy shell sets no timer.
    pub(in crate::shell) fn probe_deadline(&self) -> Option<Instant> {
        if self.probe_in_flight.is_some() {
            return None;
        }
        match (self.unavailable_recheck_at, self.degraded_recheck_at) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (left, right) => left.or(right),
        }
    }
}

impl Shell {
    pub(in crate::shell) fn module_health_probe_deadline(&self) -> Option<Instant> {
        self.module_health.probe_deadline()
    }

    /// Record the runtime revision of the binary on disk. It decides the fix
    /// suggested for modules that need a newer runtime, so their records are
    /// projected again when it changes.
    pub(in crate::shell) fn note_installed_runtime(&mut self, installed: Option<u32>) {
        if self.module_health.installed_runtime == installed {
            return;
        }
        self.module_health.installed_runtime = installed;
        if !self.runtime_incompatibilities().is_empty()
            && let Some(graph) = self.installed_module_graph.clone()
        {
            self.apply_module_graph_health(&graph);
        }
    }

    /// The report `mesh-shell doctor --health` prints: every module that is
    /// not healthy and the interfaces that follow them, as of this turn.
    pub(in crate::shell) fn module_health_report(&mut self) -> serde_json::Value {
        match self.sync_diagnostics_service_state() {
            Ok(requests) => self.enqueue_effects(requests),
            Err(error) => tracing::warn!("module health could not be projected: {error}"),
        }
        let active = self
            .modules
            .values()
            .filter(|module| module.state != ModuleState::Unloaded)
            .count();
        serde_json::json!({
            "active_modules": active,
            "unhealthy_count": self.module_health.unhealthy_module_count(),
            "modules": self.module_health.module_records(usize::MAX),
            "interfaces": self.module_health.published_interfaces(),
        })
    }

    /// Take a provider's own report off the interface event queue. It applies
    /// only while the runtime that sent it is the interface's active one.
    pub(in crate::shell) fn record_provider_health_report(
        &mut self,
        interface: &str,
        identity: mesh_core_backend::BackendIdentity,
        payload: &serde_json::Value,
    ) {
        let Some((module_id, record)) = report_record(payload) else {
            tracing::warn!(interface, "ignored a malformed provider health report");
            return;
        };
        self.module_health.reports.insert(
            (interface.to_string(), module_id),
            ProviderReport {
                epoch: identity.provider_epoch,
                record,
            },
        );
        self.module_health.dirty = true;
    }

    /// Set `module_id`'s report layer directly, for a harness whose providers
    /// never run. `false` when the module is unknown or the report malformed.
    #[cfg(any(test, feature = "harness"))]
    pub(in crate::shell) fn set_stand_in_health_report(
        &mut self,
        module_id: &str,
        mut report: serde_json::Value,
    ) -> bool {
        let Some(fields) = report.as_object_mut() else {
            return false;
        };
        fields.insert("module_id".into(), module_id.into());
        let (Some((_, record)), Some(module)) =
            (report_record(&report), self.modules.get_mut(module_id))
        else {
            return false;
        };
        module.set_reported_health(
            (record.state != ModuleHealthState::Healthy).then_some(record),
        );
        self.module_health.dirty = true;
        true
    }

    fn active_provider_epoch(&self, interface: &str) -> Option<(&str, u64)> {
        self.backend_runtimes.get(interface).map(|slot| {
            (
                slot.provider_id.as_str(),
                slot.identity
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .provider_epoch,
            )
        })
    }

    fn active_provider_report(&self, interface: &str, provider_id: &str) -> Option<&ModuleHealthRecord> {
        let report = self
            .module_health
            .reports
            .get(&(interface.to_string(), provider_id.to_string()))?;
        (self.active_provider_epoch(interface) == Some((provider_id, report.epoch)))
            .then_some(&report.record)
    }

    /// Set each reporting module's report layer to the worst report of its
    /// active runtimes, and forget reports a newer runtime has replaced.
    fn apply_provider_health_reports(&mut self) {
        if self.module_health.reports.is_empty() {
            return;
        }
        let mut by_module: HashMap<String, Option<ModuleHealthRecord>> = HashMap::new();
        let mut superseded = Vec::new();
        for ((interface, module_id), report) in &self.module_health.reports {
            let effective = by_module.entry(module_id.clone()).or_default();
            match self.active_provider_epoch(interface) {
                Some((provider, epoch)) if provider == module_id && epoch == report.epoch => {
                    if effective.as_ref().is_none_or(|current| {
                        report.record.state.severity() > current.state.severity()
                    }) {
                        *effective = Some(report.record.clone());
                    }
                }
                Some((provider, epoch)) if provider != module_id || epoch > report.epoch => {
                    superseded.push((interface.clone(), module_id.clone()));
                }
                _ => {}
            }
        }
        for key in superseded {
            self.module_health.reports.remove(&key);
        }
        for (module_id, record) in by_module {
            if let Some(module) = self.modules.get_mut(&module_id) {
                module.set_reported_health(record);
            }
        }
    }

    fn probe_requests(&self, wanted: impl Fn(&str) -> bool) -> Vec<ProbeRequest> {
        let Some(graph) = self.installed_module_graph.as_ref() else {
            return Vec::new();
        };
        let mut requests = self
            .modules
            .iter()
            .filter(|(id, module)| {
                !module.manifest.dependencies.binaries.is_empty()
                    && graph.module(id).is_some_and(|node| node.enabled)
                    && wanted(id)
            })
            .map(|(id, module)| (id.clone(), module.manifest.dependencies.binaries.clone()))
            .collect::<Vec<_>>();
        requests.sort_by(|left, right| left.0.cmp(&right.0));
        requests
    }

    /// Start the probe that is due, if any. At most one runs at a time.
    fn poll_module_health_probes(&mut self, now: Instant) {
        if self.module_health.probe_in_flight.is_some() || self.shutdown_started {
            return;
        }
        let (requests, full) = if self.module_health.load_probe_pending {
            if self.installed_module_graph.is_none() {
                return;
            }
            self.module_health.load_probe_pending = false;
            (self.probe_requests(|_| true), true)
        } else {
            let unavailable_due = self
                .module_health
                .unavailable_recheck_at
                .is_some_and(|at| at <= now);
            let degraded_due = self
                .module_health
                .degraded_recheck_at
                .is_some_and(|at| at <= now);
            if !unavailable_due && !degraded_due {
                return;
            }
            let probes = &self.module_health.probes;
            let requests = self.probe_requests(|id| {
                probes.get(id).is_some_and(|missing| {
                    !missing.is_empty()
                        && if has_required(missing) {
                            unavailable_due
                        } else {
                            degraded_due
                        }
                })
            });
            if unavailable_due {
                self.module_health.unavailable_recheck_at = None;
            }
            if degraded_due {
                self.module_health.degraded_recheck_at = None;
            }
            (requests, false)
        };
        if requests.is_empty() && !full {
            return;
        }
        self.module_health.probe_ticket += 1;
        let ticket = self.module_health.probe_ticket;
        self.module_health.probe_in_flight = Some(ProbeRun {
            ticket,
            graph_epoch: self.graph_epoch,
            full,
        });
        let Some(tx) = self.file_watcher_tx.clone() else {
            // Tests and headless tools have no message loop to answer.
            let results = probe_dependencies(requests);
            self.finish_dependency_probe(ticket, results);
            return;
        };
        let wake = self.wake_handle.clone();
        let spawned = std::thread::Builder::new()
            .name("mesh-health-probe".into())
            .spawn(move || {
                let results = probe_dependencies(requests);
                let _ = tx.send(ShellMessage::DependencyProbeFinished { ticket, results });
                if let Some(wake) = wake {
                    wake.wake();
                }
            });
        if let Err(error) = spawned {
            tracing::warn!("dependency probe thread could not start: {error}");
            self.module_health.probe_in_flight = None;
            self.module_health.unavailable_recheck_at = Some(now + UNAVAILABLE_RECHECK);
        }
    }

    pub(in crate::shell) fn finish_dependency_probe(&mut self, ticket: u64, results: ProbeResults) {
        let Some(run) = self.module_health.probe_in_flight.take() else {
            return;
        };
        if run.ticket != ticket {
            self.module_health.probe_in_flight = Some(run);
            return;
        }
        if run.graph_epoch != self.graph_epoch {
            self.module_health.load_probe_pending = true;
            self.module_health.dirty = true;
            return;
        }
        let authority = &mut self.module_health;
        let mut changed = false;
        if run.full {
            let probed = results
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<HashSet<_>>();
            let before = authority.probes.len();
            authority.probes.retain(|id, _| probed.contains(id.as_str()));
            changed |= authority.probes.len() != before;
        }
        let mut satisfied = Vec::new();
        for (module_id, missing) in results {
            if !has_required(&missing) {
                satisfied.push(module_id.clone());
            }
            if authority.probes.get(&module_id) != Some(&missing) {
                authority.probes.insert(module_id, missing);
                changed = true;
            }
        }
        let now = Instant::now();
        authority.unavailable_recheck_at = authority
            .probes
            .values()
            .any(|missing| has_required(missing))
            .then_some(now + UNAVAILABLE_RECHECK);
        authority.degraded_recheck_at = authority
            .probes
            .values()
            .any(|missing| !missing.is_empty() && !has_required(missing))
            .then(|| {
                authority
                    .degraded_recheck_at
                    .filter(|at| *at > now)
                    .unwrap_or(now + DEGRADED_RECHECK)
            });
        authority.dirty = true;
        if changed {
            // The inspector's graph view projects graph findings through the probe.
            self.invalidate_debug_snapshot_cache();
        }
        if changed && let Some(graph) = self.installed_module_graph.clone() {
            self.apply_module_graph_health(&graph);
        }
        for module_id in satisfied {
            self.revive_dependency_blocked_provider(&module_id);
        }
    }

    /// Start a provider that was kept down by a missing binary now that the
    /// probe finds it. A busy interface defers the start to a later turn.
    fn revive_dependency_blocked_provider(&mut self, module_id: &str) {
        let blocked = self
            .backend_runtime_statuses
            .iter()
            .filter(|(_, providers)| {
                providers
                    .get(module_id)
                    .is_some_and(|entry| entry.status == BackendRuntimeStatus::MissingBinary)
            })
            .map(|(interface, _)| interface.clone())
            .collect::<Vec<_>>();
        let mut deferred = false;
        for interface in blocked {
            deferred |= !self.revive_backend_provider(&interface, module_id);
        }
        if deferred {
            self.module_health.pending_revivals.insert(module_id.to_string());
        } else {
            self.module_health.pending_revivals.remove(module_id);
        }
    }

    fn retry_pending_revivals(&mut self) {
        if self.module_health.pending_revivals.is_empty() {
            return;
        }
        for module_id in std::mem::take(&mut self.module_health.pending_revivals) {
            self.revive_dependency_blocked_provider(&module_id);
        }
    }

    /// Record the lifecycle-derived health of an interface and publish its
    /// `health` event if the effective record changed.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn publish_interface_health(
        &mut self,
        interface: &str,
        provider_id: &str,
        identity: mesh_core_backend::BackendIdentity,
        state: &str,
        recoverable: bool,
        reason: &str,
        deliver: bool,
    ) {
        let state = match state {
            "healthy" => ModuleHealthState::Healthy,
            "degraded" => ModuleHealthState::Degraded,
            _ => ModuleHealthState::Unavailable,
        };
        self.module_health.interface_bases.insert(
            interface.to_string(),
            InterfaceHealthBase {
                provider_id: provider_id.to_string(),
                state,
                recoverable,
                reason: reason.to_string(),
            },
        );
        self.module_health.dirty = true;
        self.emit_interface_health(interface, Some(identity), deliver);
    }

    /// The health consumers of `interface` see: the worst of its lifecycle
    /// state, its provider's dependency layer and that provider's report.
    /// Supervision of the provider module is not consulted, because the
    /// lifecycle state already is this interface's own supervision result.
    fn interface_health_record(&self, interface: &str, base: &InterfaceHealthBase) -> ModuleHealthRecord {
        let mut record = match base.state {
            ModuleHealthState::Healthy => {
                ModuleHealthRecord::healthy().with_recoverable(base.recoverable)
            }
            ModuleHealthState::Degraded => {
                ModuleHealthRecord::degraded(base.reason.clone()).with_recoverable(base.recoverable)
            }
            ModuleHealthState::Unavailable => {
                ModuleHealthRecord::unavailable(base.reason.clone(), base.recoverable)
            }
        };
        let Some(module) = self.modules.get(&base.provider_id) else {
            return record;
        };
        let dependencies = &module.static_health;
        if dependencies.state != ModuleHealthState::Healthy
            && dependencies.state.severity() >= record.state.severity()
        {
            record = dependencies.clone();
        }
        if let Some(report) = self.active_provider_report(interface, &base.provider_id)
            && report.state.severity() > record.state.severity()
        {
            record = report.clone();
        }
        record
    }

    /// `identity` is `None` when the provider's runtime did not change and
    /// only its record may have.
    fn emit_interface_health(
        &mut self,
        interface: &str,
        identity: Option<mesh_core_backend::BackendIdentity>,
        deliver: bool,
    ) {
        let Some(base) = self.module_health.interface_bases.get(interface).cloned() else {
            return;
        };
        let record = self.interface_health_record(interface, &base);
        let previous = self.latest_service_health.get(interface);
        let previous_identity = self.latest_service_health_identities.get(interface).copied();
        let identity = identity.or(previous_identity).unwrap_or_default();
        let since = previous
            .and_then(|event| match event {
                ServiceEvent::InterfaceEvent {
                    source_module,
                    payload,
                    ..
                } if source_module == &base.provider_id
                    && payload["state"] == record.state.as_str() =>
                {
                    payload["since"].as_u64()
                }
                _ => None,
            })
            .unwrap_or_else(|| unix_seconds(SystemTime::now()));
        let payload = serde_json::json!({
            "interface": interface,
            "provider_id": base.provider_id,
            "state": record.state.as_str(),
            "reason": record.reason,
            "fix_suggestion": record.fix_suggestion,
            "missing": missing_json(&record.missing),
            "degraded_features": record.degraded_features,
            "since": since,
            "recoverable": record.recoverable,
        });
        let event = ServiceEvent::InterfaceEvent {
            service: interface.to_string(),
            source_module: base.provider_id.clone(),
            name: "health".to_string(),
            payload: payload.clone(),
        };
        let changed = previous_identity != Some(identity)
            || previous.is_none_or(|previous| match previous {
                ServiceEvent::InterfaceEvent {
                    source_module,
                    payload: previous_payload,
                    ..
                } => source_module != &base.provider_id || previous_payload != &payload,
                _ => true,
            });
        self.latest_service_health
            .insert(interface.to_string(), event.clone());
        self.latest_service_health_identities
            .insert(interface.to_string(), identity);
        if !(deliver && changed) {
            return;
        }
        match self.deliver_service_event(&event) {
            Ok(requests) => self.enqueue_effects(requests),
            Err(error) => tracing::warn!(
                interface,
                provider_id = base.provider_id,
                "failed to deliver backend health transition: {error}"
            ),
        }
        match self.broadcast_shell_interface_event(
            DIAGNOSTICS_INTERFACE,
            INTERFACE_HEALTH_EVENT,
            payload,
        ) {
            Ok(requests) => self.enqueue_effects(requests),
            Err(error) => tracing::warn!(interface, "failed to deliver interface health: {error}"),
        }
    }

    /// Project module health and publish what changed since the last turn.
    /// Costs one atomic load when nothing did.
    pub(in crate::shell) fn sync_module_health(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.poll_module_health_probes(Instant::now());
        self.retry_pending_revivals();
        if !self.module_health.dirty
            && self.module_health.projected_revision == Some(module_health_revision())
        {
            return Ok(VecDeque::new());
        }
        self.module_health.dirty = false;
        self.apply_provider_health_reports();
        self.module_health.projected_revision = Some(module_health_revision());

        let mut current = self
            .modules
            .iter()
            .filter(|(_, module)| module.state != ModuleState::Unloaded)
            .map(|(id, module)| (id, module.health()))
            .filter(|(_, record)| record.state != ModuleHealthState::Healthy)
            .map(|(id, record)| (id.clone(), record))
            .collect::<BTreeMap<_, _>>();
        for (module_id, record) in &self.module_health.runtime_excluded {
            current
                .entry(module_id.clone())
                .or_insert_with(|| record.clone());
        }

        let now = SystemTime::now();
        let mut events = Vec::new();
        let recovered = self
            .module_health
            .published_modules
            .keys()
            .filter(|id| !current.contains_key(*id))
            .cloned()
            .collect::<Vec<_>>();
        for module_id in recovered {
            self.module_health.published_modules.remove(&module_id);
            let record = ModuleHealthRecord::healthy();
            events.push((module_id.clone(), module_health_json(&module_id, &record, now)));
        }
        for (module_id, record) in current {
            let previous = self.module_health.published_modules.get(&module_id);
            let since = match previous {
                Some(previous) if previous.state == record.state => previous.since,
                Some(_) => now,
                None => record.since,
            };
            let json = module_health_json(&module_id, &record, since);
            if previous.is_some_and(|previous| previous.json == json) {
                continue;
            }
            events.push((module_id.clone(), json.clone()));
            self.module_health.published_modules.insert(
                module_id,
                PublishedModuleHealth {
                    state: record.state,
                    since,
                    json,
                },
            );
        }

        let mut requests = VecDeque::new();
        let changed_modules = events
            .iter()
            .map(|(module_id, _)| module_id.clone())
            .collect::<HashSet<_>>();
        if !changed_modules.is_empty() {
            self.module_health.revision += 1;
        }
        for (_, payload) in events {
            requests.extend(self.broadcast_shell_interface_event(
                DIAGNOSTICS_INTERFACE,
                MODULE_HEALTH_EVENT,
                payload,
            )?);
        }

        // An interface follows its provider: a report or a dependency change
        // moves the interface's health without any lifecycle transition.
        let interfaces = self
            .module_health
            .interface_bases
            .iter()
            .filter(|(interface, base)| {
                self.active_provider_epoch(interface)
                    .is_some_and(|(provider, _)| provider == base.provider_id)
                    || changed_modules.contains(&base.provider_id)
            })
            .map(|(interface, _)| interface.clone())
            .collect::<Vec<_>>();
        for interface in interfaces {
            self.emit_interface_health(&interface, None, true);
        }
        self.module_health
            .interface_bases
            .retain(|interface, _| self.latest_service_health.contains_key(interface));

        let mut unhealthy = self
            .latest_service_health
            .values()
            .filter_map(|event| match event {
                ServiceEvent::InterfaceEvent { payload, .. } if payload["state"] != "healthy" => {
                    Some(payload.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        unhealthy.sort_by(|left, right| {
            (right["state"] == "unavailable")
                .cmp(&(left["state"] == "unavailable"))
                .then(left["interface"].as_str().cmp(&right["interface"].as_str()))
        });
        unhealthy.truncate(MAX_PUBLISHED_HEALTH);
        if unhealthy != self.module_health.published_interfaces {
            self.module_health.published_interfaces = unhealthy;
            self.module_health.revision += 1;
        }
        Ok(requests)
    }
}

/// Module lifecycle state machine.
use crate::manifest::{Manifest, ManifestSource};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

static HEALTH_REVISION: AtomicU64 = AtomicU64::new(0);

/// Process-wide counter that advances whenever any [`ModuleInstance`] health
/// layer changes. A consumer that projects health compares it against the
/// value it last saw instead of walking every module each turn.
pub fn module_health_revision() -> u64 {
    HEALTH_REVISION.load(Ordering::Relaxed)
}

/// The states a module moves through during its lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleState {
    Discovered,
    Resolved,
    Loaded,
    Initialized,
    Running,
    Suspended,
    Unloaded,
    Errored,
    /// Benched by the runtime supervisor after repeated recoverable failures.
    Quarantined,
}

impl std::fmt::Display for ModuleState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Discovered => write!(f, "discovered"),
            Self::Resolved => write!(f, "resolved"),
            Self::Loaded => write!(f, "loaded"),
            Self::Initialized => write!(f, "initialized"),
            Self::Running => write!(f, "running"),
            Self::Suspended => write!(f, "suspended"),
            Self::Unloaded => write!(f, "unloaded"),
            Self::Errored => write!(f, "errored"),
            Self::Quarantined => write!(f, "quarantined"),
        }
    }
}

/// The coarse health state exposed by the module/runtime boundary.
///
/// Dependency, supervision and script-reported health are kept separately on
/// [`ModuleInstance`] so a provider crash cannot mutate the resolved graph,
/// and a successful restart cannot hide a static dependency problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleHealthState {
    Healthy,
    Degraded,
    Unavailable,
}

impl ModuleHealthState {
    /// Order of the states, worst last.
    pub fn severity(self) -> u8 {
        match self {
            Self::Healthy => 0,
            Self::Degraded => 1,
            Self::Unavailable => 2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Degraded => "degraded",
            Self::Unavailable => "unavailable",
        }
    }
}

impl std::fmt::Display for ModuleHealthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Healthy => write!(f, "healthy"),
            Self::Degraded => write!(f, "degraded"),
            Self::Unavailable => write!(f, "unavailable"),
        }
    }
}

/// A declared host dependency a probe did not find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingDependency {
    /// Dependency kind; `binary` is the only kind probed.
    pub kind: String,
    pub name: String,
    pub version: Option<String>,
    pub optional: bool,
    /// Package that provides it, per distribution or package manager.
    pub packages: BTreeMap<String, String>,
}

/// A health record with enough context for diagnostics and availability
/// delivery. `since` changes only when the state changes, not on repeated
/// status refreshes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleHealthRecord {
    pub state: ModuleHealthState,
    pub reason: Option<String>,
    pub fix_suggestion: Option<String>,
    pub missing: Vec<MissingDependency>,
    pub degraded_features: Vec<String>,
    pub recoverable: bool,
    pub since: SystemTime,
}

impl Default for ModuleHealthRecord {
    fn default() -> Self {
        Self::healthy()
    }
}

impl ModuleHealthRecord {
    pub fn healthy() -> Self {
        Self::new(ModuleHealthState::Healthy, None, false)
    }

    pub fn degraded(reason: impl Into<String>) -> Self {
        Self::new(ModuleHealthState::Degraded, Some(reason.into()), true)
    }

    pub fn unavailable(reason: impl Into<String>, recoverable: bool) -> Self {
        Self::new(
            ModuleHealthState::Unavailable,
            Some(reason.into()),
            recoverable,
        )
    }

    fn new(state: ModuleHealthState, reason: Option<String>, recoverable: bool) -> Self {
        Self {
            state,
            reason,
            fix_suggestion: None,
            missing: Vec::new(),
            degraded_features: Vec::new(),
            recoverable,
            since: SystemTime::now(),
        }
    }

    pub fn with_fix_suggestion(mut self, fix_suggestion: Option<String>) -> Self {
        self.fix_suggestion = fix_suggestion;
        self
    }

    pub fn with_missing(mut self, missing: Vec<MissingDependency>) -> Self {
        self.missing = missing;
        self
    }

    pub fn with_degraded_features(mut self, features: Vec<String>) -> Self {
        self.degraded_features = features;
        self
    }

    pub fn with_recoverable(mut self, recoverable: bool) -> Self {
        self.recoverable = recoverable;
        self
    }

    fn same_apart_from_since(&self, other: &Self) -> bool {
        self.state == other.state
            && self.reason == other.reason
            && self.fix_suggestion == other.fix_suggestion
            && self.missing == other.missing
            && self.degraded_features == other.degraded_features
            && self.recoverable == other.recoverable
    }
}

/// A live module instance tracked by the core.
#[derive(Debug, Clone)]
pub struct ModuleInstance {
    pub manifest: std::sync::Arc<Manifest>,
    pub path: PathBuf,
    pub manifest_path: PathBuf,
    pub manifest_source: ManifestSource,
    pub state: ModuleState,
    pub error_count: u32,
    pub last_error: Option<String>,
    pub loaded_at: Option<Instant>,
    /// Health derived from the last committed installed graph and the
    /// dependency probe.
    pub static_health: ModuleHealthRecord,
    /// Health set by lifecycle supervision of the live frontend/backend
    /// runtime: starts, failures, quarantine and unloads.
    pub runtime_health: ModuleHealthRecord,
    /// What the module's running script last reported about itself, if
    /// anything. The owner clears it when that run ends.
    pub reported_health: Option<ModuleHealthRecord>,
    /// Set by the lifecycle supervisor; quarantined modules cannot be
    /// restarted until an explicit graph/configuration change clears it.
    pub quarantined: bool,
}

impl ModuleInstance {
    pub fn new(
        manifest: impl Into<std::sync::Arc<Manifest>>,
        path: PathBuf,
        manifest_path: PathBuf,
        manifest_source: ManifestSource,
    ) -> Self {
        Self {
            manifest: manifest.into(),
            path,
            manifest_path,
            manifest_source,
            state: ModuleState::Discovered,
            error_count: 0,
            last_error: None,
            loaded_at: None,
            static_health: ModuleHealthRecord::healthy(),
            runtime_health: ModuleHealthRecord::healthy(),
            reported_health: None,
            quarantined: false,
        }
    }

    pub fn id(&self) -> &str {
        &self.manifest.package.id
    }

    /// Transition to a new state, enforcing valid transitions.
    pub fn transition(&mut self, to: ModuleState) -> Result<(), LifecycleError> {
        let valid = matches!(
            (self.state, to),
            (ModuleState::Discovered, ModuleState::Resolved)
                | (ModuleState::Resolved, ModuleState::Loaded)
                | (ModuleState::Loaded, ModuleState::Initialized)
                | (ModuleState::Initialized, ModuleState::Running)
                | (ModuleState::Running, ModuleState::Suspended)
                | (ModuleState::Suspended, ModuleState::Running)
                | (ModuleState::Running, ModuleState::Unloaded)
                | (ModuleState::Suspended, ModuleState::Unloaded)
                | (ModuleState::Loaded, ModuleState::Unloaded)
                | (ModuleState::Initialized, ModuleState::Unloaded)
                | (ModuleState::Resolved, ModuleState::Unloaded)
                | (ModuleState::Discovered, ModuleState::Unloaded)
                | (ModuleState::Errored, ModuleState::Unloaded)
                | (ModuleState::Quarantined, ModuleState::Unloaded)
                | (_, ModuleState::Quarantined)
                | (_, ModuleState::Errored)
        );

        if !valid {
            return Err(LifecycleError::InvalidTransition {
                module_id: self.id().to_string(),
                from: self.state,
                to,
            });
        }

        if to == ModuleState::Loaded {
            self.loaded_at = Some(Instant::now());
        }

        if to == ModuleState::Errored {
            self.error_count += 1;
            self.set_runtime_health(ModuleHealthRecord::unavailable(
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "module runtime failed".to_string()),
                true,
            ));
        }

        if to == ModuleState::Quarantined {
            self.quarantined = true;
            self.set_runtime_health(ModuleHealthRecord::unavailable(
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "module runtime quarantined".to_string()),
                false,
            ));
        }

        if to == ModuleState::Unloaded {
            self.set_runtime_health(ModuleHealthRecord::unavailable("module unloaded", true));
        }

        self.state = to;
        Ok(())
    }

    /// Whether the module has errored too many times and should be disabled.
    pub fn should_disable(&self) -> bool {
        self.error_count >= 3
    }

    /// Return the effective health: the worst state any layer holds. Between
    /// layers in the same state the dependency layer comes first, because it
    /// names what to install, then supervision, then the script's own report.
    /// A runtime recovery therefore cannot mask a dependency failure, and a
    /// report cannot mask either.
    pub fn health(&self) -> ModuleHealthRecord {
        let mut effective = &self.static_health;
        for layer in std::iter::once(&self.runtime_health).chain(&self.reported_health) {
            if layer.state.severity() > effective.state.severity() {
                effective = layer;
            }
        }
        effective.clone()
    }

    pub fn set_static_health(&mut self, health: ModuleHealthRecord) {
        self.static_health = preserve_health_since(&self.static_health, health);
    }

    /// Record or clear the running script's own report.
    pub fn set_reported_health(&mut self, health: Option<ModuleHealthRecord>) {
        match (self.reported_health.as_ref(), health) {
            (None, None) => {}
            (Some(_), None) => {
                self.reported_health = None;
                HEALTH_REVISION.fetch_add(1, Ordering::Relaxed);
            }
            (Some(previous), Some(next)) => {
                self.reported_health = Some(preserve_health_since(previous, next));
            }
            (None, Some(next)) => {
                self.reported_health = Some(next);
                HEALTH_REVISION.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn mark_loaded(&mut self) -> Result<(), LifecycleError> {
        if self.quarantined {
            return Err(LifecycleError::Quarantined {
                module_id: self.id().to_string(),
            });
        }
        if matches!(self.state, ModuleState::Errored | ModuleState::Unloaded) {
            self.state = ModuleState::Resolved;
        }
        if self.state == ModuleState::Resolved {
            self.transition(ModuleState::Loaded)?;
        }
        Ok(())
    }

    pub fn mark_initialized(&mut self) -> Result<(), LifecycleError> {
        if self.state == ModuleState::Loaded {
            self.transition(ModuleState::Initialized)?;
        }
        Ok(())
    }

    pub fn mark_running(&mut self) -> Result<(), LifecycleError> {
        if self.quarantined {
            return Err(LifecycleError::Quarantined {
                module_id: self.id().to_string(),
            });
        }
        if self.state == ModuleState::Discovered {
            self.transition(ModuleState::Resolved)?;
        }
        self.mark_loaded()?;
        if self.state == ModuleState::Loaded {
            self.transition(ModuleState::Initialized)?;
        }
        if self.state == ModuleState::Initialized || self.state == ModuleState::Suspended {
            self.transition(ModuleState::Running)?;
        }
        self.set_runtime_health(ModuleHealthRecord::healthy());
        Ok(())
    }

    pub fn mark_degraded(&mut self, reason: impl Into<String>) {
        self.set_runtime_health(ModuleHealthRecord::degraded(reason));
    }

    pub fn mark_failed(&mut self, reason: impl Into<String>) -> Result<(), LifecycleError> {
        let reason = reason.into();
        self.last_error = Some(reason.clone());
        if self.state != ModuleState::Errored {
            self.transition(ModuleState::Errored)?;
        } else {
            self.error_count = self.error_count.saturating_add(1);
            self.set_runtime_health(ModuleHealthRecord::unavailable(reason, true));
        }
        Ok(())
    }

    pub fn mark_unloaded(&mut self) -> Result<(), LifecycleError> {
        if self.state != ModuleState::Unloaded {
            self.transition(ModuleState::Unloaded)?;
        }
        Ok(())
    }

    pub fn mark_quarantined(&mut self, reason: impl Into<String>) -> Result<(), LifecycleError> {
        let reason = reason.into();
        self.last_error = Some(reason.clone());
        self.set_runtime_health(ModuleHealthRecord::unavailable(reason, false));
        self.quarantined = true;
        if self.state != ModuleState::Quarantined {
            self.transition(ModuleState::Quarantined)?;
        }
        Ok(())
    }

    /// A deliberate re-enable/provider selection clears quarantine and makes
    /// the module eligible for a fresh load. It does not clear static graph
    /// health or historical error diagnostics.
    pub fn clear_quarantine(&mut self) {
        self.quarantined = false;
        if self.state == ModuleState::Quarantined {
            self.state = ModuleState::Resolved;
        }
        self.set_runtime_health(ModuleHealthRecord::healthy());
    }

    fn set_runtime_health(&mut self, health: ModuleHealthRecord) {
        self.runtime_health = preserve_health_since(&self.runtime_health, health);
    }
}

fn preserve_health_since(
    previous: &ModuleHealthRecord,
    mut next: ModuleHealthRecord,
) -> ModuleHealthRecord {
    if previous.state == next.state {
        next.since = previous.since;
    }
    if !previous.same_apart_from_since(&next) {
        HEALTH_REVISION.fetch_add(1, Ordering::Relaxed);
    }
    next
}

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error("invalid state transition for module '{module_id}': {from} -> {to}")]
    InvalidTransition {
        module_id: String,
        from: ModuleState,
        to: ModuleState,
    },
    #[error("module '{module_id}' is quarantined")]
    Quarantined { module_id: String },
}

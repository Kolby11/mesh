//! Logging, health reporting, and performance monitoring for modules.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use serde::Serialize;

mod summary;
pub use summary::{MAX_ISSUE_SUMMARY_CHARS, readable_module_name, summarize_issue_message};

/// Maximum number of retained issue records for one module instance. One
/// record is reserved for [`DIAGNOSTIC_OVERFLOW_ISSUE_CODE`].
pub const MAX_ISSUES_PER_INSTANCE: usize = 256;
/// Maximum UTF-8 byte length retained for an issue identity.
pub const MAX_ISSUE_CODE_BYTES: usize = 256;
/// Maximum UTF-8 byte length retained for an issue message.
pub const MAX_ISSUE_MESSAGE_BYTES: usize = 4 * 1024;
/// Maximum UTF-8 byte length retained for diagnostic source paths.
pub const MAX_ISSUE_SOURCE_PATH_BYTES: usize = 4 * 1024;
/// Maximum UTF-8 byte length of a generated health summary.
pub const MAX_HEALTH_SUMMARY_BYTES: usize = 8 * 1024;
/// The core-provided interface that publishes active issues to modules.
pub const DIAGNOSTICS_INTERFACE: &str = "mesh.diagnostics";
/// Stable issue identity used when any diagnostic budget is exceeded.
pub const DIAGNOSTIC_OVERFLOW_ISSUE_CODE: &str = "diagnostics:overflow";
/// Stable, bounded overflow text shared by health and debug consumers.
pub const DIAGNOSTIC_OVERFLOW_MESSAGE: &str =
    "diagnostic budget exceeded; some issues were truncated or dropped";

#[cfg(test)]
mod test_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering};

    static ALLOCATION_COUNT: AtomicU64 = AtomicU64::new(0);
    static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

    pub(super) struct CountingAllocator;

    pub(super) fn reset() {
        ALLOCATION_COUNT.store(0, Ordering::Relaxed);
        ALLOCATED_BYTES.store(0, Ordering::Relaxed);
    }

    pub(super) fn snapshot() -> (u64, u64) {
        (
            ALLOCATION_COUNT.load(Ordering::Relaxed),
            ALLOCATED_BYTES.load(Ordering::Relaxed),
        )
    }

    fn record(bytes: usize) {
        ALLOCATION_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let pointer = unsafe { System.alloc(layout) };
            if !pointer.is_null() {
                record(layout.size());
            }
            pointer
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let pointer = unsafe { System.alloc_zeroed(layout) };
            if !pointer.is_null() {
                record(layout.size());
            }
            pointer
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            unsafe { System.dealloc(pointer, layout) };
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
            if !new_pointer.is_null() {
                record(new_size);
            }
            new_pointer
        }
    }
}

#[cfg(test)]
#[global_allocator]
static TEST_ALLOCATOR: test_alloc::CountingAllocator = test_alloc::CountingAllocator;

/// Stable categories shared by runtime and debug diagnostics.
///
/// Parser/compiler crates intentionally keep their own low-level dependency
/// boundary, so they convert their typed categories to these values at the
/// shell boundary. The serialized names are part of the debug/service API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCategory {
    Runtime,
    Script,
    Interface,
    Storage,
    Parse,
    Template,
    Style,
    Props,
    Semantics,
    I18n,
    Import,
    Compilation,
    Validation,
    Source,
    /// Reserved wire value for lifecycle diagnostics. The current lifecycle
    /// helpers retain their producer identity in the issue code and use the
    /// generic runtime issue path until that contract is unified.
    Lifecycle,
    /// Reserved wire value for configuration diagnostics. Settings and config
    /// producers currently expose their typed `SettingsDiagnostic` records
    /// through their owning APIs.
    Configuration,
    /// Reserved wire value for resource diagnostics. Resource discovery and
    /// resolution currently expose `ResourceExplanationSnapshot` records from
    /// the resource owner rather than shared module diagnostics.
    Resource,
    /// A module that needs a newer runtime than the running process.
    Compatibility,
}

impl DiagnosticCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::Script => "script",
            Self::Interface => "interface",
            Self::Storage => "storage",
            Self::Parse => "parse",
            Self::Template => "template",
            Self::Style => "style",
            Self::Props => "props",
            Self::Semantics => "semantics",
            Self::I18n => "i18n",
            Self::Import => "import",
            Self::Compilation => "compilation",
            Self::Validation => "validation",
            Self::Source => "source",
            Self::Lifecycle => "lifecycle",
            Self::Configuration => "configuration",
            Self::Resource => "resource",
            Self::Compatibility => "compatibility",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct DiagnosticSourceSpan {
    pub start: usize,
    pub end: usize,
}

impl DiagnosticSourceSpan {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthStatus {
    Healthy,
    Degraded(String),
    Error(String),
}

impl fmt::Display for HealthStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Healthy => write!(f, "healthy"),
            Self::Degraded(msg) => write!(f, "degraded: {msg}"),
            Self::Error(msg) => write!(f, "error: {msg}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticIssue {
    pub module_id: String,
    pub instance_id: String,
    pub issue_code: String,
    pub category: DiagnosticCategory,
    pub severity: IssueSeverity,
    pub message: String,
    pub source_path: Option<String>,
    pub source_span: Option<DiagnosticSourceSpan>,
    pub first_seen: SystemTime,
    pub last_seen: SystemTime,
    pub count: u64,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticInstanceSnapshot {
    pub instance_id: String,
    pub health: HealthStatus,
    pub issues: Vec<DiagnosticIssue>,
    pub active_issues: Vec<DiagnosticIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticModuleSnapshot {
    pub module_id: String,
    pub health: HealthStatus,
    pub instances: Vec<DiagnosticInstanceSnapshot>,
}

#[derive(Debug, Clone)]
pub struct Diagnostics {
    module_id: String,
    instance_id: String,
    state: Arc<Mutex<DiagnosticsState>>,
    generation: Arc<AtomicU64>,
    #[cfg(test)]
    lock_acquisitions: Arc<AtomicU64>,
}

#[derive(Debug)]
struct DiagnosticsState {
    error_count: u64,
    issues: HashMap<String, DiagnosticIssue>,
}

impl Diagnostics {
    pub fn new(module_id: impl Into<String>) -> Self {
        Self::new_instance(module_id, "")
    }

    pub fn new_instance(module_id: impl Into<String>, instance_id: impl Into<String>) -> Self {
        Self::new_instance_with_generation(module_id, instance_id, Arc::new(AtomicU64::new(0)))
    }

    fn new_instance_with_generation(
        module_id: impl Into<String>,
        instance_id: impl Into<String>,
        generation: Arc<AtomicU64>,
    ) -> Self {
        Self {
            module_id: module_id.into(),
            instance_id: instance_id.into(),
            state: Arc::new(Mutex::new(DiagnosticsState {
                error_count: 0,
                issues: HashMap::new(),
            })),
            generation,
            #[cfg(test)]
            lock_acquisitions: Arc::new(AtomicU64::new(0)),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, DiagnosticsState> {
        #[cfg(test)]
        self.lock_acquisitions.fetch_add(1, Ordering::Relaxed);
        self.state.lock().unwrap()
    }

    fn cloned_issues(&self) -> Vec<DiagnosticIssue> {
        let state = self.lock_state();
        state.issues.values().cloned().collect()
    }

    #[cfg(test)]
    fn reset_lock_acquisitions(&self) {
        self.lock_acquisitions.store(0, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn lock_acquisition_count(&self) -> u64 {
        self.lock_acquisitions.load(Ordering::Relaxed)
    }

    /// A revision that advances whenever this instance's issues change (and
    /// with any other instance sharing its collector), so a cached issue list
    /// stays valid while it is unchanged.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Resolve only the generic runtime issue. Other active issues remain
    /// visible, so a successful operation cannot hide an unresolved fault.
    pub fn healthy(&self) {
        self.resolve_issue("runtime");
    }

    pub fn degraded(&self, message: impl Into<String>) {
        self.record_issue("runtime", IssueSeverity::Warning, message);
    }

    pub fn error(&self, message: impl Into<String>) {
        self.record_issue("runtime", IssueSeverity::Error, message);
    }

    /// Record or refresh one stable issue. The code, not the message, is the
    /// identity, so changing details updates one row instead of appending a
    /// duplicate. The return value is true only when the issue became active.
    pub fn record_issue(
        &self,
        issue_code: impl Into<String>,
        severity: IssueSeverity,
        message: impl Into<String>,
    ) -> bool {
        self.record_issue_inner(
            issue_code.into(),
            None,
            severity,
            message.into(),
            None,
            None,
        )
    }

    /// Record an issue with typed category and source metadata. Existing issue
    /// history remains deduplicated by `issue_code`, while the latest typed
    /// metadata is refreshed with the message.
    pub fn record_issue_with_source(
        &self,
        issue_code: impl Into<String>,
        category: DiagnosticCategory,
        severity: IssueSeverity,
        message: impl Into<String>,
        source_path: Option<String>,
        source_span: Option<DiagnosticSourceSpan>,
    ) -> bool {
        self.record_issue_inner(
            issue_code.into(),
            Some(category),
            severity,
            message.into(),
            source_path,
            source_span,
        )
    }

    fn record_issue_inner(
        &self,
        issue_code: String,
        category: Option<DiagnosticCategory>,
        severity: IssueSeverity,
        message: String,
        source_path: Option<String>,
        source_span: Option<DiagnosticSourceSpan>,
    ) -> bool {
        let (issue_code, code_truncated) = bounded_issue_code(issue_code);
        let (message, message_truncated) = truncate_owned(message, MAX_ISSUE_MESSAGE_BYTES);
        let (source_path, source_path_truncated) = source_path
            .map(|path| truncate_owned(path, MAX_ISSUE_SOURCE_PATH_BYTES))
            .map_or((None, false), |(path, truncated)| (Some(path), truncated));
        let input_truncated = code_truncated || message_truncated || source_path_truncated;
        let now = SystemTime::now();
        let mut state = self.lock_state();
        if issue_code == DIAGNOSTIC_OVERFLOW_ISSUE_CODE {
            self.record_overflow_locked(&mut state, now, None);
            drop(state);
            self.generation.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let mut capacity_exceeded = false;
        let newly_active = if let Some(issue) = state.issues.get_mut(&issue_code) {
            let newly_active = !issue.active;
            let previous_severity = issue.severity;
            if newly_active {
                issue.severity = severity;
            } else {
                issue.severity = issue.severity.max(severity);
            }
            issue.message = message;
            if let Some(category) = category {
                issue.category = category;
            }
            if source_path.is_some() {
                issue.source_path = source_path;
            }
            if source_span.is_some() {
                issue.source_span = source_span;
            }
            issue.last_seen = now;
            issue.count = issue.count.saturating_add(1);
            issue.active = true;
            if issue.severity == IssueSeverity::Error
                && (newly_active || previous_severity != IssueSeverity::Error)
            {
                state.error_count = state.error_count.saturating_add(1);
            }
            newly_active
        } else if state.issues.len() >= MAX_ISSUES_PER_INSTANCE.saturating_sub(1) {
            self.record_overflow_locked(&mut state, now, Some(severity));
            capacity_exceeded = true;
            false
        } else {
            if severity == IssueSeverity::Error {
                state.error_count = state.error_count.saturating_add(1);
            }
            state.issues.insert(
                issue_code.clone(),
                DiagnosticIssue {
                    module_id: self.module_id.clone(),
                    instance_id: self.instance_id.clone(),
                    issue_code,
                    category: category.unwrap_or(DiagnosticCategory::Runtime),
                    severity,
                    message,
                    source_path,
                    source_span,
                    first_seen: now,
                    last_seen: now,
                    count: 1,
                    active: true,
                },
            );
            true
        };
        if input_truncated && !capacity_exceeded {
            self.record_overflow_locked(&mut state, now, None);
        }
        drop(state);
        self.generation.fetch_add(1, Ordering::Relaxed);
        newly_active
    }

    pub fn resolve_issue(&self, issue_code: &str) -> bool {
        let (issue_code, _) = bounded_issue_code(issue_code.to_owned());
        let mut state = self.lock_state();
        let resolved = state.issues.get_mut(&issue_code).is_some_and(|issue| {
            if !issue.active {
                return false;
            }
            issue.active = false;
            issue.last_seen = SystemTime::now();
            true
        });
        drop(state);
        if resolved {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
        resolved
    }

    pub fn record_handler_error(
        &self,
        component_id: impl Into<String>,
        handler_name: impl Into<String>,
        message: impl Into<String>,
    ) -> bool {
        self.record_handler_error_with_source(component_id, handler_name, message, None, None)
    }

    pub fn record_handler_error_with_source(
        &self,
        component_id: impl Into<String>,
        handler_name: impl Into<String>,
        message: impl Into<String>,
        source_path: Option<String>,
        source_span: Option<DiagnosticSourceSpan>,
    ) -> bool {
        let component_id = component_id.into();
        let handler_name = handler_name.into();
        self.record_issue_with_source(
            format!("handler:{component_id}:{handler_name}"),
            DiagnosticCategory::Script,
            IssueSeverity::Error,
            format!(
                "handler '{handler_name}' failed in component '{component_id}': {}",
                message.into()
            ),
            source_path,
            source_span,
        )
    }

    pub fn record_missing_icon(
        &self,
        semantic_name: impl Into<String>,
        tried: Vec<String>,
    ) -> bool {
        let semantic_name = semantic_name.into();
        let details = if tried.is_empty() {
            "no configured candidates".to_string()
        } else {
            format!("tried {}", tried.join(", "))
        };
        self.record_issue(
            format!("missing-icon:{semantic_name}"),
            IssueSeverity::Warning,
            format!(
                "missing icon '{semantic_name}' for module '{}': {details}",
                self.module_id
            ),
        )
    }

    pub fn record_optional_missing_icon(
        &self,
        semantic_name: impl Into<String>,
        tried: Vec<String>,
    ) -> bool {
        let semantic_name = semantic_name.into();
        let details = if tried.is_empty() {
            "no configured candidates".to_string()
        } else {
            format!("tried {}", tried.join(", "))
        };
        self.record_issue(
            format!("missing-optional-icon:{semantic_name}"),
            IssueSeverity::Warning,
            format!(
                "missing optional icon '{semantic_name}' for module '{}': {details}",
                self.module_id
            ),
        )
    }

    pub fn record_lifecycle_error(
        &self,
        provider_id: impl Into<String>,
        stage: impl Into<String>,
        message: impl Into<String>,
    ) -> bool {
        let provider_id = provider_id.into();
        let stage = stage.into();
        self.record_issue(
            lifecycle_issue_code(&provider_id, &stage),
            IssueSeverity::Error,
            format!(
                "backend lifecycle '{stage}' failed for provider '{provider_id}': {}",
                message.into()
            ),
        )
    }

    pub fn resolve_lifecycle_error(&self, provider_id: &str, stage: &str) -> bool {
        self.resolve_issue(&lifecycle_issue_code(provider_id, stage))
    }

    pub fn resolve_lifecycle_errors(&self, provider_id: &str) -> usize {
        let prefix = format!("lifecycle:{provider_id}:");
        let codes = self
            .lock_state()
            .issues
            .keys()
            .filter(|code| code.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        codes.iter().filter(|code| self.resolve_issue(code)).count()
    }

    pub fn health(&self) -> HealthStatus {
        let state = self.lock_state();
        health_from_issues(state.issues.values().filter(|issue| issue.active))
    }

    pub fn active_issues(&self) -> Vec<DiagnosticIssue> {
        self.issues()
            .into_iter()
            .filter(|issue| issue.active)
            .collect()
    }

    pub fn issues(&self) -> Vec<DiagnosticIssue> {
        let mut issues = self.cloned_issues();
        issues.sort_unstable_by(|left, right| left.issue_code.cmp(&right.issue_code));
        issues
    }

    /// Capture one coherent point-in-time view of this module instance.
    /// History, active issues, and health all derive from the same cloned and
    /// once-sorted issue list, so they cannot disagree because an issue changed
    /// between independent lock acquisitions.
    pub fn snapshot(&self) -> DiagnosticInstanceSnapshot {
        let mut issues = self.cloned_issues();
        issues.sort_unstable_by(|left, right| left.issue_code.cmp(&right.issue_code));
        let active_issues = issues
            .iter()
            .filter(|issue| issue.active)
            .cloned()
            .collect();
        let health = health_from_sorted_issues(&issues);
        DiagnosticInstanceSnapshot {
            instance_id: self.instance_id.clone(),
            health,
            issues,
            active_issues,
        }
    }

    pub fn error_count(&self) -> u64 {
        self.lock_state().error_count
    }

    /// Record the bounded overflow issue. `omitted` is the severity of an
    /// issue dropped for capacity, so the overflow issue never reports a
    /// milder state than the issues it stands for.
    fn record_overflow_locked(
        &self,
        state: &mut DiagnosticsState,
        now: SystemTime,
        omitted: Option<IssueSeverity>,
    ) {
        let severity = omitted.map_or(IssueSeverity::Warning, |omitted| {
            omitted.max(IssueSeverity::Warning)
        });
        if let Some(issue) = state.issues.get_mut(DIAGNOSTIC_OVERFLOW_ISSUE_CODE) {
            let was_error = issue.active && issue.severity == IssueSeverity::Error;
            issue.severity = if issue.active {
                issue.severity.max(severity)
            } else {
                severity
            };
            issue.last_seen = now;
            issue.count = issue.count.saturating_add(1);
            issue.active = true;
            if issue.severity == IssueSeverity::Error && !was_error {
                state.error_count = state.error_count.saturating_add(1);
            }
            return;
        }

        if state.issues.len() >= MAX_ISSUES_PER_INSTANCE {
            let evicted = state
                .issues
                .keys()
                .filter(|code| code.as_str() != DIAGNOSTIC_OVERFLOW_ISSUE_CODE)
                .max()
                .cloned();
            if let Some(evicted) = evicted {
                state.issues.remove(&evicted);
            }
        }
        if severity == IssueSeverity::Error {
            state.error_count = state.error_count.saturating_add(1);
        }
        state.issues.insert(
            DIAGNOSTIC_OVERFLOW_ISSUE_CODE.to_string(),
            DiagnosticIssue {
                module_id: self.module_id.clone(),
                instance_id: self.instance_id.clone(),
                issue_code: DIAGNOSTIC_OVERFLOW_ISSUE_CODE.to_string(),
                category: DiagnosticCategory::Runtime,
                severity,
                message: DIAGNOSTIC_OVERFLOW_MESSAGE.to_string(),
                source_path: None,
                source_span: None,
                first_seen: now,
                last_seen: now,
                count: 1,
                active: true,
            },
        );
    }
}

/// Bounds an issue code to [`MAX_ISSUE_CODE_BYTES`] while keeping it a stable,
/// distinct identity: an oversized code keeps a readable prefix followed by
/// `#` and a 64-bit FNV-1a digest of the whole original code, so recording and
/// resolving the same long code agree and codes sharing a prefix stay apart.
fn bounded_issue_code(code: String) -> (String, bool) {
    if code.len() <= MAX_ISSUE_CODE_BYTES {
        return (code, false);
    }
    let digest = code.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let suffix = format!("#{digest:016x}");
    let (mut prefix, _) = truncate_owned(code, MAX_ISSUE_CODE_BYTES - suffix.len());
    prefix.push_str(&suffix);
    (prefix, true)
}

fn truncate_owned(mut value: String, max_bytes: usize) -> (String, bool) {
    if value.len() <= max_bytes {
        return (value, false);
    }
    let mut boundary = max_bytes;
    while !value.is_char_boundary(boundary) {
        boundary = boundary.saturating_sub(1);
    }
    value.truncate(boundary);
    (value, true)
}

fn lifecycle_issue_code(provider_id: &str, stage: &str) -> String {
    format!("lifecycle:{provider_id}:{stage}")
}

fn health_from_issues<'a>(issues: impl Iterator<Item = &'a DiagnosticIssue>) -> HealthStatus {
    let mut issues = issues.collect::<Vec<_>>();
    issues.sort_by(|left, right| {
        right
            .severity
            .cmp(&left.severity)
            .then_with(|| left.issue_code.cmp(&right.issue_code))
    });
    let Some(first) = issues.first() else {
        return HealthStatus::Healthy;
    };
    let details = bounded_health_details(issues.iter().copied());
    match first.severity {
        IssueSeverity::Warning => HealthStatus::Degraded(details),
        IssueSeverity::Error => HealthStatus::Error(details),
    }
}

fn health_from_sorted_issues(issues: &[DiagnosticIssue]) -> HealthStatus {
    let has_error = issues
        .iter()
        .any(|issue| issue.active && issue.severity == IssueSeverity::Error);
    let severity = if has_error {
        IssueSeverity::Error
    } else if issues.iter().any(|issue| issue.active) {
        IssueSeverity::Warning
    } else {
        return HealthStatus::Healthy;
    };

    let details = issues
        .iter()
        .filter(|issue| issue.active && issue.severity == severity)
        .chain(
            has_error
                .then(|| {
                    issues
                        .iter()
                        .filter(|issue| issue.active && issue.severity == IssueSeverity::Warning)
                })
                .into_iter()
                .flatten(),
        );
    let details = bounded_health_details(details);
    match severity {
        IssueSeverity::Warning => HealthStatus::Degraded(details),
        IssueSeverity::Error => HealthStatus::Error(details),
    }
}

fn bounded_health_details<'a>(issues: impl Iterator<Item = &'a DiagnosticIssue>) -> String {
    let detail_limit = MAX_HEALTH_SUMMARY_BYTES.saturating_sub("degraded: ".len());
    let mut details = String::new();
    let mut truncated = false;
    for issue in issues {
        let detail = format!("{}: {}", issue.issue_code, issue.message);
        let separator = if details.is_empty() { "" } else { "; " };
        if details
            .len()
            .saturating_add(separator.len())
            .saturating_add(detail.len())
            <= detail_limit
        {
            details.push_str(separator);
            details.push_str(&detail);
        } else {
            truncated = true;
        }
    }

    if truncated {
        let marker = format!(
            "{}: {}",
            DIAGNOSTIC_OVERFLOW_ISSUE_CODE, DIAGNOSTIC_OVERFLOW_MESSAGE
        );
        let separator = if details.is_empty() { "" } else { "; " };
        let required = separator.len().saturating_add(marker.len());
        if required > detail_limit {
            details.clear();
            details.push_str(&marker[..detail_limit]);
        } else {
            let available = detail_limit.saturating_sub(required);
            if details.len() > available {
                details = truncate_owned(details, available).0;
            }
            if !details.is_empty() {
                details.push_str(separator);
            }
            details.push_str(&marker);
        }
    }
    details
}

#[derive(Debug)]
pub struct DiagnosticsCollector {
    modules: BTreeMap<(String, String), Diagnostics>,
    generation: Arc<AtomicU64>,
}

impl Default for DiagnosticsCollector {
    fn default() -> Self {
        Self {
            modules: BTreeMap::new(),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl DiagnosticsCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Monotonic revision of all registered diagnostic state. Runtime
    /// snapshots use this as a cheap cache key instead of rebuilding the
    /// complete issue projection just to discover whether it changed.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// Registering an existing identity replaces its old issue set. This
    /// makes remount/profile activation explicit and prevents stale rows from
    /// accumulating across generations.
    pub fn register(&mut self, module_id: impl Into<String>) -> Diagnostics {
        self.register_instance(module_id, "")
    }

    pub fn register_instance(
        &mut self,
        module_id: impl Into<String>,
        instance_id: impl Into<String>,
    ) -> Diagnostics {
        let module_id = module_id.into();
        let instance_id = instance_id.into();
        let diagnostics = Diagnostics::new_instance_with_generation(
            module_id.clone(),
            instance_id.clone(),
            Arc::clone(&self.generation),
        );
        self.modules
            .insert((module_id, instance_id), diagnostics.clone());
        self.generation.fetch_add(1, Ordering::Relaxed);
        diagnostics
    }

    /// Diagnostics for an instance that is prepared but not mounted yet. They
    /// are collected only once [`attach`](Self::attach)ed, so a prepared
    /// replacement does not displace the live instance it may never replace.
    pub fn detached_instance(
        &self,
        module_id: impl Into<String>,
        instance_id: impl Into<String>,
    ) -> Diagnostics {
        Diagnostics::new_instance_with_generation(
            module_id,
            instance_id,
            Arc::clone(&self.generation),
        )
    }

    /// Collect `diagnostics` under its own identity, replacing what was
    /// registered there.
    pub fn attach(&mut self, diagnostics: Diagnostics) {
        self.modules.insert(
            (
                diagnostics.module_id().to_string(),
                diagnostics.instance_id().to_string(),
            ),
            diagnostics,
        );
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn unregister(&mut self, module_id: &str, instance_id: &str) -> bool {
        let removed = self
            .modules
            .remove(&(module_id.to_string(), instance_id.to_string()))
            .is_some();
        if removed {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
        removed
    }

    pub fn record_lifecycle_error(
        &mut self,
        provider_id: impl Into<String>,
        stage: impl Into<String>,
        message: impl Into<String>,
    ) -> bool {
        let provider_id = provider_id.into();
        // Lifecycle failures are module-level unless the caller has an
        // explicit `Diagnostics` instance. Never infer a frontend instance
        // from map order: a provider module may also have several mounted
        // component instances, none of which owns the backend failure.
        let diagnostics = self
            .modules
            .get(&(provider_id.clone(), String::new()))
            .cloned()
            .unwrap_or_else(|| self.register_instance(provider_id.clone(), ""));
        diagnostics.record_lifecycle_error(provider_id, stage, message)
    }

    /// Record a shell-supervised component/runtime failure against the exact
    /// mounted instance. Unlike the legacy lifecycle helper this keeps the
    /// diagnostic category and wording about component execution rather than
    /// implying that a backend provider failed.
    pub fn record_component_runtime_error(
        &mut self,
        module_id: impl Into<String>,
        instance_id: impl Into<String>,
        phase: impl Into<String>,
        message: impl Into<String>,
    ) -> bool {
        let module_id = module_id.into();
        let instance_id = instance_id.into();
        let phase = phase.into();
        let diagnostics = self
            .modules
            .get(&(module_id.clone(), instance_id.clone()))
            .cloned()
            .unwrap_or_else(|| self.register_instance(module_id.clone(), instance_id.clone()));
        diagnostics.record_issue_with_source(
            format!("component-runtime:{module_id}:{instance_id}:{phase}"),
            DiagnosticCategory::Runtime,
            IssueSeverity::Error,
            format!(
                "component runtime '{phase}' failed for module '{module_id}' instance '{instance_id}': {}; the failed work was contained",
                message.into()
            ),
            None,
            None,
        )
    }

    /// Record a typed issue for a module-owned instance, creating the
    /// diagnostic identity only when the first issue is observed. This keeps
    /// shell-generated metadata diagnostics visible even before a module has a
    /// mounted runtime.
    pub fn record_instance_issue_with_source(
        &mut self,
        module_id: impl Into<String>,
        instance_id: impl Into<String>,
        issue_code: impl Into<String>,
        category: DiagnosticCategory,
        severity: IssueSeverity,
        message: impl Into<String>,
        source_path: Option<String>,
        source_span: Option<DiagnosticSourceSpan>,
    ) -> bool {
        let module_id = module_id.into();
        let instance_id = instance_id.into();
        let diagnostics = self
            .modules
            .get(&(module_id.clone(), instance_id.clone()))
            .cloned()
            .unwrap_or_else(|| self.register_instance(module_id, instance_id));
        diagnostics.record_issue_with_source(
            issue_code,
            category,
            severity,
            message,
            source_path,
            source_span,
        )
    }

    /// Resolve one issue for one exact module instance without hiding
    /// independent issues owned by that instance.
    pub fn resolve_instance_issue(
        &self,
        module_id: &str,
        instance_id: &str,
        issue_code: &str,
    ) -> bool {
        self.modules
            .get(&(module_id.to_string(), instance_id.to_string()))
            .is_some_and(|diagnostics| diagnostics.resolve_issue(issue_code))
    }

    pub fn resolve_lifecycle_errors(&self, provider_id: &str) -> usize {
        self.modules
            .get(&(provider_id.to_string(), String::new()))
            .map(|diagnostics| diagnostics.resolve_lifecycle_errors(provider_id))
            .unwrap_or(0)
    }

    /// Resolve one lifecycle stage without clearing unrelated failures owned by
    /// the module-level diagnostics record. Supervisors that publish
    /// independent health domains (for example the shell's file watcher) use
    /// this for recovery. It intentionally does not search mounted instances.
    pub fn resolve_lifecycle_error(&self, provider_id: &str, stage: &str) -> bool {
        self.modules
            .get(&(provider_id.to_string(), String::new()))
            .is_some_and(|diagnostics| diagnostics.resolve_lifecycle_error(provider_id, stage))
    }

    /// Every active issue of every registered instance.
    pub fn active_issues(&self) -> Vec<DiagnosticIssue> {
        self.modules
            .values()
            .flat_map(Diagnostics::active_issues)
            .collect()
    }

    /// Return deterministic module aggregates with instance issue detail.
    pub fn snapshot(&self) -> Vec<DiagnosticModuleSnapshot> {
        let mut modules = BTreeMap::<String, Vec<DiagnosticInstanceSnapshot>>::new();
        for ((module_id, _), diagnostics) in &self.modules {
            modules
                .entry(module_id.clone())
                .or_default()
                .push(diagnostics.snapshot());
        }

        modules
            .into_iter()
            .map(|(module_id, instances)| {
                let health = health_from_issues(
                    instances
                        .iter()
                        .flat_map(|instance| instance.active_issues.iter()),
                );
                DiagnosticModuleSnapshot {
                    module_id,
                    health,
                    instances,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_detached_instance_is_collected_only_once_attached() {
        let mut collector = DiagnosticsCollector::new();
        let live = collector.register_instance("@test/bar", "bar");
        let replacement = collector.detached_instance("@test/bar", "bar");
        live.error("live fault");
        replacement.error("replacement fault");
        assert!(format!("{:?}", collector.snapshot()).contains("live fault"));

        collector.unregister("@test/bar", "bar");
        collector.attach(replacement);
        let snapshot = format!("{:?}", collector.snapshot());
        assert!(snapshot.contains("replacement fault"));
        assert!(!snapshot.contains("live fault"));
    }

    #[test]
    fn handler_errors_are_deduplicated_by_stable_issue_code() {
        let diagnostics = Diagnostics::new("@test/frontend");

        assert!(diagnostics.record_handler_error("@test/frontend", "onChange", "boom"));
        assert!(!diagnostics.record_handler_error("@test/frontend", "onChange", "changed"));
        assert!(diagnostics.record_handler_error("@test/frontend", "onRelease", "boom"));

        assert_eq!(diagnostics.error_count(), 2);
        assert_eq!(diagnostics.active_issues().len(), 2);
        assert!(matches!(diagnostics.health(), HealthStatus::Error(_)));
        assert_eq!(diagnostics.issues()[0].category, DiagnosticCategory::Script);
    }

    #[test]
    fn reserved_diagnostic_categories_keep_stable_wire_values() {
        for (category, wire_name) in [
            (DiagnosticCategory::Lifecycle, "lifecycle"),
            (DiagnosticCategory::Configuration, "configuration"),
            (DiagnosticCategory::Resource, "resource"),
        ] {
            assert_eq!(category.as_str(), wire_name);
            assert_eq!(
                serde_json::to_string(&category).unwrap(),
                format!("\"{wire_name}\"")
            );
        }
    }

    #[test]
    fn structured_issue_metadata_survives_deduplication_and_updates() {
        let diagnostics = Diagnostics::new("@test/frontend");
        let span = DiagnosticSourceSpan::new(12, 18);

        assert!(diagnostics.record_issue_with_source(
            "component-parse",
            DiagnosticCategory::Template,
            IssueSeverity::Error,
            "first",
            Some("/tmp/main.mesh".into()),
            Some(span),
        ));
        assert!(!diagnostics.record_issue_with_source(
            "component-parse",
            DiagnosticCategory::Style,
            IssueSeverity::Error,
            "updated",
            Some("/tmp/main.mesh".into()),
            Some(DiagnosticSourceSpan::new(20, 24)),
        ));

        let issue = &diagnostics.issues()[0];
        assert_eq!(issue.category, DiagnosticCategory::Style);
        assert_eq!(issue.source_path.as_deref(), Some("/tmp/main.mesh"));
        assert_eq!(issue.source_span, Some(DiagnosticSourceSpan::new(20, 24)));
        assert_eq!(issue.message, "updated");
    }

    #[test]
    fn missing_icon_diagnostics_are_deduplicated_and_aggregate() {
        let diagnostics = Diagnostics::new("@mesh/quick-settings");

        assert!(
            diagnostics.record_missing_icon("audio-volume-muted", vec!["material:nope".into()])
        );
        assert!(
            !diagnostics.record_missing_icon("audio-volume-muted", vec!["material:nope".into()])
        );
        assert!(diagnostics.record_missing_icon("network-wireless", vec!["material:nope".into()]));

        assert_eq!(diagnostics.error_count(), 0);
        match diagnostics.health() {
            HealthStatus::Degraded(message) => {
                assert!(message.contains("network-wireless"));
                assert!(message.contains("material:nope"));
            }
            other => panic!("expected degraded health, got {other:?}"),
        }
    }

    #[test]
    fn lifecycle_errors_are_keyed_by_provider_and_stage() {
        let diagnostics = Diagnostics::new("@mesh/pipewire-audio");

        assert!(diagnostics.record_lifecycle_error("@mesh/pipewire-audio", "poll", "boom 1"));
        assert!(!diagnostics.record_lifecycle_error("@mesh/pipewire-audio", "poll", "boom 2"));
        assert!(diagnostics.record_lifecycle_error("@mesh/pipewire-audio", "init", "boom"));

        assert_eq!(diagnostics.error_count(), 2);
        let snapshot = diagnostics.snapshot();
        assert_eq!(snapshot.issues.len(), 2);
        let poll = snapshot
            .issues
            .iter()
            .find(|issue| issue.issue_code.ends_with(":poll"))
            .expect("poll lifecycle issue should be present");
        assert_eq!(poll.count, 2);
        assert!(poll.active);
        assert!(snapshot.active_issues.iter().all(|issue| issue.active));
    }

    #[test]
    fn resolving_an_issue_restores_health_without_erasing_history() {
        let diagnostics = Diagnostics::new("@test/backend");

        diagnostics.record_issue("fatal", IssueSeverity::Error, "unrecoverable");
        diagnostics.degraded("later warning");
        diagnostics.healthy();
        assert!(matches!(diagnostics.health(), HealthStatus::Error(_)));

        diagnostics.resolve_issue("runtime");
        assert!(matches!(diagnostics.health(), HealthStatus::Error(_)));
        diagnostics.resolve_issue("fatal");
        assert!(matches!(diagnostics.health(), HealthStatus::Healthy));
        assert_eq!(diagnostics.active_issues().len(), 0);
        assert_eq!(diagnostics.error_count(), 1);
    }

    #[test]
    fn a_warning_cannot_downgrade_an_active_error() {
        let diagnostics = Diagnostics::new("@test/module");

        diagnostics.error("hard failure");
        diagnostics.degraded("soft follow-up");

        assert!(matches!(diagnostics.health(), HealthStatus::Error(_)));
        assert_eq!(diagnostics.error_count(), 1);
    }

    #[test]
    fn collector_replaces_and_unregisters_instance_registrations_deterministically() {
        let mut collector = DiagnosticsCollector::new();
        let first = collector.register_instance("@test/module", "z");
        first.degraded("old");
        collector.register_instance("@test/module", "z");
        let second = collector.register_instance("@test/module", "a");
        second.error("new");

        let snapshot = collector.snapshot();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].module_id, "@test/module");
        assert!(matches!(snapshot[0].health, HealthStatus::Error(_)));
        assert_eq!(
            snapshot[0]
                .instances
                .iter()
                .map(|instance| instance.instance_id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "z"]
        );
        assert!(snapshot[0].instances[1].active_issues.is_empty());

        assert!(collector.unregister("@test/module", "a"));
        assert!(!collector.unregister("@test/module", "a"));
        assert_eq!(collector.snapshot()[0].instances.len(), 1);
    }

    #[test]
    fn collector_lifecycle_helpers_use_module_identity_not_first_instance() {
        let mut collector = DiagnosticsCollector::new();
        let first = collector.register_instance("@test/backend", "first");
        let second = collector.register_instance("@test/backend", "second");
        first.record_lifecycle_error("@test/backend", "poll", "first failure");
        second.record_lifecycle_error("@test/backend", "poll", "second failure");

        assert!(collector.record_lifecycle_error("@test/backend", "init", "module failure"));
        let snapshot = collector.snapshot();
        let instances = &snapshot[0].instances;
        let module_instance = instances
            .iter()
            .find(|instance| instance.instance_id.is_empty())
            .expect("module-level lifecycle diagnostics should use the empty instance id");
        assert!(
            module_instance
                .active_issues
                .iter()
                .any(|issue| issue.issue_code.ends_with(":init"))
        );
        assert!(instances.iter().any(|instance| {
            instance.instance_id == "first"
                && instance
                    .active_issues
                    .iter()
                    .any(|issue| issue.issue_code.ends_with(":poll"))
        }));
        assert!(instances.iter().any(|instance| {
            instance.instance_id == "second"
                && instance
                    .active_issues
                    .iter()
                    .any(|issue| issue.issue_code.ends_with(":poll"))
        }));

        assert!(collector.resolve_lifecycle_error("@test/backend", "init"));
        assert_eq!(collector.resolve_lifecycle_errors("@test/backend"), 0);
        let snapshot = collector.snapshot();
        let instances = &snapshot[0].instances;
        assert!(instances.iter().any(|instance| {
            instance.instance_id.is_empty() && instance.active_issues.is_empty()
        }));
        assert!(instances.iter().all(|instance| {
            instance.instance_id.is_empty()
                || instance
                    .active_issues
                    .iter()
                    .any(|issue| issue.issue_code.ends_with(":poll"))
        }));
    }

    #[test]
    fn instance_snapshot_keeps_history_active_issues_and_health_coherent() {
        let diagnostics = Diagnostics::new_instance("@test/module", "instance");
        diagnostics.record_issue("warning", IssueSeverity::Warning, "warning message");
        diagnostics.record_issue("error", IssueSeverity::Error, "error message");

        let all_active_snapshot = diagnostics.snapshot();
        assert!(matches!(
            all_active_snapshot.health,
            HealthStatus::Error(message)
                if message == "error: error message; warning: warning message"
        ));
        diagnostics.resolve_issue("warning");

        diagnostics.reset_lock_acquisitions();
        let snapshot = diagnostics.snapshot();

        assert_eq!(diagnostics.lock_acquisition_count(), 1);
        assert_eq!(
            snapshot
                .issues
                .iter()
                .map(|issue| issue.issue_code.as_str())
                .collect::<Vec<_>>(),
            vec!["error", "warning"]
        );
        assert_eq!(
            snapshot
                .active_issues
                .iter()
                .map(|issue| issue.issue_code.as_str())
                .collect::<Vec<_>>(),
            vec!["error"]
        );
        assert!(matches!(snapshot.health, HealthStatus::Error(message) if
            message == "error: error message"));
    }

    #[test]
    fn diagnostic_history_is_bounded_and_reports_issue_overflow() {
        let diagnostics = Diagnostics::new_instance("@test/module", "instance");
        for index in 0..100_000 {
            diagnostics.record_issue(
                format!("issue-{index:06}"),
                IssueSeverity::Warning,
                "diagnostic message",
            );
        }

        let snapshot = diagnostics.snapshot();
        assert_eq!(snapshot.issues.len(), MAX_ISSUES_PER_INSTANCE);
        assert!(
            snapshot
                .issues
                .iter()
                .any(|issue| issue.issue_code == DIAGNOSTIC_OVERFLOW_ISSUE_CODE)
        );
        assert!(
            snapshot
                .issues
                .iter()
                .all(|issue| issue.issue_code.len() <= MAX_ISSUE_CODE_BYTES)
        );
        assert!(
            snapshot
                .issues
                .iter()
                .all(|issue| issue.message.len() <= MAX_ISSUE_MESSAGE_BYTES)
        );
        assert!(snapshot.health.to_string().len() <= MAX_HEALTH_SUMMARY_BYTES);
    }

    #[test]
    fn an_error_dropped_for_capacity_keeps_health_at_error() {
        let diagnostics = Diagnostics::new_instance("@test/module", "instance");
        for index in 0..MAX_ISSUES_PER_INSTANCE * 2 {
            diagnostics.record_issue(
                format!("issue-{index:06}"),
                IssueSeverity::Warning,
                "diagnostic message",
            );
        }
        assert!(matches!(
            diagnostics.snapshot().health,
            HealthStatus::Degraded(_)
        ));
        assert_eq!(diagnostics.error_count(), 0);

        for _ in 0..2 {
            diagnostics.record_issue("late-error", IssueSeverity::Error, "broken");
        }
        let snapshot = diagnostics.snapshot();
        assert!(
            snapshot
                .issues
                .iter()
                .all(|issue| issue.issue_code != "late-error")
        );
        assert!(matches!(snapshot.health, HealthStatus::Error(_)));
        assert_eq!(diagnostics.error_count(), 1);

        assert!(diagnostics.resolve_issue(DIAGNOSTIC_OVERFLOW_ISSUE_CODE));
        diagnostics.record_issue("late-warning", IssueSeverity::Warning, "minor");
        assert!(matches!(
            diagnostics.snapshot().health,
            HealthStatus::Degraded(_)
        ));
    }

    #[test]
    fn oversized_issue_fields_are_truncated_and_reported() {
        let diagnostics = Diagnostics::new_instance("@test/module", "instance");
        let code = "é".repeat(MAX_ISSUE_CODE_BYTES);
        let message = "message ".repeat(MAX_ISSUE_MESSAGE_BYTES);
        let source_path = "path/".repeat(MAX_ISSUE_SOURCE_PATH_BYTES);

        diagnostics.record_issue_with_source(
            code,
            DiagnosticCategory::Runtime,
            IssueSeverity::Error,
            message,
            Some(source_path),
            None,
        );

        let snapshot = diagnostics.snapshot();
        let issue = snapshot
            .issues
            .iter()
            .find(|issue| issue.issue_code != DIAGNOSTIC_OVERFLOW_ISSUE_CODE)
            .expect("the bounded issue should remain visible");
        assert!(issue.issue_code.len() <= MAX_ISSUE_CODE_BYTES);
        assert_eq!(issue.message.len(), MAX_ISSUE_MESSAGE_BYTES);
        assert_eq!(
            issue.source_path.as_ref().map(String::len),
            Some(MAX_ISSUE_SOURCE_PATH_BYTES)
        );
        assert!(
            snapshot
                .issues
                .iter()
                .any(|issue| issue.issue_code == DIAGNOSTIC_OVERFLOW_ISSUE_CODE)
        );
    }

    #[test]
    fn long_issue_codes_stay_distinct_and_resolvable() {
        let diagnostics = Diagnostics::new_instance("@test/module", "instance");
        let shared = "ž".repeat(MAX_ISSUE_CODE_BYTES);
        let first = format!("{shared}:first");
        let second = format!("{shared}:second");

        diagnostics.record_issue(first.clone(), IssueSeverity::Error, "one");
        diagnostics.record_issue(second.clone(), IssueSeverity::Warning, "two");
        let active = |diagnostics: &Diagnostics| {
            diagnostics
                .snapshot()
                .issues
                .into_iter()
                .filter(|issue| issue.active && issue.issue_code != DIAGNOSTIC_OVERFLOW_ISSUE_CODE)
                .map(|issue| issue.message)
                .collect::<Vec<_>>()
        };
        let mut messages = active(&diagnostics);
        messages.sort();
        assert_eq!(messages, vec!["one", "two"]);

        assert!(diagnostics.resolve_issue(&first));
        assert_eq!(active(&diagnostics), vec!["two"]);
        assert!(diagnostics.resolve_issue(&second));
        assert!(active(&diagnostics).is_empty());
    }

    // cargo test -p mesh-core-diagnostics --release -- diagnostics_snapshot_release_benchmark --ignored --nocapture
    #[test]
    #[ignore = "release-only diagnostics snapshot lock/allocation benchmark"]
    fn diagnostics_snapshot_release_benchmark() {
        for &issue_count in &[0, 10, 100] {
            let (collector, diagnostics) = benchmark_collector(issue_count);
            let legacy = measure_snapshot(&diagnostics, || legacy_collector_snapshot(&diagnostics));
            let optimized = measure_snapshot(&diagnostics, || collector.snapshot());
            let legacy_payload = snapshot_payload(&legacy.snapshot);
            let optimized_payload = snapshot_payload(&optimized.snapshot);

            assert_eq!(legacy_payload, optimized_payload);
            assert_eq!(legacy.lock_acquisitions, diagnostics.len() as u64 * 3 * 100);
            assert_eq!(optimized.lock_acquisitions, diagnostics.len() as u64 * 100);
            eprintln!(
                "diagnostics snapshot: modules=128 instances_per_module=4 issues={issue_count} legacy_ns={}/{}, optimized_ns={}/{} speedup={:.2}x locks={}/{} allocations={}/{} allocated_bytes={}/{} payload_bytes={}",
                legacy.median_ns,
                legacy.p95_ns,
                optimized.median_ns,
                optimized.p95_ns,
                legacy.median_ns as f64 / optimized.median_ns.max(1) as f64,
                legacy.lock_acquisitions,
                optimized.lock_acquisitions,
                legacy.allocation_count,
                optimized.allocation_count,
                legacy.allocated_bytes,
                optimized.allocated_bytes,
                serde_json::to_vec(&optimized_payload)
                    .expect("diagnostics payload should serialize")
                    .len(),
            );
        }
    }

    struct SnapshotBenchmarkResult {
        snapshot: Vec<DiagnosticModuleSnapshot>,
        median_ns: u128,
        p95_ns: u128,
        lock_acquisitions: u64,
        allocation_count: u64,
        allocated_bytes: u64,
    }

    fn benchmark_collector(issue_count: usize) -> (DiagnosticsCollector, Vec<Diagnostics>) {
        let mut collector = DiagnosticsCollector::new();
        let mut diagnostics = Vec::with_capacity(128 * 4);
        for module_index in 0..128 {
            for instance_index in 0..4 {
                let module_id = format!("@bench/module-{module_index}");
                let instance_id = format!("instance-{instance_index}");
                let instance = collector.register_instance(&module_id, &instance_id);
                for issue_index in 0..issue_count {
                    instance.record_issue(
                        format!("issue-{issue_index:03}"),
                        IssueSeverity::Warning,
                        format!("benchmark issue {issue_index}"),
                    );
                }
                diagnostics.push(instance);
            }
        }
        (collector, diagnostics)
    }

    fn measure_snapshot(
        diagnostics: &[Diagnostics],
        mut operation: impl FnMut() -> Vec<DiagnosticModuleSnapshot>,
    ) -> SnapshotBenchmarkResult {
        const ITERATIONS: usize = 100;

        for instance in diagnostics {
            instance.reset_lock_acquisitions();
        }
        test_alloc::reset();
        let allocation_before = test_alloc::snapshot();
        let mut samples = Vec::with_capacity(ITERATIONS);
        let mut last_snapshot = None;
        for _ in 0..ITERATIONS {
            let started = std::time::Instant::now();
            let snapshot = operation();
            samples.push(started.elapsed().as_nanos());
            std::hint::black_box(&snapshot);
            last_snapshot = Some(snapshot);
        }
        samples.sort_unstable();
        let allocation_after = test_alloc::snapshot();
        let snapshot = last_snapshot.expect("benchmark should produce a snapshot");
        SnapshotBenchmarkResult {
            snapshot,
            median_ns: samples[samples.len() / 2],
            p95_ns: samples[(samples.len() * 95) / 100],
            lock_acquisitions: diagnostics
                .iter()
                .map(Diagnostics::lock_acquisition_count)
                .sum(),
            allocation_count: allocation_after.0.saturating_sub(allocation_before.0),
            allocated_bytes: allocation_after.1.saturating_sub(allocation_before.1),
        }
    }

    fn legacy_collector_snapshot(diagnostics: &[Diagnostics]) -> Vec<DiagnosticModuleSnapshot> {
        let mut modules = BTreeMap::<String, Vec<DiagnosticInstanceSnapshot>>::new();
        for diagnostics in diagnostics {
            let health = {
                let state = diagnostics.lock_state();
                health_from_issues(state.issues.values().filter(|issue| issue.active))
            };
            let issues = diagnostics.issues();
            let active_issues = diagnostics
                .issues()
                .into_iter()
                .filter(|issue| issue.active)
                .collect();
            modules
                .entry(diagnostics.module_id().to_string())
                .or_default()
                .push(DiagnosticInstanceSnapshot {
                    instance_id: diagnostics.instance_id().to_string(),
                    health,
                    issues,
                    active_issues,
                });
        }

        modules
            .into_iter()
            .map(|(module_id, instances)| {
                let health = health_from_issues(
                    instances
                        .iter()
                        .flat_map(|instance| instance.active_issues.iter()),
                );
                DiagnosticModuleSnapshot {
                    module_id,
                    health,
                    instances,
                }
            })
            .collect()
    }

    fn snapshot_payload(snapshot: &[DiagnosticModuleSnapshot]) -> serde_json::Value {
        serde_json::json!({
            "modules": snapshot.iter().map(|module| {
                serde_json::json!({
                    "module_id": module.module_id,
                    "health": module.health.to_string(),
                    "instances": module.instances.iter().map(|instance| {
                        serde_json::json!({
                            "instance_id": instance.instance_id,
                            "health": instance.health.to_string(),
                            "issues": instance.issues.iter().map(issue_payload).collect::<Vec<_>>(),
                            "active_issues": instance.active_issues.iter().map(issue_payload).collect::<Vec<_>>(),
                        })
                    }).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>(),
        })
    }

    fn issue_payload(issue: &DiagnosticIssue) -> serde_json::Value {
        serde_json::json!({
            "module_id": issue.module_id,
            "instance_id": issue.instance_id,
            "issue_code": issue.issue_code,
            "category": issue.category.as_str(),
            "severity": format!("{:?}", issue.severity).to_lowercase(),
            "message": issue.message,
            "source_path": issue.source_path,
            "source_span": issue.source_span.map(|span| serde_json::json!({
                "start": span.start,
                "end": span.end,
            })),
            "first_seen": format!("{:?}", issue.first_seen),
            "last_seen": format!("{:?}", issue.last_seen),
            "count": issue.count,
            "active": issue.active,
        })
    }
}

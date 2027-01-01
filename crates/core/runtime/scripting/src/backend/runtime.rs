use super::BackendState;
use super::command::{
    BackendCommandOutcome, BackendCommandRegistry, BackendCommandRun, command_error_result,
    command_result_from_lua,
};
use super::event::BackendEventRegistry;
use super::exec::{
    EXEC_LOCALE_CAPABILITY, ExecInput, ExecLocale, ExecOptions, ExecService, ExecutableCapabilityPolicy, MAX_TIMEOUT_MS,
    exec_denied_to_lua, run_exec,
};
use super::exec_stream::{
    StreamEvent, StreamEventKind, StreamHandle, StreamState, StreamStatus,
    spawn_stream_with_launch_program,
};
use super::host_sources;
use super::logging::log_message;
use super::{BackendScriptError, IdleInhibition, MIN_POLL_INTERVAL_MS};
use crate::context::tasks::{Driven, drive};
use crate::operation::{release_side_effect, reserve_side_effect};
use crate::policy::RuntimePolicy;
use crate::session::RuntimeSession;
use crate::storage::{
    STORAGE_FLUSH_INTERVAL, STORAGE_RETRY_INTERVAL, ScopedStorage, StorageManager, StorageScope,
    create_lua_storage_table_with_write_guard_and_charge,
};
use crate::util::{default_runtime_storage_root, is_named_event_channel};
use mesh_core_capability::CapabilitySet;
use mesh_core_resources::blob::{BlobFormat, BlobMeta, BlobOwner, MAX_BLOB_BYTES};
use mesh_core_resources::frame::FrameOwner;
use mlua::{Function, Lua, LuaSerdeExt, Table, Value as LuaValue};
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Executes a backend module's Luau script.
///
/// Exposes these host APIs to scripts:
/// - `start(self)` — required backend entrypoint called once after script load
/// - `mesh.service.set_poll_interval(ms)` — set polling interval
/// - `mesh.exec("program", {"arg1", "arg2"})` — run a system command
/// - `mesh.exec_stream("program", {"arg1", "arg2"})` — return a typed
///   stream handle with stable identity and lifecycle status
/// - `on_stream_event(self, event)` — receive typed started/line/eof/failed/
///   exited/overflow records for stream handles
/// - `mesh.config()` — return the full module settings Lua table
/// - `mesh.service.emit(table)` — emit service state
/// - `mesh.blob.put(bytes, mime, meta?)` — register image bytes and return the
///   `mesh-blob:` handle state carries in their place
/// - `mesh.frame.publish(name, rgba, width, height)` — replace a live frame
///   and return the stable handle for the channel
/// - `mesh.service.emit_json(value?)` — parse JSON text or emit a Lua table directly
/// - `mesh.service.emit_unavailable()` — emit unavailable state
/// - `self.EventName:fire(payload)` — publish a declared provider event
/// - `mesh.service.payload()` — get the current command payload as a Lua table
/// - `mesh.service.has_capability(name)` — check whether the module was granted a capability
/// - `mesh.service.can_exec(program, args)` — check the canonical executable policy
/// - `mesh.service.has_consumers()` — whether anything consumes the interface now
/// - `mesh.diagnostics.healthy()` / `degraded(reason, details?)` / `unavailable(reason, details?)`
///   — report the provider's own health (spec 02 §5)
/// - `mesh.log(level, msg)` / `mesh.log.debug(msg)` / `mesh.log.info(msg)` / `mesh.log.warn(msg)` / `mesh.log.error(msg)`
pub struct BackendScriptContext {
    module_id: String,
    /// The entrypoint's `<module id>/<path inside the module>`, shown as the
    /// chunk name in errors; the module id when unknown.
    script_name: Option<String>,
    capabilities: HashSet<String>,
    pub(super) lua: Option<Lua>,
    script_environment: Option<Table>,
    cached_self_table: Option<Table>,
    runtime: Arc<Mutex<BackendRuntime>>,
    settings: tokio::sync::watch::Receiver<JsonValue>,
    builtin_globals: HashSet<String>,
    pub(super) storage: Arc<Mutex<ScopedStorage>>,
    storage_session: Option<super::BackendStorageSession>,
    /// Storage is not written again before this.
    next_storage_flush: Option<std::time::Instant>,
    exec: ExecService,
    exec_policy: ExecutableCapabilityPolicy,
    streams: Arc<StreamState>,
    policy: RuntimePolicy,
    foreground_budget: crate::policy::ResourceBudget,
    host_side_effects_enabled: Arc<AtomicBool>,
    refresh_notify: Arc<tokio::sync::Notify>,
    scheduled_refresh_at: Arc<Mutex<Option<tokio::time::Instant>>>,
    idle_inhibition: Option<Arc<IdleInhibition>>,
    has_consumers: Arc<AtomicBool>,
    #[cfg(test)]
    host_setup_failure: Option<String>,
    script_loaded: bool,
    stop_attempted: bool,
    command_registry: Option<BackendCommandRegistry>,
    event_registry: Option<BackendEventRegistry>,
    generation: u64,
    backend_identity: Arc<RwLock<mesh_core_runtime::BackendIdentity>>,
    session: RuntimeSession,
    tasks: crate::context::tasks::SharedTaskQueue,
    task_io: Arc<super::task_io::TaskIo>,
    suspended: HashMap<u64, SuspendedCallback>,
    suspended_publications: HashMap<u64, CallbackPublications>,
    blobs: Arc<BlobOwner>,
    frames: Arc<FrameOwner>,
}

#[derive(Default)]
struct CallbackPublications {
    state_bytes: usize,
    state: Option<BackendState>,
    events: Vec<BackendScriptEvent>,
}

/// A host callback that suspended on a host operation; its task id settles it.
enum SuspendedCallback {
    Start,
    Poll,
    Stream,
    Stop,
    Demand,
    Observation,
    Command { command: String, payload: JsonValue },
}

/// What one [`BackendScriptContext::run_due_tasks`] pass settled.
#[derive(Debug, Default)]
pub struct BackendTaskRun {
    /// The latest successfully completed task's state snapshot.
    pub state: Option<BackendState>,
    /// Failures of tasks the script spawned itself. A suspended callback's
    /// failure, including its state snapshot's, is in its own field.
    pub errors: Vec<BackendScriptError>,
    /// A suspended `start(self)` finished.
    pub start: Option<Result<(), BackendScriptError>>,
    /// Suspended `on_poll` calls that finished.
    pub polls: Vec<Result<(), BackendScriptError>>,
    pub streams: Vec<Result<(), BackendScriptError>>,
    /// Suspended `on_demand` calls that finished.
    pub demand: Vec<Result<(), BackendScriptError>>,
    /// Suspended `on_service_event` calls that finished.
    pub observations: Vec<Result<(), BackendScriptError>>,
    pub stop: Option<Result<(), BackendScriptError>>,
    /// Suspended commands that finished, by the task id
    /// [`BackendCommandRun::Suspended`] returned.
    pub commands: Vec<(u64, Result<BackendCommandOutcome, BackendScriptError>)>,
}

/// What happened on an interface a provider observes.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceObservation {
    /// The interface's published state changed.
    State {
        interface: Arc<str>,
        state: Arc<JsonValue>,
        /// This state is a starting point, not a change: it is the first the
        /// observer gets from this provider, or it follows a pause in which
        /// the provider was not watching its source.
        baseline: bool,
    },
    /// The interface fired a declared event.
    Event {
        interface: Arc<str>,
        name: String,
        payload: JsonValue,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackendScriptEvent {
    pub name: String,
    pub payload: JsonValue,
    pub generation: u64,
    pub identity: mesh_core_runtime::BackendIdentity,
}

/// Name under which a provider's own health report travels the interface
/// event queue, so it keeps its place between state publications and carries
/// the runtime's identity. The colon keeps it out of the contract event
/// namespace; the shell consumes it and never delivers it to components.
pub const HEALTH_REPORT_EVENT: &str = "mesh:health";

const MAX_HEALTH_TEXT_BYTES: usize = 512;
const MAX_HEALTH_FEATURES: usize = 16;
const MAX_HEALTH_FEATURE_BYTES: usize = 64;

/// Registry slot for the compiled `on_stream_line` batch adapter.
const STREAM_LINE_ADAPTER: &str = "mesh.backend.stream_line_adapter";

impl BackendScriptEvent {
    pub(crate) fn queued_output_bytes(&self) -> usize {
        serde_json::to_vec(&serde_json::json!({
            "name": &self.name,
            "payload": &self.payload,
        }))
        .map_or(0, |bytes| bytes.len())
    }
}

#[derive(Debug, Default)]
struct BackendRuntime {
    poll_interval_ms: u64,
    pending_emit: Option<BackendState>,
    pending_events: Vec<BackendScriptEvent>,
    /// The last health report handed to the bridge. A provider that repeats
    /// its report on every poll must not wake the shell each time.
    last_health_report: Option<JsonValue>,
    current_payload: JsonValue,
    storage_diagnostics: Vec<String>,
}

const BACKEND_STARTUP_HOST_ERROR: &str =
    "backend host side effects are unavailable before start(self)";

/// Read the `locale` option of `mesh.exec` / `mesh.exec_stream`. Absent, the
/// child runs in `C.UTF-8`; present, it needs `exec.locale`.
fn exec_locale_option(options: Option<&Table>, granted: bool) -> mlua::Result<ExecLocale> {
    let Some(value) = options
        .map(|options| options.get::<Option<String>>("locale"))
        .transpose()?
        .flatten()
    else {
        return Ok(ExecLocale::Neutral);
    };
    if !granted {
        return Err(mlua::Error::external(format!(
            "the exec locale option requires the {EXEC_LOCALE_CAPABILITY} capability"
        )));
    }
    ExecLocale::parse(&value).map_err(mlua::Error::external)
}

/// Read the options table of `mesh.exec`. The input's grant is checked with
/// the command line, since `exec.stdin` names both.
fn exec_options(options: Option<&Table>, locale_granted: bool) -> mlua::Result<ExecOptions> {
    let stdin = options
        .map(|options| options.get::<Option<mlua::String>>("stdin"))
        .transpose()?
        .flatten()
        .map(|input| ExecInput::new(&input.as_bytes()))
        .transpose()
        .map_err(mlua::Error::external)?;
    let timeout_ms = options
        .map(|options| options.get::<Option<u64>>("timeout_ms"))
        .transpose()?
        .flatten();
    if timeout_ms.is_some_and(|ms| !(1..=MAX_TIMEOUT_MS).contains(&ms)) {
        return Err(mlua::Error::runtime(format!(
            "exec timeout_ms must be between 1 and {MAX_TIMEOUT_MS}"
        )));
    }
    Ok(ExecOptions {
        locale: exec_locale_option(options, locale_granted)?,
        stdin,
        timeout: timeout_ms.map(std::time::Duration::from_millis),
    })
}

/// The `fs.*` path grants of one access kind, with the home directory that
/// resolves their `~/` patterns.
#[derive(Clone)]
struct PathGrants {
    patterns: Arc<[mesh_core_capability::PathPattern]>,
    home: Option<String>,
}

impl PathGrants {
    fn permits(&self, path: &str) -> bool {
        self.patterns
            .iter()
            .any(|pattern| pattern.matches(path, self.home.as_deref()))
    }
}

fn expand_home_path(path: &str, api_name: &str) -> mlua::Result<String> {
    let expanded = if path == "~" {
        std::env::var("HOME")
            .ok()
            .filter(|home| home.starts_with('/'))
            .ok_or_else(|| mlua::Error::external(format!("{api_name}: HOME is not set")))?
    } else if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var("HOME")
            .ok()
            .filter(|home| home.starts_with('/'))
            .ok_or_else(|| mlua::Error::external(format!("{api_name}: HOME is not set")))?;
        format!("{}/{rest}", home.trim_end_matches('/'))
    } else {
        path.to_string()
    };
    if !Path::new(&expanded).is_absolute() {
        return Err(mlua::Error::external(format!(
            "{api_name} requires an absolute path"
        )));
    }
    Ok(expanded)
}

fn path_grants<'a>(
    capabilities: impl IntoIterator<Item = &'a String>,
    access: mesh_core_capability::FsAccess,
) -> PathGrants {
    PathGrants {
        patterns: capabilities
            .into_iter()
            .filter_map(|id| mesh_core_capability::parse_fs_capability(id))
            .filter(|(granted, _)| *granted == access)
            .map(|(_, pattern)| pattern)
            .collect(),
        home: std::env::var("HOME").ok().filter(|home| home.starts_with('/')),
    }
}

/// Collector pacing for provider VMs, as Luau's heap goal and step multiplier
/// in percent. A provider's live heap is tens of kilobytes while each poll or
/// stream batch allocates a comparable amount of short-lived data. Luau never
/// returns a 16 KiB size-class page that still holds one object, so garbage
/// left to double the heap (the default goal of 200) pins pages for the
/// provider's lifetime. Starting a cycle at 125% and finishing it at four
/// times the allocation rate held 13 shipped providers to about 70 KiB of
/// growth each over 40 polls, against about 250 KiB at the defaults.
const BACKEND_GC_GOAL: std::ffi::c_int = 125;
const BACKEND_GC_STEP_MULTIPLIER: std::ffi::c_int = 400;

fn require_started(host_side_effects_enabled: &AtomicBool) -> mlua::Result<()> {
    if host_side_effects_enabled.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(mlua::Error::runtime(BACKEND_STARTUP_HOST_ERROR))
    }
}

impl BackendScriptContext {
    #[cfg(test)]
    pub fn new(module_id: impl Into<String>) -> Self {
        Self::new_with_settings_and_capabilities(
            module_id,
            serde_json::json!({}),
            CapabilitySet::default(),
        )
    }

    #[cfg(test)]
    pub fn new_with_settings(module_id: impl Into<String>, settings: JsonValue) -> Self {
        Self::new_with_settings_and_capabilities(module_id, settings, CapabilitySet::default())
    }

    #[cfg(test)]
    pub fn new_with_capabilities(
        module_id: impl Into<String>,
        capabilities: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::new_with_settings_and_capabilities(
            module_id,
            serde_json::json!({}),
            CapabilitySet::from_ids(capabilities),
        )
    }

    pub fn new_with_settings_and_capabilities(
        module_id: impl Into<String>,
        settings: JsonValue,
        capabilities: CapabilitySet,
    ) -> Self {
        Self::new_with_live_settings_and_capabilities(
            module_id,
            tokio::sync::watch::channel(settings).1,
            capabilities,
        )
    }

    /// Reads the latest committed settings on every call to `mesh.config()`.
    pub fn new_with_live_settings_and_capabilities(
        module_id: impl Into<String>,
        settings: tokio::sync::watch::Receiver<JsonValue>,
        capabilities: CapabilitySet,
    ) -> Self {
        Self::new_with_storage_session(module_id, settings, capabilities, None)
    }

    /// Prepare a managed generation using the previous provider's in-memory
    /// document when a replacement is already running.
    pub fn new_with_storage_session(
        module_id: impl Into<String>,
        settings: tokio::sync::watch::Receiver<JsonValue>,
        capabilities: CapabilitySet,
        session: Option<super::BackendStorageSession>,
    ) -> Self {
        Self::new_with_settings_capabilities_and_storage_root(
            module_id,
            settings,
            capabilities,
            default_runtime_storage_root(),
            session,
        )
    }

    /// A context with default settings and no capabilities whose storage lives
    /// under `storage_root` instead of the user's state directory.
    pub fn new_with_storage_root(
        module_id: impl Into<String>,
        storage_root: impl Into<PathBuf>,
    ) -> Self {
        Self::new_with_settings_capabilities_and_storage_root(
            module_id,
            tokio::sync::watch::channel(serde_json::json!({})).1,
            CapabilitySet::default(),
            storage_root,
            None,
        )
    }

    #[cfg(test)]
    pub fn fail_host_setup_for_test(&mut self, message: impl Into<String>) {
        self.host_setup_failure = Some(message.into());
    }

    fn new_with_settings_capabilities_and_storage_root(
        module_id: impl Into<String>,
        settings: tokio::sync::watch::Receiver<JsonValue>,
        capabilities: CapabilitySet,
        storage_root: impl Into<PathBuf>,
        mut storage_session: Option<super::BackendStorageSession>,
    ) -> Self {
        let module_id = module_id.into();
        let capability_ids = capabilities
            .granted()
            .iter()
            .map(|capability| capability.id().to_string())
            .collect::<HashSet<_>>();
        let exec_policy = ExecutableCapabilityPolicy::new(&capability_ids);
        let foreground_config = mesh_core_runtime::SandboxConfig::default();
        let foreground_budget = crate::policy::ResourceBudget::new(foreground_config.clone());
        let mut worker_config = foreground_config;
        worker_config.instruction_budget = worker_config.instruction_budget.saturating_mul(20);
        if worker_config.frame_budget_us > 0 {
            worker_config.frame_budget_us = worker_config.frame_budget_us.max(500_000);
        }
        let policy = RuntimePolicy::new(worker_config);
        let session = RuntimeSession::from_policy(module_id.clone(), capabilities, policy.clone());
        let storage = match &mut storage_session {
            Some(generation) => generation.open(&module_id),
            None => {
                let storage = StorageManager::new_with_limit(storage_root.into(), policy.storage_budget())
                    .open(StorageScope::backend(&module_id, &module_id, &module_id));
                Arc::new(Mutex::new(storage))
            }
        };
        let storage_diagnostics = storage
            .lock()
            .unwrap()
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.reason.clone())
            .collect();
        let runtime = Arc::new(Mutex::new(BackendRuntime {
            poll_interval_ms: 1000,
            pending_emit: None,
            pending_events: Vec::new(),
            last_health_report: None,
            current_payload: JsonValue::Null,
            storage_diagnostics,
        }));

        Self {
            module_id,
            capabilities: capability_ids,
            lua: None,
            script_environment: None,
            cached_self_table: None,
            runtime,
            settings,
            builtin_globals: HashSet::new(),
            storage,
            storage_session,
            next_storage_flush: None,
            exec: ExecService::new(policy.budget()),
            exec_policy,
            streams: StreamState::new_with_budget(policy.budget()),
            policy,
            foreground_budget,
            host_side_effects_enabled: Arc::new(AtomicBool::new(false)),
            refresh_notify: Arc::new(tokio::sync::Notify::new()),
            scheduled_refresh_at: Arc::new(Mutex::new(None)),
            idle_inhibition: None,
            has_consumers: Arc::new(AtomicBool::new(true)),
            #[cfg(test)]
            host_setup_failure: None,
            script_loaded: false,
            script_name: None,
            stop_attempted: false,
            command_registry: None,
            event_registry: None,
            generation: 0,
            backend_identity: Arc::new(RwLock::new(mesh_core_runtime::BackendIdentity::default())),
            session,
            tasks: Arc::default(),
            task_io: Arc::default(),
            suspended: HashMap::new(),
            suspended_publications: HashMap::new(),
            blobs: Arc::new(BlobOwner::new()),
            frames: Arc::default(),
        }
    }

    /// Install a compositor-backed request before loading a provider.
    /// A provider without the grant never receives the request.
    pub fn set_idle_inhibition(&mut self, request: Arc<IdleInhibition>) {
        if self.capabilities.contains("wayland.inhibit_idle") {
            self.idle_inhibition = Some(request);
        }
    }

    /// Install the interface-owned command registry before loading provider
    /// code. The registry is immutable for the lifetime of this runtime
    /// generation.
    pub fn set_command_registry(&mut self, registry: BackendCommandRegistry) {
        self.command_registry = Some(registry);
    }

    pub fn command_registry(&self) -> Option<&BackendCommandRegistry> {
        self.command_registry.as_ref()
    }

    /// Install the provider-owned event registry before the Lua host is
    /// initialized. It is immutable for the lifetime of this runtime
    /// generation and is consulted by provider-owned `self.Event:fire` handles.
    pub fn set_event_registry(&mut self, registry: BackendEventRegistry) {
        self.event_registry = Some(registry);
    }

    pub fn event_registry(&self) -> Option<&BackendEventRegistry> {
        self.event_registry.as_ref()
    }

    /// Name the script chunk after its file, `<module id>/<path inside the
    /// module>`, so errors read `@mesh/x/main.luau:12: …`.
    pub fn set_script_name(&mut self, name: impl Into<String>) {
        self.script_name = Some(name.into());
    }

    pub fn set_generation(&mut self, generation: u64) {
        self.generation = generation;
        self.session.set_generation(generation);
    }

    /// Set the activation/provider identity used by provider-owned event
    /// channels. The handle is shared with the backend task bridge so a
    /// retained provider can move into a new activation without being
    /// restarted, while already-queued events retain their original tag.
    pub fn set_backend_identity_handle(
        &mut self,
        identity: Arc<RwLock<mesh_core_runtime::BackendIdentity>>,
    ) {
        self.backend_identity = identity;
    }

    pub fn backend_identity(&self) -> mesh_core_runtime::BackendIdentity {
        *self
            .backend_identity
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn backend_identity_handle(&self) -> Arc<RwLock<mesh_core_runtime::BackendIdentity>> {
        Arc::clone(&self.backend_identity)
    }

    #[cfg(test)]
    pub fn session(&self) -> &RuntimeSession {
        &self.session
    }

    pub(super) fn ensure_lua(&mut self) -> Result<&Lua, BackendScriptError> {
        if let Some(ref lua) = self.lua {
            return Ok(lua);
        }
        let lua =
            self.session
                .initialize_realm()
                .map_err(|error| BackendScriptError::HostSetup {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })?;
        lua.gc_inc(BACKEND_GC_GOAL, BACKEND_GC_STEP_MULTIPLIER, 0);
        self.lua = Some(lua);
        #[cfg(test)]
        if let Some(message) = self.host_setup_failure.take() {
            self.lua = None;
            return Err(BackendScriptError::HostSetup {
                module_id: self.module_id.clone(),
                message,
            });
        }
        let globals =
            self.lua
                .as_ref()
                .map(Lua::globals)
                .ok_or_else(|| BackendScriptError::HostSetup {
                    module_id: self.module_id.clone(),
                    message: "Lua runtime disappeared during initialization".to_string(),
                })?;
        if let Err(error) = self.install_host_api(&globals) {
            self.lua = None;
            self.cached_self_table = None;
            return Err(BackendScriptError::HostSetup {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            });
        }
        self.builtin_globals = globals
            .pairs::<String, LuaValue>()
            .filter_map(|result| result.ok().map(|(key, _)| key))
            .collect();
        self.lua
            .as_ref()
            .ok_or_else(|| BackendScriptError::HostSetup {
                module_id: self.module_id.clone(),
                message: "Lua runtime disappeared after host installation".to_string(),
            })
    }

    fn lua_ref(&self) -> mlua::Result<&Lua> {
        self.lua
            .as_ref()
            .ok_or_else(|| mlua::Error::runtime("backend Lua runtime is not initialized"))
    }

    fn backend_lua(&self) -> Result<&Lua, BackendScriptError> {
        self.lua_ref()
            .map_err(|error| BackendScriptError::HostSetup {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })
    }

    fn begin_foreground_callback(&self) -> crate::policy::ExecutionGuard {
        match &self.lua {
            Some(lua) => self
                .foreground_budget
                .begin_context_callback(&self.policy.budget(), lua),
            None => self.policy.begin_callback(),
        }
    }

    pub fn refresh_notify(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.refresh_notify)
    }

    pub fn scheduled_refresh_deadline(&self) -> Option<tokio::time::Instant> {
        *self.scheduled_refresh_at.lock().unwrap()
    }

    pub fn take_scheduled_refresh(&self) -> bool {
        self.scheduled_refresh_at.lock().unwrap().take().is_some()
    }

    pub fn poll_interval_ms(&self) -> u64 {
        self.runtime.lock().unwrap().poll_interval_ms
    }

    /// Load and execute a backend Luau script in the startup staging phase.
    ///
    /// Top-level declarations are installed normally, but every mutating host
    /// handle checks the startup phase and rejects calls until `start(self)` is
    /// entered. This keeps source-load failures from spawning processes,
    /// publishing events, changing polling, or mutating durable storage.
    pub fn load_script(&mut self, source: &str) -> Result<(), BackendScriptError> {
        self.clear_tasks();
        self.host_side_effects_enabled
            .store(false, Ordering::Release);
        let _budget = self.begin_foreground_callback();
        let chunk_name = match &self.script_name {
            Some(name) => format!("@{name}"),
            None => self.module_id.clone(),
        };
        self.ensure_lua()?
            .load(source)
            .set_name(chunk_name)
            .exec()
            .map_err(|err| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: err.to_string(),
            })?;
        self.bind_script_environment_to_host_table()
            .map_err(|err| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: err.to_string(),
            })?;
        self.script_environment = self
            .ensure_lua()?
            .globals()
            .get::<Function>("start")
            .ok()
            .and_then(|function| function.environment());
        self.script_loaded = true;
        self.session
            .mark_loaded()
            .map_err(|error| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })?;
        tracing::debug!("loaded backend script for {}", self.module_id);
        Ok(())
    }

    /// Call the backend script's `start(self)` startup entrypoint once after load.
    pub fn call_init(&mut self) -> Result<Option<BackendState>, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        self.session
            .begin_start()
            .map_err(|error| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })?;
        self.reset_for_call(JsonValue::Null);
        let globals = self.script_environment()?;
        let entrypoint = globals.get::<Function>("start").map_err(|_| {
            BackendScriptError::MissingEntrypoint {
                module_id: self.module_id.clone(),
                name: "start".to_string(),
            }
        })?;
        let current_self =
            self.current_self_table()
                .map_err(|err| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: err.to_string(),
                })?;
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        match self.invoke_callback(entrypoint, current_self) {
            Ok(Driven::Finished(_)) => {
                self.session
                    .mark_running()
                    .map_err(|error| BackendScriptError::Runtime {
                        module_id: self.module_id.clone(),
                        message: error.to_string(),
                    })?;
                let state = self.take_service_state_snapshot();
                self.collect_startup_garbage();
                state
            }
            Ok(Driven::Suspended(task)) => {
                self.suspended.insert(task, SuspendedCallback::Start);
                Ok(None)
            }
            Err(error) => {
                let _ = self.session.mark_failed();
                self.reset_for_call(JsonValue::Null);
                Err(BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })
            }
        }
    }

    /// Loading the chunk and running `start(self)` leave temporaries behind,
    /// and a running provider may not allocate enough to begin a collection
    /// cycle for minutes.
    fn collect_startup_garbage(&self) {
        if let Some(lua) = &self.lua
            && let Err(error) = lua.gc_collect()
        {
            tracing::debug!(
                "{} could not collect startup garbage: {error}",
                self.module_id
            );
        }
    }

    /// Synchronous lifecycle helper for tests that do not drive Tokio.
    #[cfg(test)]
    pub fn call_stop(&mut self) -> Result<(), BackendScriptError> {
        if self.stop_attempted {
            return Ok(());
        }
        self.stop_attempted = true;
        self.idle_inhibition = None;
        self.task_io.close();
        self.clear_tasks();
        self.session
            .begin_stop()
            .map_err(|error| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })?;
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        let _budget = self.begin_foreground_callback();
        let result = if !self.script_loaded {
            Ok(())
        } else {
            (|| {
                self.reset_for_call(JsonValue::Null);
                let globals = self.script_environment()?;
                let stop = match globals.get::<Function>("stop") {
                    Ok(stop) => stop,
                    Err(_) => return Ok(()),
                };
                let current_self =
                    self.current_self_table()
                        .map_err(|err| BackendScriptError::Runtime {
                            module_id: self.module_id.clone(),
                            message: err.to_string(),
                        })?;
                stop.call::<()>(current_self)
                    .map_err(|err| BackendScriptError::Runtime {
                        module_id: self.module_id.clone(),
                        message: err.to_string(),
                    })
            })()
        };
        self.clear_tasks();
        self.flush_storage();
        self.session
            .finish_stop()
            .map_err(|error| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })?;
        result
    }

    /// Run the optional stop hook as a coroutine, cancelling earlier tasks and
    /// bounding teardown to two seconds. Host I/O remains available to the hook.
    pub async fn call_stop_async(&mut self) -> Result<(), BackendScriptError> {
        if self.stop_attempted {
            return Ok(());
        }
        self.stop_attempted = true;
        self.idle_inhibition = None;
        self.clear_tasks();
        self.finish_storage_handoff().await;
        let result = self.stop_coroutine().await;
        self.task_io.close();
        self.clear_tasks();
        self.flush_storage();
        let _ = self.session.finish_stop();
        result
    }

    async fn stop_coroutine(&mut self) -> Result<(), BackendScriptError> {
        let module_id = self.module_id.clone();
        let runtime_error = |message: String| BackendScriptError::Runtime {
            module_id: module_id.clone(),
            message,
        };
        self.session
            .begin_stop()
            .map_err(|error| runtime_error(error.to_string()))?;
        if !self.script_loaded {
            return Ok(());
        }
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let globals = self.script_environment()?;
        let Ok(handler) = globals.get::<Function>("stop") else {
            return Ok(());
        };
        let current_self = self
            .current_self_table()
            .map_err(|error| runtime_error(error.to_string()))?;
        let result = {
            let _budget = self.begin_foreground_callback();
            self.invoke_callback(handler, current_self)
        };
        match result.map_err(|error| runtime_error(error.to_string()))? {
            Driven::Finished(_) => return Ok(()),
            Driven::Suspended(task) => {
                self.suspended.insert(task, SuspendedCallback::Stop);
            }
        }
        let limit = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let wakeup = self.task_wakeup();
        loop {
            let deadline = self
                .next_task_deadline()
                .map(tokio::time::Instant::from_std)
                .unwrap_or(limit)
                .min(limit);
            tokio::select! {
                _ = wakeup.notified() => {},
                _ = tokio::time::sleep_until(deadline) => {},
            }
            if tokio::time::Instant::now() >= limit {
                return Err(BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: "stop hook exceeded two-second shutdown deadline".into(),
                });
            }
            let run = self.run_due_tasks(std::time::Instant::now());
            if let Some(result) = run.stop {
                return result;
            }
            if let Some(error) = run.errors.into_iter().next() {
                return Err(error);
            }
        }
    }

    /// Await termination and child reaping for every stream owned by this
    /// backend generation. This is the normal shutdown path; `Drop` keeps a
    /// synchronous abort fallback for cancellation and panic paths.
    pub async fn shutdown_streams(&self) {
        self.streams.shutdown().await;
    }

    /// Cancel and reap synchronous `mesh.exec` workers before the async
    /// stream supervisor is torn down.
    pub fn shutdown_exec(&self) {
        self.exec.shutdown();
    }

    pub fn task_wakeup(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.task_io.wakeup)
    }

    /// Earliest wakeup for tasks owned by this backend generation.
    pub fn next_task_deadline(&self) -> Option<std::time::Instant> {
        self.tasks.lock().unwrap().next_deadline()
    }

    pub fn pending_task_count(&self) -> usize {
        self.tasks.lock().unwrap().len()
    }

    /// Whether `start(self)` suspended and has not finished. The provider is
    /// not ready until it does.
    pub fn start_pending(&self) -> bool {
        self.suspended
            .values()
            .any(|callback| matches!(callback, SuspendedCallback::Start))
    }

    /// Whether an `on_poll` call suspended and has not finished; the next
    /// poll waits for it so polls never overlap.
    pub fn poll_in_flight(&self) -> bool {
        self.suspended
            .values()
            .any(|callback| matches!(callback, SuspendedCallback::Poll))
    }

    /// Drop a suspended callback or task. Returns whether it was pending.
    pub fn cancel_task(&mut self, task: u64) -> bool {
        let removed = self.suspended.remove(&task).is_some();
        if let Some(publications) = self.suspended_publications.remove(&task) {
            self.discard_publications(publications);
        }
        self.tasks.lock().unwrap().cancel(task) || removed
    }

    fn clear_tasks(&mut self) {
        self.tasks.lock().unwrap().clear();
        self.suspended.clear();
        for (_, publications) in std::mem::take(&mut self.suspended_publications) {
            self.discard_publications(publications);
        }
    }

    fn discard_cancelled_publications(&mut self) {
        let tasks = self.tasks.lock().unwrap();
        let cancelled: Vec<_> = self
            .suspended_publications
            .keys()
            .copied()
            .filter(|id| !tasks.contains(*id))
            .collect();
        drop(tasks);
        for id in cancelled {
            if let Some(publications) = self.suspended_publications.remove(&id) {
                self.discard_publications(publications);
            }
        }
    }

    fn take_publications(&self) -> CallbackPublications {
        let mut runtime = self.runtime.lock().unwrap();
        CallbackPublications {
            state_bytes: 0,
            state: runtime.pending_emit.take(),
            events: std::mem::take(&mut runtime.pending_events),
        }
    }

    fn restore_publications(&self, publications: CallbackPublications) {
        self.policy
            .budget()
            .release_queued_output(publications.state_bytes);
        let mut runtime = self.runtime.lock().unwrap();
        runtime.pending_emit = publications.state;
        runtime.pending_events = publications.events;
    }

    fn discard_publications(&self, publications: CallbackPublications) {
        self.policy
            .budget()
            .release_queued_output(publications.state_bytes);
        let count = publications.events.len();
        let bytes = publications
            .events
            .iter()
            .map(BackendScriptEvent::queued_output_bytes)
            .sum();
        self.policy.budget().release_event(count);
        release_side_effect(&self.policy.budget(), count, bytes);
    }

    fn suspend_publications(&mut self, task: u64) -> mlua::Result<()> {
        let mut publications = self.take_publications();
        let bytes = publications
            .state
            .as_ref()
            .map_or(0, |state| mesh_core_runtime::json_encoded_len(state));
        if let Err(error) = self.policy.budget().reserve_queued_output(bytes) {
            self.discard_publications(publications);
            self.tasks.lock().unwrap().cancel(task);
            return Err(mlua::Error::external(error.to_string()));
        }
        publications.state_bytes = bytes;
        self.suspended_publications.insert(task, publications);
        Ok(())
    }

    /// Run a lifecycle, poll or command handler as a coroutine, so host
    /// operations inside it suspend instead of blocking the backend thread.
    fn invoke_callback(
        &mut self,
        handler: Function,
        args: impl mlua::IntoLuaMulti,
    ) -> mlua::Result<Driven> {
        let lua = self.lua_ref()?;
        let args = args.into_lua_multi(lua)?;
        let thread = lua.create_thread(handler)?;
        let result = drive(lua, &self.tasks, thread, args, None)?;
        if let Driven::Suspended(task) = result {
            self.suspend_publications(task)?;
        }
        Ok(result)
    }

    /// Resume due tasks under individual callback budgets. A failed task is
    /// dropped while independent tasks continue; output remains generation-scoped.
    /// Suspended callbacks that finish are reported by kind; a command resumes
    /// with its own payload.
    pub fn run_due_tasks(&mut self, now: std::time::Instant) -> BackendTaskRun {
        use crate::context::tasks::TaskBody;
        let mut run = BackendTaskRun::default();
        self.discard_cancelled_publications();
        for id in self.task_io.drain_completed() {
            self.tasks.lock().unwrap().wake_at(id, now);
        }
        let lua = match self.backend_lua() {
            Ok(lua) => lua.clone(),
            Err(error) => {
                run.errors.push(error);
                return run;
            }
        };
        let due = self.tasks.lock().unwrap().due(now);
        for key @ (_, id) in due {
            let Some(body) = self.tasks.lock().unwrap().take_due(key) else {
                continue;
            };
            let _budget = if self.suspended.contains_key(&id) {
                self.begin_foreground_callback()
            } else {
                self.policy.begin_callback()
            };
            let mut ready = self.take_publications();
            if let Some(publications) = self.suspended_publications.remove(&id) {
                self.restore_publications(publications);
            }
            let payload = match self.suspended.get(&id) {
                Some(SuspendedCallback::Command { payload, .. }) => payload.clone(),
                _ => JsonValue::Null,
            };
            self.runtime.lock().unwrap().current_payload = payload;
            let result = {
                let thread = match body {
                    TaskBody::Call(key) => lua
                        .registry_value::<Function>(&key)
                        .and_then(|callback| lua.create_thread(callback)),
                    TaskBody::Resume(key) => lua.registry_value::<mlua::Thread>(&key),
                    TaskBody::Every(_) => Err(mlua::Error::external(
                        "task.every is not available to backend providers",
                    )),
                };
                thread.and_then(|thread| {
                    drive(&lua, &self.tasks, thread, mlua::MultiValue::new(), Some(id))
                })
            };
            let finished = match result {
                Ok(Driven::Suspended(_)) => match self.suspend_publications(id) {
                    Ok(()) => {
                        self.restore_publications(ready);
                        continue;
                    }
                    Err(error) => Err(error.to_string()),
                },
                Ok(Driven::Finished(values)) => {
                    Ok(values.into_iter().next().unwrap_or(LuaValue::Nil))
                }
                Err(error) => Err(error.to_string()),
            };
            let callback = self.suspended.remove(&id);
            let stopping = matches!(callback, Some(SuspendedCallback::Stop));
            let script_error = finished.as_ref().err().cloned();
            let mut settled = match (&callback, finished) {
                (Some(SuspendedCallback::Command { command, .. }), Ok(returned)) => {
                    self.command_result(command, returned)
                }
                (_, Ok(_)) => Ok(JsonValue::Null),
                (_, Err(message)) => Err(BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message,
                }),
            };
            // A snapshot that fails is this callback's failure, as it is for a
            // callback that never suspended.
            if settled.is_ok() && !stopping {
                match self.take_service_state_snapshot() {
                    Ok(Some(state)) => run.state = Some(state),
                    Ok(None) => {}
                    Err(error) => settled = Err(error),
                }
            }
            if settled.is_err() || stopping {
                self.reset_for_call(JsonValue::Null);
            }
            match callback {
                None => run.errors.extend(settled.err()),
                Some(SuspendedCallback::Start) => {
                    run.start = Some(if script_error.is_some() {
                        let _ = self.session.mark_failed();
                        settled.map(|_| ())
                    } else {
                        self.session
                            .mark_running()
                            .map_err(|error| BackendScriptError::Runtime {
                                module_id: self.module_id.clone(),
                                message: error.to_string(),
                            })
                            .and(settled.map(|_| ()))
                    });
                }
                Some(SuspendedCallback::Stop) => run.stop = Some(settled.map(|_| ())),
                Some(SuspendedCallback::Stream) => run.streams.push(settled.map(|_| ())),
                Some(SuspendedCallback::Poll) => run.polls.push(settled.map(|_| ())),
                Some(SuspendedCallback::Demand) => run.demand.push(settled.map(|_| ())),
                Some(SuspendedCallback::Observation) => {
                    run.observations.push(settled.map(|_| ()));
                }
                Some(SuspendedCallback::Command { .. }) => {
                    let outcome = match script_error {
                        Some(message) => Ok(BackendCommandOutcome {
                            state: None,
                            result: command_error_result(message.clone()),
                            error: Some(message),
                        }),
                        None => settled.map(|result| BackendCommandOutcome {
                            state: None,
                            result,
                            error: None,
                        }),
                    };
                    run.commands.push((id, outcome));
                }
            }
            let completed = self.take_publications();
            ready.events.extend(completed.events);
            ready.state = completed.state.or(ready.state);
            self.restore_publications(ready);
        }
        self.discard_cancelled_publications();
        self.runtime.lock().unwrap().current_payload = JsonValue::Null;
        if matches!(run.start, Some(Ok(()))) {
            self.collect_startup_garbage();
        }
        run
    }

    /// Shared subprocess-stream state. The backend service loop awaits on
    /// `stream_state().wait_for_event()` to react to lines from
    /// `mesh.exec_stream` subprocesses.
    pub fn stream_state(&self) -> Arc<StreamState> {
        Arc::clone(&self.streams)
    }

    /// Dispatch one wakeup's worth of subprocess lines to the script.
    ///
    /// `on_stream_batch(self, program, lines)` receives the full ordered batch;
    /// scripts that only need a "something changed" signal can ignore `lines`.
    /// Otherwise `on_stream_line(self, program, line)` runs once per line.
    /// Returns the state snapshot taken after the whole batch.
    pub fn run_stream_batch(
        &mut self,
        program: &str,
        lines: &[String],
    ) -> Result<Option<BackendState>, BackendScriptError> {
        self.run_stream_batch_with_program(program, lines, None)
    }

    /// Deliver a batch with the owning stream's id as the fourth argument
    /// to each batch or line hook. A replacement can have the same program.
    pub fn run_stream_batch_for_stream(
        &mut self,
        stream: &StreamHandle,
        lines: &[String],
    ) -> Result<Option<BackendState>, BackendScriptError> {
        self.run_stream_batch_with_program(stream.program(), lines, Some(stream.id().raw()))
    }

    fn run_stream_batch_with_program(
        &mut self,
        program: &str,
        lines: &[String],
        stream_id: Option<u64>,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        if lines.is_empty() {
            return Ok(None);
        }
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let globals = self.script_environment()?;
        let handler = if let Ok(handler) = globals.get::<Function>("on_stream_batch") {
            handler
        } else if let Ok(line_handler) = globals.get::<Function>("on_stream_line") {
            let lua = self.backend_lua()?;
            let bind = match lua.named_registry_value::<Option<Function>>(STREAM_LINE_ADAPTER) {
                Ok(Some(bind)) => Ok(bind),
                _ => lua
                    .load(
                        r#"
                return function(handler)
                    return function(self, program, lines, id)
                        local changed = false
                        for _, line in ipairs(lines) do
                            if handler(self, program, line, id) ~= false then changed = true end
                        end
                        return changed
                    end
                end
            "#,
                    )
                    .call::<Function>(())
                    .and_then(|bind| {
                        lua.set_named_registry_value(STREAM_LINE_ADAPTER, &bind)?;
                        Ok(bind)
                    }),
            };
            bind.and_then(|bind| bind.call(line_handler))
                .map_err(|error| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })?
        } else {
            return Ok(None);
        };
        let current_self =
            self.current_self_table()
                .map_err(|error| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })?;
        let lines = self
            .backend_lua()?
            .create_sequence_from(lines.iter().cloned())
            .map_err(|error| BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })?;
        self.invoke_stream_callback(handler, (current_self, program.to_string(), lines, stream_id))
    }

    pub fn stream_in_flight(&self) -> bool {
        self.suspended
            .values()
            .any(|callback| matches!(callback, SuspendedCallback::Stream))
    }

    fn invoke_stream_callback(
        &mut self,
        handler: Function,
        args: impl mlua::IntoLuaMulti,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        match self.invoke_callback(handler, args) {
            Ok(Driven::Finished(values)) => {
                // Converting `state` costs its whole size on every event.
                if matches!(values.front(), Some(LuaValue::Boolean(false))) {
                    return Ok(self.take_pending_emit());
                }
                self.take_service_state_snapshot()
            }
            Ok(Driven::Suspended(task)) => {
                self.suspended.insert(task, SuspendedCallback::Stream);
                Ok(None)
            }
            Err(error) => {
                self.reset_for_call(JsonValue::Null);
                Err(BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })
            }
        }
    }

    /// Notify a legacy-hook script that one stream ended, through
    /// `on_stream_closed(self, program, success, id)`. Scripts using
    /// `on_stream_event` observe the `exited` record instead.
    pub fn run_stream_closed(
        &mut self,
        stream: &StreamHandle,
        success: bool,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        let globals = self.script_environment()?;
        let handler = match globals.get::<Function>("on_stream_closed") {
            Ok(handler) => handler,
            Err(_) => return Ok(None),
        };
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let current_self =
            self.current_self_table()
                .map_err(|err| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: err.to_string(),
                })?;
        self.invoke_stream_callback(
            handler,
            (current_self, stream.program().to_string(), success, stream.id().raw()),
        )
    }

    /// Whether this script defines `on_poll`. Providers without one are
    /// driven only by streams and commands and need no periodic wakeup.
    pub fn has_poll_handler(&mut self) -> bool {
        self.script_environment()
            .is_ok_and(|globals| globals.get::<Function>("on_poll").is_ok())
    }

    /// Whether this script opted into typed stream lifecycle records.
    pub fn has_stream_event_handler(&mut self) -> bool {
        self.script_environment()
            .is_ok_and(|globals| globals.get::<Function>("on_stream_event").is_ok())
    }

    /// Dispatch one typed stream record to `on_stream_event(self, event)`.
    pub fn run_stream_event(
        &mut self,
        event: &StreamEvent,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let globals = self.script_environment()?;
        let handler = match globals.get::<Function>("on_stream_event") {
            Ok(handler) => handler,
            Err(_) => return Ok(None),
        };
        let current_self =
            self.current_self_table()
                .map_err(|err| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: err.to_string(),
                })?;
        let event_table = stream_event_table(self.backend_lua()?, event).map_err(|err| {
            BackendScriptError::Runtime {
                module_id: self.module_id.clone(),
                message: err.to_string(),
            }
        })?;
        self.invoke_stream_callback(handler, (current_self, event_table))
    }

    /// Kill every active `mesh.exec_stream` subprocess. Idempotent; safe to
    /// call from `Drop` and from `stop(self)` lifecycle.
    pub fn kill_streams(&self) {
        self.streams.kill_all();
    }

    /// Call `on_poll()` if it exists. Returns any exported service state.
    pub fn run_poll(&mut self) -> Result<Option<BackendState>, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let globals = self.script_environment()?;
        let handler = match globals.get::<Function>("on_poll") {
            Ok(handler) => handler,
            Err(_) => return Ok(None),
        };
        let current_self =
            self.current_self_table()
                .map_err(|err| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: err.to_string(),
                })?;
        match self.invoke_callback(handler, current_self) {
            Ok(Driven::Finished(_)) => self.take_service_state_snapshot(),
            Ok(Driven::Suspended(task)) => {
                self.suspended.insert(task, SuspendedCallback::Poll);
                Ok(None)
            }
            Err(error) => {
                self.reset_for_call(JsonValue::Null);
                Err(BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })
            }
        }
    }

    /// Record whether the interface currently has consumers, as
    /// `mesh.service.has_consumers()` reports it. Providers that did not opt
    /// into demand always read `true`.
    pub fn set_has_consumers(&self, active: bool) {
        self.has_consumers.store(active, Ordering::Release);
    }

    pub fn has_consumers(&self) -> bool {
        self.has_consumers.load(Ordering::Acquire)
    }

    /// Call `on_demand(self, active)` if it exists, after
    /// [`Self::set_has_consumers`] recorded the new value. Returns any
    /// exported service state; a suspended hook settles from
    /// [`Self::run_due_tasks`] in [`BackendTaskRun::demand`].
    pub fn run_demand_hook(
        &mut self,
        active: bool,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let globals = self.script_environment()?;
        let handler = match globals.get::<Function>("on_demand") {
            Ok(handler) => handler,
            Err(_) => return Ok(None),
        };
        let current_self =
            self.current_self_table()
                .map_err(|err| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: err.to_string(),
                })?;
        match self.invoke_callback(handler, (current_self, active)) {
            Ok(Driven::Finished(_)) => self.take_service_state_snapshot(),
            Ok(Driven::Suspended(task)) => {
                self.suspended.insert(task, SuspendedCallback::Demand);
                Ok(None)
            }
            Err(error) => {
                self.reset_for_call(JsonValue::Null);
                Err(BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: error.to_string(),
                })
            }
        }
    }

    /// Whether an `on_service_event` call is suspended on a host operation.
    pub fn observation_in_flight(&self) -> bool {
        self.suspended
            .values()
            .any(|callback| matches!(callback, SuspendedCallback::Observation))
    }

    /// Call `on_service_event(self, event)` if it exists. `event` is
    /// `{ type = "state", interface, state, baseline }` or
    /// `{ type = "event", interface, name, payload }`. Returns any exported
    /// service state; a suspended call settles from [`Self::run_due_tasks`]
    /// in [`BackendTaskRun::observations`].
    pub fn run_service_observation(
        &mut self,
        observation: ServiceObservation,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(JsonValue::Null);
        let handler = match self
            .script_environment()?
            .get::<Function>("on_service_event")
        {
            Ok(handler) => handler,
            Err(_) => return Ok(None),
        };
        let module_id = self.module_id.clone();
        let runtime_error = |error: mlua::Error| BackendScriptError::Runtime {
            module_id: module_id.clone(),
            message: error.to_string(),
        };
        let lua = self.backend_lua()?;
        let event = lua.create_table().map_err(&runtime_error)?;
        let fill = || -> mlua::Result<()> {
            match &observation {
                ServiceObservation::State {
                    interface,
                    state,
                    baseline,
                } => {
                    event.set("type", "state")?;
                    event.set("interface", &**interface)?;
                    event.set("state", lua.to_value(&**state)?)?;
                    event.set("baseline", *baseline)
                }
                ServiceObservation::Event {
                    interface,
                    name,
                    payload,
                } => {
                    event.set("type", "event")?;
                    event.set("interface", &**interface)?;
                    event.set("name", name.as_str())?;
                    event.set("payload", lua.to_value(payload)?)
                }
            }
        };
        fill().map_err(&runtime_error)?;
        let current_self = self.current_self_table().map_err(&runtime_error)?;
        match self.invoke_callback(handler, (current_self, event)) {
            Ok(Driven::Finished(_)) => self.take_service_state_snapshot(),
            Ok(Driven::Suspended(task)) => {
                self.suspended.insert(task, SuspendedCallback::Observation);
                Ok(None)
            }
            Err(error) => {
                self.reset_for_call(JsonValue::Null);
                Err(runtime_error(error))
            }
        }
    }

    /// Run `on_command_<name>(self)` as a coroutine. A handler that suspends
    /// on a host operation is reported as [`BackendCommandRun::Suspended`]
    /// and settles from [`Self::run_due_tasks`]. Only successful completion
    /// publishes state; private Luau mutations retain their identity on failure.
    pub fn run_command_with_result(
        &mut self,
        command: &str,
        payload: &JsonValue,
    ) -> Result<BackendCommandRun, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        self.host_side_effects_enabled
            .store(true, Ordering::Release);
        self.reset_for_call(payload.clone());
        let normalized = command.replace('-', "_");

        let globals = self.script_environment()?;
        let handler_name = format!("on_command_{normalized}");
        if let Some(registry) = &self.command_registry {
            if let Err(message) = registry.validate_payload(command, payload) {
                return Ok(BackendCommandRun::Finished(BackendCommandOutcome {
                    state: None,
                    result: serde_json::json!({
                        "ok": false,
                        "status": "invalid_arguments",
                        "error": message,
                    }),
                    error: None,
                }));
            }
        }

        let handler = match globals.get::<Function>(handler_name.as_str()) {
            Ok(handler) => handler,
            Err(_) => {
                return Ok(BackendCommandRun::Finished(BackendCommandOutcome {
                    state: None,
                    result: command_error_result(format!("unsupported command: {command}")),
                    error: None,
                }));
            }
        };

        let current_self =
            self.current_self_table()
                .map_err(|err| BackendScriptError::Runtime {
                    module_id: self.module_id.clone(),
                    message: err.to_string(),
                })?;
        let returned = match self.invoke_callback(handler, current_self) {
            Ok(Driven::Finished(values)) => values.into_iter().next().unwrap_or(LuaValue::Nil),
            Ok(Driven::Suspended(task)) => {
                self.suspended.insert(
                    task,
                    SuspendedCallback::Command {
                        command: command.to_string(),
                        payload: payload.clone(),
                    },
                );
                return Ok(BackendCommandRun::Suspended { task, state: None });
            }
            Err(err) => {
                let message = err.to_string();
                self.reset_for_call(JsonValue::Null);
                return Ok(BackendCommandRun::Finished(BackendCommandOutcome {
                    state: None,
                    result: command_error_result(message.clone()),
                    error: Some(message),
                }));
            }
        };
        let result = match self.command_result(command, returned) {
            Ok(result) => result,
            Err(error) => {
                self.reset_for_call(JsonValue::Null);
                return Err(error);
            }
        };
        match self.take_service_state_snapshot() {
            Ok(state) => Ok(BackendCommandRun::Finished(BackendCommandOutcome {
                state,
                result,
                error: None,
            })),
            Err(error) => {
                self.reset_for_call(JsonValue::Null);
                Err(error)
            }
        }
    }

    /// Convert a handler's return value into its command result and check it
    /// against the output budget and the contract.
    fn command_result(
        &mut self,
        command: &str,
        returned: LuaValue,
    ) -> Result<JsonValue, BackendScriptError> {
        let returns = self
            .command_registry
            .as_ref()
            .and_then(|registry| registry.command(command))
            .and_then(|spec| spec.returns.as_deref());
        let result =
            command_result_from_lua(self.backend_lua()?, &self.module_id, returned, returns)?;
        let conversion_failed =
            |message: String| BackendScriptError::CommandResultConversionFailed {
                module_id: self.module_id.clone(),
                message,
            };
        let result_bytes = self
            .policy
            .budget()
            .validate_json(&result, "command result")
            .map_err(|error| conversion_failed(error.to_string()))?;
        self.policy
            .budget()
            .reserve_output(result_bytes)
            .map_err(|error| conversion_failed(error.to_string()))?;
        if let Some(registry) = &self.command_registry {
            registry
                .validate_result(command, &result)
                .map_err(conversion_failed)?;
        }
        Ok(result)
    }

    pub fn take_service_state_snapshot(
        &mut self,
    ) -> Result<Option<BackendState>, BackendScriptError> {
        let _budget = self.begin_foreground_callback();
        if let Some(payload) = self.take_pending_emit() {
            return Ok(Some(payload));
        }

        let globals = self.script_environment()?;
        let state =
            globals
                .get::<LuaValue>("state")
                .map_err(|err| BackendScriptError::SnapshotFailed {
                    module_id: self.module_id.clone(),
                    message: format!("failed to read state global: {err}"),
                })?;

        if matches!(state, LuaValue::Nil) {
            return Ok(None);
        }

        let payload = self
            .backend_lua()?
            .from_value::<JsonValue>(state)
            .map_err(|err| BackendScriptError::SnapshotFailed {
                module_id: self.module_id.clone(),
                message: format!("failed to convert state to JSON: {err}"),
            })?;
        let payload = BackendState::new(payload, &self.policy.budget(), &self.blobs, &self.frames).map_err(|error| {
            BackendScriptError::SnapshotFailed {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            }
        })?;
        Ok(Some(payload))
    }

    pub fn drain_events(&self) -> Vec<BackendScriptEvent> {
        let mut runtime = self.runtime.lock().unwrap();
        let mut events = std::mem::take(&mut runtime.pending_events);
        let bytes = events
            .iter()
            .map(BackendScriptEvent::queued_output_bytes)
            .sum();
        self.policy.budget().release_event(events.len());
        release_side_effect(&self.policy.budget(), events.len(), bytes);
        if events.iter().any(|event| event.name == HEALTH_REPORT_EVENT) {
            events.retain(|event| {
                if event.name != HEALTH_REPORT_EVENT {
                    return true;
                }
                let changed = runtime.last_health_report.as_ref() != Some(&event.payload);
                if changed {
                    runtime.last_health_report = Some(event.payload.clone());
                }
                changed
            });
        }
        events
    }

    pub fn drain_storage_diagnostics(&self) -> Vec<String> {
        std::mem::take(&mut self.runtime.lock().unwrap().storage_diagnostics)
    }

    /// A signal for the supervisor to adopt the outgoing storage after
    /// publishing this generation. Unrelated providers have no dependency.
    pub fn storage_activation(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.storage_session.as_ref().and_then(|session| session.activation())
    }

    /// Wait for the retiring provider to flush and close, then merge startup
    /// edits into its final document before dispatching active callbacks.
    pub async fn finish_storage_handoff(&mut self) {
        if let Some(session) = self.storage_session.as_mut() {
            let diagnostics = session.adopt_committed().await;
            self.runtime.lock().unwrap().storage_diagnostics.extend(diagnostics);
        }
    }

    fn storage_pending(&self) -> bool {
        self.storage_session.as_ref().is_some_and(|session| session.is_pending())
    }

    /// Write changed storage to disk unless it was written less than
    /// [`STORAGE_FLUSH_INTERVAL`] ago. Returns when to call again: storage is
    /// still unwritten then. The supervisor calls this after every callback, so
    /// a killed shell loses at most the last interval.
    pub fn flush_storage_when_due(
        &mut self,
        now: std::time::Instant,
    ) -> Option<std::time::Instant> {
        if self.storage_pending() || !self.storage.lock().unwrap().is_dirty() {
            return None;
        }
        if let Some(next) = self.next_storage_flush.filter(|next| now < *next) {
            return Some(next);
        }
        if self.flush_storage() {
            self.next_storage_flush = Some(now + STORAGE_FLUSH_INTERVAL);
            return None;
        }
        self.next_storage_flush = Some(now + STORAGE_RETRY_INTERVAL);
        self.next_storage_flush
    }

    /// Write changed storage to disk now. Returns whether nothing is left
    /// unwritten; a failure is queued as a storage diagnostic.
    pub fn flush_storage(&self) -> bool {
        if self.storage_pending() {
            return !self.storage.lock().unwrap().is_dirty();
        }
        let result = self.storage.lock().unwrap().flush_if_dirty();
        let flushed = result.is_ok();
        if let Err(error) = result {
            self.runtime
                .lock()
                .unwrap()
                .storage_diagnostics
                .push(format!("storage persistence failed: {error}"));
        }
        flushed
    }

    pub fn public_function_names(&mut self) -> Vec<String> {
        let Ok(globals) = self.script_environment() else {
            return Vec::new();
        };
        let mut names = globals
            .pairs::<String, LuaValue>()
            .filter_map(|pair| {
                let (name, value) = pair.ok()?;
                if self.builtin_globals.contains(&name)
                    || is_reserved_backend_hook(&name)
                    || !matches!(value, LuaValue::Function(_))
                {
                    return None;
                }
                Some(name)
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    fn install_host_api(&mut self, target: &mlua::Table) -> mlua::Result<()> {
        let globals = target;
        globals.set("self", self.current_self_table()?)?;
        let mesh = self.lua_ref()?.create_table()?;
        self.install_service_api(&mesh)?;
        mesh.set("json", crate::json::create_json_library(self.lua_ref()?)?)?;
        self.install_exec_api(&mesh)?;
        self.install_process_api(&mesh)?;
        self.install_file_api(&mesh)?;
        self.install_paths_and_env_api(&mesh)?;
        self.install_http_api(&mesh)?;
        self.install_config_api(&mesh)?;
        self.install_log_api(&mesh)?;
        install_health_report_api(
            self.lua_ref()?,
            &mesh,
            self.module_id.clone(),
            Arc::clone(&self.runtime),
            self.policy.budget(),
            self.generation,
            Arc::clone(&self.backend_identity),
            Arc::clone(&self.host_side_effects_enabled),
        )?;
        self.install_blob_api(&mesh)?;
        self.install_frame_api(&mesh)?;
        let task = crate::context::tasks::create_task_library(self.lua_ref()?, &self.tasks)?;
        for name in ["spawn", "delay"] {
            let callback: Function = task.get(name)?;
            let started = Arc::clone(&self.host_side_effects_enabled);
            task.set(
                name,
                self.lua_ref()?
                    .create_function(move |_, args: mlua::MultiValue| {
                        require_started(&started)?;
                        callback.call::<mlua::MultiValue>(args)
                    })?,
            )?;
        }
        crate::context::tasks::install_job(self.lua_ref()?, &task)?;
        globals.set("task", task)?;
        crate::util::make_host_table_strict(self.lua_ref()?, &mesh, "mesh")?;
        globals.set("mesh", mesh)?;
        Ok(())
    }

    fn script_environment(&mut self) -> Result<Table, BackendScriptError> {
        if let Some(environment) = &self.script_environment {
            return Ok(environment.clone());
        }
        self.lua_ref()
            .map(|lua| lua.globals())
            .map_err(|error| BackendScriptError::HostSetup {
                module_id: self.module_id.clone(),
                message: error.to_string(),
            })
    }

    fn bind_script_environment_to_host_table(&mut self) -> mlua::Result<()> {
        let lua = self.lua_ref()?;
        let globals = lua.globals();
        let mesh = globals.get::<Table>("mesh")?;
        if let Ok(start) = globals.get::<Function>("start")
            && let Some(environment) = start.environment()
        {
            environment.raw_set("mesh", mesh)?;
        }
        Ok(())
    }

    fn install_service_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let service = self.lua_ref()?.create_table()?;
        let resources = self.policy.budget();
        let module_id = self.module_id.clone();
        let runtime = Arc::clone(&self.runtime);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        service.set(
            "set_poll_interval",
            self.lua_ref()?.create_function(move |_lua, ms: u64| {
                require_started(&host_side_effects_enabled)?;
                let poll_interval_ms = if ms == 0 {
                    0
                } else {
                    ms.max(MIN_POLL_INTERVAL_MS)
                };
                if poll_interval_ms != ms {
                    tracing::warn!(
                        module_id = module_id,
                        requested_interval_ms = ms,
                        clamped_interval_ms = poll_interval_ms,
                        "backend poll interval below minimum; clamping"
                    );
                }
                runtime.lock().unwrap().poll_interval_ms = poll_interval_ms;
                Ok(())
            })?,
        )?;

        let module_id = self.module_id.clone();
        let runtime = Arc::clone(&self.runtime);
        let resources_for_emit = resources.clone();
        let blobs = Arc::clone(&self.blobs);
        let frames = Arc::clone(&self.frames);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        service.set(
            "emit",
            self.lua_ref()?
                .create_function(move |lua, value: LuaValue| {
                    require_started(&host_side_effects_enabled)?;
                    let payload = lua.from_value::<JsonValue>(value)?;
                    let payload = BackendState::new(payload, &resources_for_emit, &blobs, &frames)
                        .map_err(|error| mlua::Error::external(error.to_string()))?;
                    runtime.lock().unwrap().pending_emit = Some(payload);
                    Ok(())
                })?,
        )?;

        let runtime = Arc::clone(&self.runtime);
        let resources_for_json = resources.clone();
        let blobs = Arc::clone(&self.blobs);
        let frames = Arc::clone(&self.frames);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        service.set(
            "emit_json",
            self.lua_ref()?
                .create_function(move |lua, value: Option<LuaValue>| {
                    require_started(&host_side_effects_enabled)?;
                    let payload = match value {
                        None | Some(LuaValue::Nil) => {
                            runtime.lock().unwrap().current_payload.clone()
                        }
                        Some(LuaValue::String(text)) => {
                            serde_json::from_str::<JsonValue>(text.to_str()?.trim())
                                .map_err(mlua::Error::external)?
                        }
                        Some(other) => lua.from_value::<JsonValue>(other)?,
                    };
                    let payload = BackendState::new(payload, &resources_for_json, &blobs, &frames)
                        .map_err(|error| mlua::Error::external(error.to_string()))?;
                    runtime.lock().unwrap().pending_emit = Some(payload);
                    Ok(())
                })?,
        )?;

        let runtime = Arc::clone(&self.runtime);
        let resources_for_unavailable = resources.clone();
        let blobs = Arc::clone(&self.blobs);
        let frames = Arc::clone(&self.frames);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        service.set(
            "emit_unavailable",
            self.lua_ref()?.create_function(move |_lua, ()| {
                require_started(&host_side_effects_enabled)?;
                let payload = BackendState::new(
                    serde_json::json!({
                        "available": false,
                        "source_module": module_id,
                    }),
                    &resources_for_unavailable,
                    &blobs,
                    &frames,
                )
                .map_err(|error| mlua::Error::external(error.to_string()))?;
                runtime.lock().unwrap().pending_emit = Some(payload);
                Ok(())
            })?,
        )?;

        let runtime = Arc::clone(&self.runtime);
        service.set(
            "payload",
            self.lua_ref()?.create_function(move |lua, ()| {
                let payload = runtime.lock().unwrap().current_payload.clone();
                lua.to_value(&payload)
            })?,
        )?;

        let capabilities = self.capabilities.clone();
        service.set(
            "has_capability",
            self.lua_ref()?
                .create_function(move |_lua, capability: String| {
                    Ok(capabilities.contains(capability.as_str()))
                })?,
        )?;

        let has_consumers = Arc::clone(&self.has_consumers);
        service.set(
            "has_consumers",
            self.lua_ref()?
                .create_function(move |_lua, ()| Ok(has_consumers.load(Ordering::Acquire)))?,
        )?;

        let executable_policy = self.exec_policy.clone();
        service.set(
            "can_exec",
            self.lua_ref()?.create_function(
                move |_lua, (program, args, options): (String, Vec<String>, Option<Table>)| {
                    let stdin = options.is_some_and(|options| {
                        options.contains_key("stdin").unwrap_or(false)
                    });
                    Ok(executable_policy.allows(&program, &args, stdin))
                },
            )?,
        )?;

        mesh.set("service", service)?;
        Ok(())
    }

    fn install_process_api(&self, mesh: &Table) -> mlua::Result<()> {
        let lua = self.lua_ref()?;
        let grants = self.capabilities.iter()
            .filter_map(|id| mesh_core_capability::parse_process_observe_capability(id))
            .map(str::to_owned)
            .collect::<HashSet<_>>();
        let allowed = grants.clone();
        let owner = Arc::clone(&self.task_io);
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let start = lua.create_function(move |lua, program: String| {
            require_started(&started)?;
            if !allowed.contains(&program) {
                return super::task_io::TaskIo::ready(lua, JsonValue::Bool(false), resources.clone());
            }
            owner.spawn(lua, resources.clone(), move || super::process::snapshot(&program))
        })?;
        let blocking = lua.create_function(|_, ()| -> mlua::Result<()> {
            Err(mlua::Error::runtime("mesh.processes requires a yieldable callback"))
        })?;
        mesh.set(
            "processes",
            super::task_io::yielding_host_function(lua, blocking, start)?,
        )?;
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "watch_process",
            lua.create_function(move |lua, (program, pid): (String, i32)| {
                require_started(&started)?;
                if !grants.contains(&program) {
                    return Ok(LuaValue::Boolean(false));
                }
                match super::process::watch(&streams, &program, pid).map_err(mlua::Error::external)? {
                    Some(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                    None => Ok(LuaValue::Boolean(false)),
                }
            })?,
        )
    }

    fn install_exec_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let executable_policy = self.exec_policy.clone();
        let module_id = self.module_id.clone();
        let resources = self.policy.budget();
        let exec = self.exec.clone();
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        let locale_granted = self.capabilities.contains(EXEC_LOCALE_CAPABILITY);
        mesh.set(
            "exec",
            self.lua_ref()?.create_function(
                move |lua, (program, args, options): (String, Vec<String>, Option<Table>)| {
                    require_started(&host_side_effects_enabled)?;
                    let options = exec_options(options.as_ref(), locale_granted)?;
                    let stdin = options.stdin.is_some();
                    if let Some(required) =
                        executable_policy.missing_capability(&program, &args, stdin)
                    {
                        tracing::warn!(
                            module_id = %module_id,
                            program = %program,
                            required_capability = %required,
                            "denied backend exec"
                        );
                        return exec_denied_to_lua(lua, &program, &required, &resources);
                    }

                    let launch_program =
                        executable_policy.canonical_launch_program(&program, &args, stdin);
                    run_exec(
                        lua,
                        launch_program.as_deref().unwrap_or(&program),
                        &program,
                        &args,
                        &options,
                        &exec,
                    )
                },
            )?,
        )?;

        if self.capabilities.contains("sound-theme.read") {
            let module_id = self.module_id.clone();
            let started = Arc::clone(&self.host_side_effects_enabled);
            mesh.set(
                "check_sound_file",
                self.lua_ref()?.create_function(move |_, path: String| {
                    require_started(&started)?;
                    match mesh_core_resources::check_sound_file(std::path::Path::new(&path)) {
                        Ok(path) => Ok(path.to_str().map(str::to_owned)),
                        Err(error) => {
                            tracing::debug!(module_id = %module_id, "sound file refused: {error}");
                            Ok(None)
                        }
                    }
                })?,
            )?;
        }

        if self.capabilities.contains("exec.launch-app") {
            let module_id = self.module_id.clone();
            let started = Arc::clone(&self.host_side_effects_enabled);
            mesh.set(
                "launch_app",
                self.lua_ref()?
                    .create_function(move |lua, desktop_id: String| {
                        require_started(&started)?;
                        let result = lua.create_table()?;
                        match super::launch_app::launch(&desktop_id) {
                            Ok(()) => result.set("ok", true)?,
                            Err(error) => {
                                tracing::warn!(
                                    module_id = %module_id,
                                    desktop_id = %desktop_id,
                                    "launch_app failed: {error}"
                                );
                                result.set("ok", false)?;
                                result.set("error", error)?;
                            }
                        }
                        Ok(result)
                    })?,
            )?;
        }

        if self.capabilities.contains("exec.open-path") {
            let module_id = self.module_id.clone();
            let started = Arc::clone(&self.host_side_effects_enabled);
            mesh.set(
                "open_path",
                self.lua_ref()?
                    .create_function(move |lua, target: String| {
                        require_started(&started)?;
                        let result = lua.create_table()?;
                        let expanded = if target == "~" || target.starts_with("~/") {
                            match expand_home_path(&target, "mesh.open_path") {
                                Ok(path) => path,
                                Err(err) => {
                                    result.set("ok", false)?;
                                    result.set("error", err.to_string())?;
                                    return Ok(result);
                                }
                            }
                        } else {
                            target.clone()
                        };
                        if expanded.is_empty()
                            || expanded.contains('\0')
                            || expanded.starts_with('-')
                        {
                            result.set("ok", false)?;
                            result.set("error", "invalid open_path target")?;
                            return Ok(result);
                        }
                        let open_result = (|| -> Result<(), String> {
                            use std::os::unix::process::CommandExt;
                            let mut cmd = std::process::Command::new("xdg-open");
                            cmd.arg(&expanded)
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .process_group(0);
                            let mut child = cmd
                                .spawn()
                                .map_err(|error| format!("cannot start xdg-open: {error}"))?;
                            std::thread::Builder::new()
                                .name("mesh-open-reap".into())
                                .spawn(move || {
                                    let _ = child.wait();
                                })
                                .map_err(|error| format!("cannot reap xdg-open: {error}"))?;
                            Ok(())
                        })();
                        match open_result {
                            Ok(()) => result.set("ok", true)?,
                            Err(error) => {
                                tracing::warn!(
                                    module_id = %module_id,
                                    target = %target,
                                    "open_path failed: {error}"
                                );
                                result.set("ok", false)?;
                                result.set("error", error)?;
                            }
                        }
                        Ok(result)
                    })?,
            )?;
        }

        let blocking: Function = mesh.get("exec")?;
        let policy = self.exec_policy.clone();
        let resources = self.policy.budget();
        let exec = self.exec.clone();
        let owner = Arc::clone(&self.task_io);
        let started = Arc::clone(&self.host_side_effects_enabled);
        let start = self.lua_ref()?.create_function(move |lua, (program, args, options): (String, Vec<String>, Option<Table>)| {
            require_started(&started)?;
            let options = exec_options(options.as_ref(), locale_granted)?;
            let stdin = options.stdin.is_some();
            if let Some(required) = policy.missing_capability(&program, &args, stdin) {
                return super::task_io::TaskIo::ready(lua, serde_json::json!({
                    "success": false, "stdout": "", "stderr": format!("denied mesh.exec(\"{program}\") without {required} or exec.command")
                }), resources.clone());
            }
            let launch = policy.canonical_launch_program(&program, &args, stdin).unwrap_or_else(|| program.clone());
            let exec = exec.clone();
            owner.spawn(lua, resources.clone(), move || super::exec::run_exec_json(&launch, &program, &args, &options, &exec))
        })?;
        mesh.set(
            "exec",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;

        let executable_policy = self.exec_policy.clone();
        let module_id = self.module_id.clone();
        let streams = Arc::clone(&self.streams);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "exec_stream",
            self.lua_ref()?.create_function(
                move |_lua, (program, args, options): (String, Vec<String>, Option<Table>)| {
                    require_started(&host_side_effects_enabled)?;
                    if let Some(options) = &options
                        && options.contains_key("stdin")?
                    {
                        return Err(mlua::Error::runtime(
                            "mesh.exec_stream has no stdin option; use mesh.exec",
                        ));
                    }
                    let locale = exec_locale_option(options.as_ref(), locale_granted)?;
                    if let Some(required) =
                        executable_policy.missing_capability(&program, &args, false)
                    {
                        tracing::warn!(
                            module_id = %module_id,
                            program = %program,
                            required_capability = %required,
                            "denied backend exec_stream"
                        );
                        return Ok(LuaValue::Boolean(false));
                    }
                    let launch_program = executable_policy
                        .canonical_launch_program(&program, &args, false)
                        .unwrap_or_else(|| program.clone());
                    match spawn_stream_with_launch_program(
                        &streams,
                        program.clone(),
                        args,
                        launch_program,
                        program.clone(),
                        &locale,
                    ) {
                        Ok(handle) => Ok(LuaValue::Table(stream_handle_table(_lua, &handle)?)),
                        Err(err) => {
                            tracing::warn!(
                                module_id = %module_id,
                                program = %program,
                                "exec_stream failed to spawn: {err}"
                            );
                            Ok(LuaValue::Boolean(false))
                        }
                    }
                },
            )?,
        )?;

        self.install_native_source_api(mesh)?;
        Ok(())
    }

    /// Owned D-Bus names and exported objects. See `dbus_serve`.
    fn install_dbus_service_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let grants = self
            .capabilities
            .iter()
            .filter_map(|id| mesh_core_capability::parse_dbus_own_capability(id))
            .collect::<Vec<_>>();
        let services = Arc::new(super::dbus_serve::DbusServices::default());
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        let module_id = self.module_id.clone();
        let registry = Arc::clone(&services);
        let blobs = Arc::clone(&self.blobs);
        mesh.set(
            "dbus_serve",
            self.lua_ref()?
                .create_function(move |lua, (bus, spec): (String, Table)| {
                    require_started(&started)?;
                    let target = super::dbus_call::BusTarget::named(&bus)
                        .ok_or_else(|| mlua::Error::runtime("bus must be system or session"))?;
                    let spec =
                        lua.from_value::<super::dbus_serve::ServiceSpec>(LuaValue::Table(spec))?;
                    let system = bus == "system";
                    if !grants
                        .iter()
                        .any(|grant| grant.system == system && grant.name == spec.name)
                    {
                        tracing::warn!(module_id = %module_id, bus = %bus, name = %spec.name,
                            "denied backend dbus_serve");
                        return Ok(LuaValue::Boolean(false));
                    }
                    match super::dbus_serve::spawn_service(
                        &streams,
                        &registry,
                        target,
                        spec,
                        Arc::clone(&blobs),
                    ) {
                        Ok(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                        Err(error) => Err(mlua::Error::external(error)),
                    }
                })?,
        )?;
        let property_streams = Arc::clone(&self.streams);
        let property_started = Arc::clone(&self.host_side_effects_enabled);
        let property_services = Arc::clone(&services);
        mesh.set(
            "dbus_set_property",
            self.lua_ref()?.create_function(
                move |lua, (handle, name, value): (Table, String, LuaValue)| {
                    require_started(&property_started)?;
                    let generation: u64 = handle.get("generation")?;
                    let id: u64 = handle.get("id")?;
                    if generation != property_streams.generation() {
                        return Ok(false);
                    }
                    let value = lua.from_value::<JsonValue>(value)?;
                    property_services
                        .set_property(super::StreamId::from_raw(id), &name, value)
                        .map(|()| true)
                        .map_err(mlua::Error::runtime)
                },
            )?,
        )?;
        let owned = |streams: &Arc<super::StreamState>, handle: &Table| -> mlua::Result<_> {
            let generation: u64 = handle.get("generation")?;
            let id: u64 = handle.get("id")?;
            Ok((generation == streams.generation()).then(|| super::StreamId::from_raw(id)))
        };
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        let registry = Arc::clone(&services);
        mesh.set(
            "dbus_reply",
            self.lua_ref()?.create_function(
                move |lua, (handle, id, args): (Table, u64, Option<LuaValue>)| {
                    require_started(&started)?;
                    let Some(stream) = owned(&streams, &handle)? else {
                        return Ok(false);
                    };
                    let args = match args {
                        None | Some(LuaValue::Nil) => Vec::new(),
                        Some(args) => lua.from_value::<Vec<serde_json::Value>>(args)?,
                    };
                    registry
                        .reply(stream, id, &args)
                        .map(|()| true)
                        .map_err(mlua::Error::runtime)
                },
            )?,
        )?;
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        let registry = Arc::clone(&services);
        mesh.set(
            "dbus_reply_error",
            self.lua_ref()?.create_function(
                move |_, (handle, id, name, message): (Table, u64, String, Option<String>)| {
                    require_started(&started)?;
                    let Some(stream) = owned(&streams, &handle)? else {
                        return Ok(false);
                    };
                    registry
                        .reply_error(stream, id, name, message.unwrap_or_default())
                        .map(|()| true)
                        .map_err(mlua::Error::runtime)
                },
            )?,
        )?;
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "dbus_emit",
            self.lua_ref()?.create_function(
                move |lua, (handle, member, args): (Table, String, Option<LuaValue>)| {
                    require_started(&started)?;
                    let Some(stream) = owned(&streams, &handle)? else {
                        return Ok(false);
                    };
                    let args = match args {
                        None | Some(LuaValue::Nil) => Vec::new(),
                        Some(args) => lua.from_value::<Vec<serde_json::Value>>(args)?,
                    };
                    services
                        .emit(stream, &member, &args)
                        .map(|()| true)
                        .map_err(mlua::Error::runtime)
                },
            )?,
        )?;
        Ok(())
    }

    /// Fork-free event sources and socket exchanges. See `host_sources`.
    fn install_native_source_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "close_stream",
            self.lua_ref()?.create_function(move |_, handle: Table| {
                require_started(&started)?;
                let generation: u64 = handle.get("generation")?;
                let id: u64 = handle.get("id")?;
                if generation != streams.generation() {
                    return Ok(false);
                }
                Ok(streams.request_stop(super::StreamId::from_raw(id)))
            })?,
        )?;
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "signal_stream",
            self.lua_ref()?
                .create_function(move |_, (handle, signal): (Table, String)| {
                    require_started(&started)?;
                    let sig = match signal.as_str() {
                        "INT" | "SIGINT" => libc::SIGINT,
                        "TERM" | "SIGTERM" => libc::SIGTERM,
                        _ => {
                            return Err(mlua::Error::runtime(
                                "mesh.signal_stream signal must be \"INT\" or \"TERM\"",
                            ));
                        }
                    };
                    let generation: u64 = handle.get("generation")?;
                    let id: u64 = handle.get("id")?;
                    if generation != streams.generation() {
                        return Ok(false);
                    }
                    Ok(streams.request_signal(super::StreamId::from_raw(id), sig))
                })?,
        )?;
        let capabilities = self.capabilities.clone();
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "dbus_subscribe",
            self.lua_ref()?
                .create_function(move |lua, (bus, filter): (String, Table)| {
                    require_started(&started)?;
                    let system = match bus.as_str() {
                        "system" => true,
                        "session" => false,
                        _ => return Err(mlua::Error::runtime("bus must be system or session")),
                    };
                    let filter = lua
                        .from_value::<super::host_events::SignalFilter>(LuaValue::Table(filter))?;
                    let granted = capabilities.iter().any(|id| {
                        mesh_core_capability::parse_dbus_subscribe_capability(id).is_some_and(
                            |grant| {
                                grant.permits_filter(
                                    system,
                                    &filter.sender,
                                    filter.interface.as_deref(),
                                )
                            },
                        )
                    });
                    if !granted {
                        return Ok(LuaValue::Boolean(false));
                    }
                    match super::host_events::spawn_dbus(&streams, &bus, filter) {
                        Ok(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                        Err(error) => Err(mlua::Error::external(error)),
                    }
                })?,
        )?;
        let grants = self
            .capabilities
            .iter()
            .filter_map(|id| mesh_core_capability::parse_dbus_call_capability(id))
            .collect::<Arc<[_]>>();
        let reads = self
            .capabilities
            .iter()
            .filter_map(|id| mesh_core_capability::parse_dbus_read_capability(id))
            .collect::<Arc<[_]>>();
        let permitted = move |bus: &str, call: &super::dbus_call::MethodCall| {
            let system = match bus {
                "system" => true,
                "session" => false,
                _ => return Err(mlua::Error::runtime("bus must be system or session")),
            };
            let property_interface = call.args.first().and_then(serde_json::Value::as_str);
            let property_name = call.args.get(1).and_then(serde_json::Value::as_str);
            Ok(grants.iter().any(|grant| {
                grant.permits_call(
                    system,
                    &call.destination,
                    &call.interface,
                    &call.member,
                    property_interface,
                    property_name,
                )
            }) || reads.iter().any(|grant| {
                grant.permits(
                    system,
                    &call.destination,
                    &call.interface,
                    &call.member,
                    property_interface,
                )
            }))
        };
        let denied = |bus: &str, call: &super::dbus_call::MethodCall| {
            serde_json::json!({
                "success": false, "signature": "", "body": [], "error_name": "",
                "error": format!(
                    "missing capability dbus.call:{bus}:{}:{}",
                    call.destination, call.interface
                ),
            })
        };
        let module_id = self.module_id.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let check = permitted.clone();
        let blocking = self.lua_ref()?.create_function(move |lua, (bus, call): (String, Table)| {
            require_started(&started)?;
            let call = lua.from_value::<super::dbus_call::MethodCall>(LuaValue::Table(call))?;
            let reply = if check(&bus, &call)? {
                let _frame_pause = resources.pause_frame_clock();
                super::dbus_call::call(
                    &super::dbus_call::BusTarget::named(&bus).expect("permitted bus is named"),
                    &call,
                    resources.child_process_timeout(),
                    resources.output_limit() as usize,
                )
            } else {
                tracing::warn!(module_id = %module_id, bus = %bus, destination = %call.destination,
                    interface = %call.interface, "denied backend dbus_call");
                denied(&bus, &call)
            };
            let bytes = resources
                .validate_json(&reply, "backend D-Bus reply")
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            resources
                .reserve_output(bytes)
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            lua.to_value(&reply)
        })?;
        let resources = self.policy.budget();
        let owner = Arc::clone(&self.task_io);
        let started = Arc::clone(&self.host_side_effects_enabled);
        let start = self
            .lua_ref()?
            .create_function(move |lua, (bus, call): (String, Table)| {
                require_started(&started)?;
                let call = lua.from_value::<super::dbus_call::MethodCall>(LuaValue::Table(call))?;
                if !permitted(&bus, &call)? {
                    return super::task_io::TaskIo::ready(
                        lua,
                        denied(&bus, &call),
                        resources.clone(),
                    );
                }
                let timeout = resources.child_process_timeout();
                let limit = resources.output_limit() as usize;
                owner.spawn(lua, resources.clone(), move || {
                    let target =
                        super::dbus_call::BusTarget::named(&bus).expect("permitted bus is named");
                    Ok(super::dbus_call::call(&target, &call, timeout, limit))
                })
            })?;
        mesh.set(
            "dbus_call",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;
        self.install_dbus_service_api(mesh)?;
        let granted = self.capabilities.contains("net.netlink");
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "netlink_subscribe",
            self.lua_ref()?
                .create_function(move |lua, groups: Vec<String>| {
                    require_started(&started)?;
                    if !granted {
                        return Ok(LuaValue::Boolean(false));
                    }
                    match super::host_events::spawn_netlink(&streams, groups) {
                        Ok(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                        Err(error) => Err(mlua::Error::external(error)),
                    }
                })?,
        )?;
        let granted = self.capabilities.contains("pipewire.observe");
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "pipewire_subscribe",
            self.lua_ref()?.create_function(move |lua, options: Option<Table>| {
                require_started(&started)?;
                if !granted {
                    return Ok(LuaValue::Boolean(false));
                }
                let state_changes = options
                    .map(|options| options.get::<Option<bool>>("state_changes"))
                    .transpose()?
                    .flatten()
                    .unwrap_or(false);
                match super::pipewire_source::spawn(&streams, state_changes) {
                    Ok(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                    Err(error) => Err(mlua::Error::external(error)),
                }
            })?,
        )?;
        let pw_read_granted = self.capabilities.contains("pipewire.observe")
            || self.capabilities.contains("pipewire.control");
        let pw_control_granted = self.capabilities.contains("pipewire.control");
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, ()| {
            require_started(&started)?;
            if !pw_read_granted {
                return Err(mlua::Error::external("missing capability pipewire.observe"));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                match super::pipewire_source::snapshot() {
                    Ok(mut snap) => {
                        snap["success"] = JsonValue::Bool(true);
                        snap["error"] = JsonValue::String(String::new());
                        snap
                    }
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                }
            };
            let bytes = resources
                .validate_json(&value, "pipewire snapshot")
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            resources
                .reserve_output(bytes)
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, ()| {
            require_started(&started)?;
            if !pw_read_granted {
                return Err(mlua::Error::external("missing capability pipewire.observe"));
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(match super::pipewire_source::snapshot() {
                    Ok(mut snap) => {
                        snap["success"] = JsonValue::Bool(true);
                        snap["error"] = JsonValue::String(String::new());
                        snap
                    }
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                })
            })
        })?;
        mesh.set(
            "pipewire_snapshot",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, (id, volume): (u32, f64)| {
            require_started(&started)?;
            if !pw_control_granted {
                return Err(mlua::Error::external("missing capability pipewire.control"));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                match super::pipewire_source::set_volume(id, volume) {
                    Ok(()) => serde_json::json!({ "success": true, "error": "" }),
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                }
            };
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, (id, volume): (u32, f64)| {
            require_started(&started)?;
            if !pw_control_granted {
                return Err(mlua::Error::external("missing capability pipewire.control"));
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(match super::pipewire_source::set_volume(id, volume) {
                    Ok(()) => serde_json::json!({ "success": true, "error": "" }),
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                })
            })
        })?;
        mesh.set(
            "pipewire_set_volume",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, (id, muted): (u32, bool)| {
            require_started(&started)?;
            if !pw_control_granted {
                return Err(mlua::Error::external("missing capability pipewire.control"));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                match super::pipewire_source::set_mute(id, muted) {
                    Ok(()) => serde_json::json!({ "success": true, "error": "" }),
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                }
            };
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, (id, muted): (u32, bool)| {
            require_started(&started)?;
            if !pw_control_granted {
                return Err(mlua::Error::external("missing capability pipewire.control"));
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(match super::pipewire_source::set_mute(id, muted) {
                    Ok(()) => serde_json::json!({ "success": true, "error": "" }),
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                })
            })
        })?;
        mesh.set(
            "pipewire_set_mute",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, id: u32| {
            require_started(&started)?;
            if !pw_control_granted {
                return Err(mlua::Error::external("missing capability pipewire.control"));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                match super::pipewire_source::set_default(id) {
                    Ok(()) => serde_json::json!({ "success": true, "error": "" }),
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                }
            };
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, id: u32| {
            require_started(&started)?;
            if !pw_control_granted {
                return Err(mlua::Error::external("missing capability pipewire.control"));
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(match super::pipewire_source::set_default(id) {
                    Ok(()) => serde_json::json!({ "success": true, "error": "" }),
                    Err(err) => serde_json::json!({ "success": false, "error": err }),
                })
            })
        })?;
        mesh.set(
            "pipewire_set_default",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;
        let request = self.idle_inhibition.as_ref().map(Arc::downgrade);
        let available = request.clone();
        mesh.set(
            "wayland_can_inhibit_idle",
            self.lua_ref()?.create_function(move |_, ()| {
                Ok(available.as_ref().is_some_and(|request| request.strong_count() > 0))
            })?,
        )?;
        let resume = request.clone();
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "wayland_resume_idle_inhibition",
            self.lua_ref()?.create_function(move |_, ()| {
                require_started(&started)?;
                Ok(resume
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade)
                    .is_some_and(|request| request.resume()))
            })?,
        )?;
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "wayland_inhibit_idle",
            self.lua_ref()?.create_function(move |_, value: LuaValue| {
                require_started(&started)?;
                let LuaValue::Boolean(enabled) = value else {
                    return Err(mlua::Error::external("wayland_inhibit_idle expects a boolean"));
                };
                let Some(request) = request.as_ref().and_then(std::sync::Weak::upgrade) else {
                    return Ok(false);
                };
                request.set(enabled);
                Ok(true)
            })?,
        )?;
        let granted = self.capabilities.contains("wayland.observe");
        let streams = Arc::clone(&self.streams);
        let started = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "wayland_subscribe",
            self.lua_ref()?
                .create_function(move |lua, protocol: String| {
                    require_started(&started)?;
                    if !granted {
                        return Ok(LuaValue::Boolean(false));
                    }
                    match super::wayland_source::spawn(&streams, &protocol) {
                        Ok(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                        Err(error) => Err(mlua::Error::external(error)),
                    }
                })?,
        )?;
        type SpawnSource = fn(&Arc<StreamState>, &str) -> std::io::Result<StreamHandle>;
        let sources: [(&str, &str, SpawnSource); 2] = [
            (
                "socket_stream",
                host_sources::SOCKET_CAPABILITY,
                host_sources::spawn_socket_stream,
            ),
            (
                "watch_path",
                host_sources::WATCH_CAPABILITY,
                host_sources::spawn_path_watch,
            ),
        ];
        for (name, capability, spawn) in sources {
            let granted: Arc<dyn Fn(&str) -> bool + Send + Sync> =
                if capability == host_sources::WATCH_CAPABILITY {
                    let grants = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Watch);
                    Arc::new(move |path| grants.permits(path))
                } else {
                    let granted = self.capabilities.contains(capability);
                    Arc::new(move |_| granted)
                };
            let module_id = self.module_id.clone();
            let streams = Arc::clone(&self.streams);
            let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
            mesh.set(
                name,
                self.lua_ref()?.create_function(move |lua, path: String| {
                    require_started(&host_side_effects_enabled)?;
                    let path = if capability == host_sources::WATCH_CAPABILITY {
                        expand_home_path(&path, "mesh.watch_path")?
                    } else {
                        if !Path::new(&path).is_absolute() {
                            return Err(mlua::Error::external(format!(
                                "mesh.{name} requires an absolute path"
                            )));
                        }
                        path
                    };
                    if !granted(&path) {
                        tracing::warn!(
                            module_id = %module_id,
                            path = %path,
                            required_capability = capability,
                            "denied backend {name}"
                        );
                        return Ok(LuaValue::Boolean(false));
                    }
                    match spawn(&streams, &path) {
                        Ok(handle) => Ok(LuaValue::Table(stream_handle_table(lua, &handle)?)),
                        Err(error) => {
                            tracing::debug!(
                                module_id = %module_id,
                                path = %path,
                                "mesh.{name} failed: {error}"
                            );
                            Ok(LuaValue::Boolean(false))
                        }
                    }
                })?,
            )?;
        }

        let granted = self.capabilities.contains(host_sources::SOCKET_CAPABILITY);
        let module_id = self.module_id.clone();
        let resources = self.policy.budget();
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        mesh.set(
            "socket_request",
            self.lua_ref()?.create_function(
                move |lua, (path, request): (String, mlua::String)| {
                    require_started(&host_side_effects_enabled)?;
                    let reply = if !granted {
                        tracing::warn!(
                            module_id = %module_id,
                            path = %path,
                            required_capability = host_sources::SOCKET_CAPABILITY,
                            "denied backend socket_request"
                        );
                        host_sources::SocketReply {
                            success: false,
                            response: String::new(),
                            error: format!(
                                "missing capability {}",
                                host_sources::SOCKET_CAPABILITY
                            ),
                        }
                    } else if !Path::new(&path).is_absolute() {
                        return Err(mlua::Error::external(
                            "mesh.socket_request requires an absolute path",
                        ));
                    } else {
                        let _frame_pause = resources.pause_frame_clock();
                        host_sources::socket_request(
                            &path,
                            &request.as_bytes(),
                            resources.child_process_timeout(),
                            resources.output_limit() as usize,
                        )
                    };
                    resources
                        .reserve_output(reply.response.len() + reply.error.len())
                        .map_err(|error| mlua::Error::external(error.to_string()))?;
                    let table = lua.create_table()?;
                    table.set("success", reply.success)?;
                    table.set("response", reply.response)?;
                    table.set("error", reply.error)?;
                    Ok(table)
                },
            )?,
        )?;
        let blocking: Function = mesh.get("socket_request")?;
        let resources = self.policy.budget();
        let owner = Arc::clone(&self.task_io);
        let started = Arc::clone(&self.host_side_effects_enabled);
        let start = self.lua_ref()?.create_function(move |lua, (path, request): (String, mlua::String)| {
            require_started(&started)?;
            if !granted {
                return super::task_io::TaskIo::ready(lua, serde_json::json!({ "success": false, "response": "", "error": format!("missing capability {}", host_sources::SOCKET_CAPABILITY) }), resources.clone());
            }
            if !Path::new(&path).is_absolute() {
                return Err(mlua::Error::external("mesh.socket_request requires an absolute path"));
            }
            let request = request.as_bytes().to_vec();
            let timeout = resources.child_process_timeout();
            let limit = resources.output_limit() as usize;
            owner.spawn(lua, resources.clone(), move || {
                let reply = host_sources::socket_request(&path, &request, timeout, limit);
                Ok(serde_json::json!({ "success": reply.success, "response": reply.response, "error": reply.error }))
            })
        })?;
        mesh.set(
            "socket_request",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;
        Ok(())
    }

    fn install_http_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let granted = self.capabilities.contains("net.http");
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let cache = super::http::cache_root(&self.module_id);
        let blocking = self.lua_ref()?.create_function(move |lua, spec: Table| {
            require_started(&started)?;
            if !granted {
                return Err(mlua::Error::runtime("missing capability net.http"));
            }
            let spec = lua.from_value::<super::http::Request>(LuaValue::Table(spec))?;
            spec.validate().map_err(mlua::Error::runtime)?;
            let value = {
                let _pause = resources.pause_frame_clock();
                super::http::request(spec, resources.output_limit() as usize, &cache)
            };
            let bytes = resources
                .validate_json(&value, "HTTP reply")
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            resources
                .reserve_output(bytes)
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let cache = super::http::cache_root(&self.module_id);
        let start = self.lua_ref()?.create_function(move |lua, spec: Table| {
            require_started(&started)?;
            if !granted {
                return Err(mlua::Error::runtime("missing capability net.http"));
            }
            let spec = lua.from_value::<super::http::Request>(LuaValue::Table(spec))?;
            spec.validate().map_err(mlua::Error::runtime)?;
            let limit = resources.output_limit() as usize;
            let cache = cache.clone();
            owner.spawn(lua, resources.clone(), move || {
                Ok(super::http::request(spec, limit, &cache))
            })
        })?;
        mesh.set(
            "http_request",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )
    }

    fn install_file_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let grants = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Read);
        let start_grants = grants.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.read_file")?;
            if !grants.permits(&path) {
                return Err(mlua::Error::external(format!("missing capability fs.read:{path}")));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                super::task_io::read_file(&path, resources.output_limit() as usize)
            };
            let bytes = resources
                .validate_json(&value, "file reply")
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            resources
                .reserve_output(bytes)
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.read_file")?;
            if !start_grants.permits(&path) {
                return Err(mlua::Error::external(format!("missing capability fs.read:{path}")));
            }
            let limit = resources.output_limit() as usize;
            // Kernel pseudo-files are answered from memory, so a worker
            // thread and a task suspension cost more than the read itself.
            if path.starts_with("/proc/") || path.starts_with("/sys/") {
                let value = super::task_io::read_file(&path, limit);
                return super::task_io::TaskIo::ready(lua, value, resources.clone());
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(super::task_io::read_file(&path, limit))
            })
        })?;
        mesh.set(
            "read_file",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;

        let write_grants = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Write);
        let broad_write = self.capabilities.contains("fs.write");
        let can_write = move |path: &str| broad_write || write_grants.permits(path);

        let check = can_write.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(
            move |lua, (path, content): (String, mlua::String)| {
                require_started(&started)?;
                let path = expand_home_path(&path, "mesh.write_file")?;
                if !check(&path) {
                    return Err(mlua::Error::external(format!(
                        "missing capability fs.write:{path}"
                    )));
                }
                let content = content.as_bytes().to_vec();
                let value = {
                    let _pause = resources.pause_frame_clock();
                    super::task_io::write_file(&path, &content)
                };
                lua.to_value(&value)
            },
        )?;
        let check = can_write.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(
            move |lua, (path, content): (String, mlua::String)| {
                require_started(&started)?;
                let path = expand_home_path(&path, "mesh.write_file")?;
                if !check(&path) {
                    return Err(mlua::Error::external(format!(
                        "missing capability fs.write:{path}"
                    )));
                }
                let content = content.as_bytes().to_vec();
                owner.spawn(lua, resources.clone(), move || {
                    Ok(super::task_io::write_file(&path, &content))
                })
            },
        )?;
        mesh.set(
            "write_file",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;

        let check = can_write.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.remove_file")?;
            if !check(&path) {
                return Err(mlua::Error::external(format!(
                    "missing capability fs.write:{path}"
                )));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                super::task_io::remove_file(&path)
            };
            lua.to_value(&value)
        })?;
        let check = can_write;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.remove_file")?;
            if !check(&path) {
                return Err(mlua::Error::external(format!(
                    "missing capability fs.write:{path}"
                )));
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(super::task_io::remove_file(&path))
            })
        })?;
        mesh.set(
            "remove_file",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;

        let list_grants = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Read);
        let list_start_grants = list_grants.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.list_dir")?;
            if !list_grants.permits(&path) {
                return Err(mlua::Error::external(format!("missing capability fs.read:{path}")));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                super::task_io::list_dir(&path)
            };
            let bytes = resources
                .validate_json(&value, "list_dir reply")
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            resources
                .reserve_output(bytes)
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.list_dir")?;
            if !list_start_grants.permits(&path) {
                return Err(mlua::Error::external(format!("missing capability fs.read:{path}")));
            }
            owner.spawn(lua, resources.clone(), move || {
                Ok(super::task_io::list_dir(&path))
            })
        })?;
        mesh.set(
            "list_dir",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;

        let stat_grants = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Read);
        let stat_start_grants = stat_grants.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.stat")?;
            if !stat_grants.permits(&path) {
                return Err(mlua::Error::external(format!("missing capability fs.read:{path}")));
            }
            let value = {
                let _pause = resources.pause_frame_clock();
                super::task_io::stat(&path)
            };
            lua.to_value(&value)
        })?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(move |lua, path: String| {
            require_started(&started)?;
            let path = expand_home_path(&path, "mesh.stat")?;
            if !stat_start_grants.permits(&path) {
                return Err(mlua::Error::external(format!("missing capability fs.read:{path}")));
            }
            owner.spawn(lua, resources.clone(), move || Ok(super::task_io::stat(&path)))
        })?;
        mesh.set(
            "stat",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )?;

        let thumb_read = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Read);
        let thumb_write = path_grants(&self.capabilities, mesh_core_capability::FsAccess::Write);
        let thumb_start_read = thumb_read.clone();
        let thumb_start_write = thumb_write.clone();
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let blocking = self.lua_ref()?.create_function(
            move |lua, (src_path, dst_path, max_w, max_h): (String, String, u32, u32)| {
                require_started(&started)?;
                let src_path = expand_home_path(&src_path, "mesh.image_thumbnail")?;
                let dst_path = expand_home_path(&dst_path, "mesh.image_thumbnail")?;
                if !thumb_read.permits(&src_path) {
                    return Err(mlua::Error::external(format!(
                        "missing capability fs.read:{src_path}"
                    )));
                }
                if !thumb_write.permits(&dst_path) {
                    return Err(mlua::Error::external(format!(
                        "missing capability fs.write:{dst_path}"
                    )));
                }
                let value = {
                    let _pause = resources.pause_frame_clock();
                    super::task_io::image_thumbnail(&src_path, &dst_path, max_w, max_h)
                };
                let bytes = resources
                    .validate_json(&value, "image_thumbnail reply")
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                resources
                    .reserve_output(bytes)
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                lua.to_value(&value)
            },
        )?;
        let resources = self.policy.budget();
        let started = Arc::clone(&self.host_side_effects_enabled);
        let owner = Arc::clone(&self.task_io);
        let start = self.lua_ref()?.create_function(
            move |lua, (src_path, dst_path, max_w, max_h): (String, String, u32, u32)| {
                require_started(&started)?;
                let src_path = expand_home_path(&src_path, "mesh.image_thumbnail")?;
                let dst_path = expand_home_path(&dst_path, "mesh.image_thumbnail")?;
                if !thumb_start_read.permits(&src_path) {
                    return Err(mlua::Error::external(format!(
                        "missing capability fs.read:{src_path}"
                    )));
                }
                if !thumb_start_write.permits(&dst_path) {
                    return Err(mlua::Error::external(format!(
                        "missing capability fs.write:{dst_path}"
                    )));
                }
                owner.spawn(lua, resources.clone(), move || {
                    Ok(super::task_io::image_thumbnail(&src_path, &dst_path, max_w, max_h))
                })
            },
        )?;
        mesh.set(
            "image_thumbnail",
            super::task_io::yielding_host_function(self.lua_ref()?, blocking, start)?,
        )
    }

    fn install_paths_and_env_api(&self, mesh: &Table) -> mlua::Result<()> {
        let lua = self.lua_ref()?;
        let paths = lua.create_table()?;
        let home = std::env::var("HOME").ok().filter(|v| !v.is_empty());
        let xdg = |var: &str, fallback: &str| -> Option<String> {
            std::env::var(var)
                .ok()
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    home.as_ref()
                        .map(|h| format!("{}/{fallback}", h.trim_end_matches('/')))
                })
        };
        paths.set("home", home.clone())?;
        paths.set("config", xdg("XDG_CONFIG_HOME", ".config"))?;
        paths.set("data", xdg("XDG_DATA_HOME", ".local/share"))?;
        paths.set("cache", xdg("XDG_CACHE_HOME", ".cache"))?;
        paths.set(
            "runtime",
            std::env::var("XDG_RUNTIME_DIR").ok().filter(|v| !v.is_empty()),
        )?;
        mesh.set("paths", paths)?;

        let env_grants: HashSet<String> = self
            .capabilities
            .iter()
            .filter_map(|id| mesh_core_capability::parse_env_read_capability(id))
            .map(str::to_string)
            .collect();
        mesh.set(
            "env",
            lua.create_function(move |_, name: String| {
                if !env_grants.contains(&name) {
                    return Err(mlua::Error::external(format!(
                        "missing capability env.read:{name}"
                    )));
                }
                Ok(std::env::var(&name).ok())
            })?,
        )?;

        let clock = lua.create_table()?;
        clock.set(
            "monotonic_ms",
            lua.create_function(|_, ()| {
                let mut ts = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                // SAFETY: `ts` is a valid out-pointer for `clock_gettime`.
                let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
                if rc != 0 {
                    return Err(mlua::Error::external(std::io::Error::last_os_error()));
                }
                let ms = (ts.tv_sec as i64)
                    .saturating_mul(1000)
                    .saturating_add((ts.tv_nsec as i64) / 1_000_000);
                Ok(ms)
            })?,
        )?;
        mesh.set("clock", clock)?;
        Ok(())
    }

    fn install_config_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let settings = self.settings.clone();
        let resources = self.policy.budget();
        mesh.set(
            "config",
            self.lua_ref()?.create_function(move |lua, ()| {
                let settings = settings.borrow().clone();
                let output_bytes = mesh_core_runtime::json_encoded_len(&settings);
                resources
                    .reserve_output(output_bytes)
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                lua.to_value(&settings)
            })?,
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn blob_owner(&self) -> &BlobOwner {
        &self.blobs
    }

    fn install_blob_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let lua = self.lua_ref()?;
        let blob = lua.create_table()?;
        let blobs = Arc::clone(&self.blobs);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        blob.set(
            "put",
            lua.create_function(
                move |_lua, (bytes, mime, meta): (LuaValue, String, Option<Table>)| {
                    require_started(&host_side_effects_enabled)?;
                    let meta = match meta {
                        Some(meta) => BlobMeta {
                            width: meta.get("width")?,
                            height: meta.get("height")?,
                            stride: meta.get("stride")?,
                        },
                        None => BlobMeta::default(),
                    };
                    let format =
                        BlobFormat::from_mime(&mime, meta).map_err(mlua::Error::external)?;
                    let handle = match host_blob_record(&bytes)? {
                        Some(handle) => blobs.retype(&handle, format),
                        None => blobs.put(format, blob_bytes(bytes)?),
                    }
                    .map_err(mlua::Error::external)?;
                    Ok(handle.to_string())
                },
            )?,
        )?;
        mesh.set("blob", blob)
    }

    fn install_frame_api(&self, mesh: &Table) -> mlua::Result<()> {
        let lua = self.lua_ref()?;
        let frame = lua.create_table()?;
        let frames = Arc::clone(&self.frames);
        let enabled = Arc::clone(&self.host_side_effects_enabled);
        frame.set(
            "publish",
            lua.create_function(
                move |_, (name, rgba, width, height): (String, LuaValue, u32, u32)| {
                    require_started(&enabled)?;
                    frames
                        .publish(&name, width, height, blob_bytes(rgba)?)
                        .map(|handle| handle.to_string())
                        .map_err(mlua::Error::external)
                },
            )?,
        )?;
        let frames = Arc::clone(&self.frames);
        let enabled = Arc::clone(&self.host_side_effects_enabled);
        frame.set(
            "close",
            lua.create_function(move |_, name: String| {
                require_started(&enabled)?;
                Ok(frames.close(&name))
            })?,
        )?;
        mesh.set("frame", frame)
    }

    fn install_log_api(&mut self, mesh: &Table) -> mlua::Result<()> {
        let log = self.lua_ref()?.create_table()?;
        let module_id = self.module_id.clone();
        let resources = self.policy.budget();
        let resources_for_call = resources.clone();
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        let call_log = self.lua_ref()?.create_function(
            move |_lua, (_self, level, message): (mlua::Table, String, String)| {
                require_started(&host_side_effects_enabled)?;
                resources_for_call
                    .reserve_output(message.len())
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                log_message(&module_id, &level, &message);
                Ok(())
            },
        )?;
        let log_meta = self.lua_ref()?.create_table()?;
        log_meta.set("__call", call_log)?;
        log.set_metatable(Some(log_meta))?;

        let module_id = self.module_id.clone();
        for (name, level) in [
            ("info", "info"),
            ("warn", "warn"),
            ("warning", "warning"),
            ("error", "error"),
            ("debug", "debug"),
        ] {
            let module_id = module_id.clone();
            let resources_for_level = resources.clone();
            let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
            log.set(
                name,
                self.lua_ref()?
                    .create_function(move |_lua, message: String| {
                        require_started(&host_side_effects_enabled)?;
                        resources_for_level
                            .reserve_output(message.len())
                            .map_err(|error| mlua::Error::external(error.to_string()))?;
                        log_message(&module_id, level, &message);
                        Ok(())
                    })?,
            )?;
        }

        mesh.set("log", log)?;
        Ok(())
    }

    fn reset_for_call(&mut self, payload: JsonValue) {
        self.discard_cancelled_publications();
        let mut runtime = self.runtime.lock().unwrap();
        runtime.pending_emit = None;
        let event_count = runtime.pending_events.len();
        let event_bytes = runtime
            .pending_events
            .iter()
            .map(BackendScriptEvent::queued_output_bytes)
            .sum();
        runtime.pending_events.clear();
        drop(runtime);
        self.policy.budget().release_event(event_count);
        release_side_effect(&self.policy.budget(), event_count, event_bytes);
        let mut runtime = self.runtime.lock().unwrap();
        runtime.current_payload = payload;
    }

    fn take_pending_emit(&self) -> Option<BackendState> {
        self.runtime.lock().unwrap().pending_emit.take()
    }

    fn current_self_table(&mut self) -> mlua::Result<mlua::Table> {
        if let Some(table) = &self.cached_self_table {
            return Ok(table.clone());
        }
        let current_self = self.lua_ref()?.create_table()?;
        let meta = self.lua_ref()?.create_table()?;
        meta.set("module_id", self.module_id.as_str())?;
        meta.set("provider_id", self.module_id.as_str())?;
        meta.set("kind", "backend")?;
        meta.set("instance_id", self.module_id.as_str())?;
        meta.set("diagnostics_id", self.module_id.as_str())?;
        current_self.set("meta", meta)?;
        let runtime_for_storage_diagnostics = Arc::clone(&self.runtime);
        let storage_arc = Arc::clone(&self.storage);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        let storage_resources = self.policy.budget();
        let charged_storage_bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let storage = create_lua_storage_table_with_write_guard_and_charge(
            self.lua_ref()?,
            storage_arc,
            Arc::new(move |reason| {
                runtime_for_storage_diagnostics
                    .lock()
                    .unwrap()
                    .storage_diagnostics
                    .push(reason);
            }),
            Arc::new(|_key| {}),
            Arc::new(|_key| {}),
            Arc::new(move || require_started(&host_side_effects_enabled)),
            Arc::new(move |bytes| {
                let next = bytes as u64;
                let previous = charged_storage_bytes.load(Ordering::Acquire);
                storage_resources
                    .recharge_storage(previous, next)
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                charged_storage_bytes.store(next, Ordering::Release);
                Ok(())
            }),
        )?;
        current_self.set("storage", storage)?;
        let refresh_notify = Arc::clone(&self.refresh_notify);
        let scheduled_refresh_at = Arc::clone(&self.scheduled_refresh_at);
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        current_self.set(
            "schedule_refresh",
            self.lua_ref()?.create_function(
                move |_, (first, second): (LuaValue, Option<u64>)| {
                    require_started(&host_side_effects_enabled)?;
                    let delay_ms = match (first, second) {
                        (_, Some(ms)) => ms,
                        (LuaValue::Integer(ms), None) => ms.max(0) as u64,
                        (LuaValue::Number(ms), None) => ms.max(0.0) as u64,
                        _ => {
                            return Err(mlua::Error::runtime(
                                "self:schedule_refresh(delay_ms) requires a number",
                            ));
                        }
                    };
                    let deadline = tokio::time::Instant::now()
                        + std::time::Duration::from_millis(delay_ms);
                    *scheduled_refresh_at.lock().unwrap() = Some(deadline);
                    refresh_notify.notify_one();
                    Ok(())
                },
            )?,
        )?;
        let runtime = Arc::clone(&self.runtime);
        let resources = self.policy.budget();
        let generation = self.generation;
        let backend_identity = Arc::clone(&self.backend_identity);
        let self_events_meta = self.lua_ref()?.create_table()?;
        let event_registry = self.event_registry.clone();
        let host_side_effects_enabled = Arc::clone(&self.host_side_effects_enabled);
        self_events_meta.set(
            "__index",
            self.lua_ref()?
                .create_function(move |lua, (table, key): (Table, String)| {
                    if key == "meta" {
                        return table.get::<LuaValue>("meta");
                    }
                    if !is_named_event_channel(&key) {
                        return Ok(LuaValue::Nil);
                    }
                    let channel = create_backend_event_channel(
                        lua,
                        &key,
                        Arc::clone(&runtime),
                        resources.clone(),
                        event_registry.clone(),
                        generation,
                        Arc::clone(&backend_identity),
                        Arc::clone(&host_side_effects_enabled),
                    )?;
                    table.set(key.as_str(), channel.clone())?;
                    Ok(LuaValue::Table(channel))
                })?,
        )?;
        current_self.set_metatable(Some(self_events_meta))?;
        self.cached_self_table = Some(current_self.clone());
        Ok(current_self)
    }
}

impl Drop for BackendScriptContext {
    fn drop(&mut self) {
        // A cancelled or panicking backend future cannot await the authored
        // stop hook, but Rust-owned resources must still be reclaimed. The
        // normal lifecycle guard calls call_stop() first; both operations are
        // intentionally idempotent.
        self.task_io.close();
        self.frames.clear();
        self.clear_tasks();
        self.kill_streams();
        self.shutdown_exec();
        self.flush_storage();
        drop(self.drain_events());
    }
}

/// The handle in a `{ blob = handle }` record, the form a host gives bytes it
/// registered on the provider's behalf.
fn host_blob_record(value: &LuaValue) -> mlua::Result<Option<String>> {
    match value {
        LuaValue::Table(table) => table.raw_get::<Option<String>>("blob"),
        _ => Ok(None),
    }
}

/// Blob bytes from a Luau string, a buffer, or an array of byte values (the
/// shape D-Bus `ay` decodes to).
fn blob_bytes(value: LuaValue) -> mlua::Result<Vec<u8>> {
    let too_large = || mlua::Error::runtime(format!("blob exceeds {MAX_BLOB_BYTES} bytes"));
    match value {
        LuaValue::String(text) if text.as_bytes().len() <= MAX_BLOB_BYTES => {
            Ok(text.as_bytes().to_vec())
        }
        LuaValue::Buffer(buffer) if buffer.len() <= MAX_BLOB_BYTES => Ok(buffer.to_vec()),
        LuaValue::String(_) | LuaValue::Buffer(_) => Err(too_large()),
        LuaValue::Table(table) => {
            let len = table.raw_len();
            if len > MAX_BLOB_BYTES {
                return Err(too_large());
            }
            let mut bytes = Vec::with_capacity(len);
            for index in 1..=len {
                match table.raw_get::<LuaValue>(index)? {
                    LuaValue::Integer(byte) if (0..=255).contains(&byte) => bytes.push(byte as u8),
                    LuaValue::Number(byte) if byte.fract() == 0.0 && (0.0..=255.0).contains(&byte) => {
                        bytes.push(byte as u8)
                    }
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "blob byte {index} must be an integer in 0..=255, got {}",
                            other.type_name()
                        )));
                    }
                }
            }
            Ok(bytes)
        }
        other => Err(mlua::Error::runtime(format!(
            "blob bytes must be a string, buffer or byte array, got {}",
            other.type_name()
        ))),
    }
}

fn is_reserved_backend_hook(name: &str) -> bool {
    matches!(name, "init" | "start" | "stop")
}

fn stream_status_name(status: &StreamStatus) -> &'static str {
    match status {
        StreamStatus::Starting => "starting",
        StreamStatus::Running => "running",
        StreamStatus::Eof => "eof",
        StreamStatus::Stopping => "stopping",
        StreamStatus::Failed { .. } => "failed",
        StreamStatus::Exited(_) => "exited",
    }
}

fn stream_handle_table(lua: &Lua, stream: &StreamHandle) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("id", stream.id().raw())?;
    table.set("generation", stream.generation())?;
    table.set("program", stream.program())?;
    table.set(
        "args",
        lua.create_sequence_from(stream.args().iter().cloned())?,
    )?;
    table.set("status", stream_status_name(&stream.status()))?;
    Ok(table)
}

fn stream_event_table(lua: &Lua, event: &StreamEvent) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let stream = stream_handle_table(lua, &event.stream)?;
    table.set("stream", stream)?;
    match &event.kind {
        StreamEventKind::Started => table.set("type", "started")?,
        StreamEventKind::Line(line) => {
            table.set("type", "line")?;
            table.set("line", line.as_str())?;
        }
        StreamEventKind::Eof => table.set("type", "eof")?,
        StreamEventKind::Failed(message) => {
            table.set("type", "failed")?;
            table.set("error", message.as_str())?;
        }
        StreamEventKind::Exited(status) => {
            table.set("type", "exited")?;
            table.set("success", status.success)?;
            table.set("code", status.code)?;
            table.set("signal", status.signal)?;
        }
        StreamEventKind::Overflow { dropped } => {
            table.set("type", "overflow")?;
            table.set("dropped", *dropped)?;
        }
    }
    Ok(table)
}

fn create_backend_event_channel(
    lua: &Lua,
    event_name: &str,
    runtime: Arc<Mutex<BackendRuntime>>,
    resources: crate::policy::ResourceBudget,
    event_registry: Option<BackendEventRegistry>,
    generation: u64,
    backend_identity: Arc<RwLock<mesh_core_runtime::BackendIdentity>>,
    host_side_effects_enabled: Arc<AtomicBool>,
) -> mlua::Result<Table> {
    let channel = lua.create_table()?;
    let subscribers = lua.create_table()?;
    let next_subscription_id = Arc::new(AtomicU64::new(1));
    let subscribe_host_side_effects_enabled = Arc::clone(&host_side_effects_enabled);
    let subscribe_subscribers = subscribers.clone();
    channel.set(
        "subscribe",
        lua.create_function(move |lua, (_table, callback): (Table, Function)| {
            require_started(&subscribe_host_side_effects_enabled)?;
            let subscribers = subscribe_subscribers.clone();
            let id = next_subscription_id.fetch_add(1, Ordering::Relaxed);
            subscribers.raw_set(id, callback)?;
            Ok(lua.create_function(move |_lua, ()| subscribers.raw_set(id, LuaValue::Nil))?)
        })?,
    )?;
    channel.set("on", channel.get::<Function>("subscribe")?)?;

    let fire_event_name = event_name.to_string();
    let fire_registry = event_registry;
    let host_side_effects_enabled = Arc::clone(&host_side_effects_enabled);
    channel.set(
        "fire",
        lua.create_function(move |lua, (_table, payload): (Table, Option<LuaValue>)| {
            require_started(&host_side_effects_enabled)?;
            let payload = match payload {
                Some(value) => lua.from_value::<JsonValue>(value)?,
                None => JsonValue::Object(serde_json::Map::new()),
            };
            if let Some(registry) = &fire_registry {
                registry
                    .validate_payload(&fire_event_name, &payload)
                    .map_err(mlua::Error::runtime)?;
            }
            resources
                .reserve_event()
                .map_err(|error| mlua::Error::external(error.to_string()))?;
            // Size of `{"name":<name>,"payload":<payload>}` without building it.
            let output_bytes = r#"{"name":,"payload":}"#.len()
                + mesh_core_runtime::json_encoded_len(&JsonValue::from(fire_event_name.as_str()))
                + mesh_core_runtime::json_encoded_len(&payload);
            if let Err(error) = reserve_side_effect(&resources, output_bytes) {
                resources.release_event(1);
                return Err(mlua::Error::external(error));
            }
            dispatch_backend_event_subscribers(
                &subscribers,
                lua.to_value(&payload)?,
                &fire_event_name,
            );
            runtime
                .lock()
                .unwrap()
                .pending_events
                .push(BackendScriptEvent {
                    name: fire_event_name.clone(),
                    payload,
                    generation,
                    identity: *backend_identity
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                });
            Ok(())
        })?,
    )?;
    channel.set("emit", channel.get::<Function>("fire")?)?;
    Ok(channel)
}

/// Dispatch a stable snapshot of subscription IDs. A callback can close its
/// own or another subscription without creating a sequence hole that skips
/// later subscribers. Failures are reported one at a time and never prevent
/// the provider event from being queued below.
fn dispatch_backend_event_subscribers(subscribers: &Table, payload: LuaValue, event_name: &str) {
    let mut subscription_ids = match subscribers
        .pairs::<u64, Function>()
        .map(|pair| pair.map(|(id, _)| id))
        .collect::<mlua::Result<Vec<_>>>()
    {
        Ok(subscription_ids) => subscription_ids,
        Err(error) => {
            tracing::warn!(
                event = event_name,
                error = %error,
                "event subscriber iteration failed"
            );
            return;
        }
    };
    subscription_ids.sort_unstable();

    for subscription_id in subscription_ids {
        let callback = match subscribers.raw_get::<LuaValue>(subscription_id) {
            Ok(LuaValue::Function(callback)) => callback,
            Ok(_) => continue,
            Err(error) => {
                tracing::warn!(
                    event = event_name,
                    subscription_id,
                    error = %error,
                    "event subscriber lookup failed; continuing dispatch"
                );
                continue;
            }
        };
        if let Err(error) = callback.call::<()>(payload.clone()) {
            tracing::warn!(
                event = event_name,
                subscription_id,
                error = %error,
                "event subscriber callback failed; continuing dispatch"
            );
        }
    }
}

fn bounded_health_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn health_report_payload(
    module_id: &str,
    state: &str,
    reason: Option<String>,
    details: Option<Table>,
) -> mlua::Result<JsonValue> {
    let mut fix_suggestion = None;
    let mut features = Vec::new();
    let mut recoverable = true;
    if let Some(details) = details {
        for pair in details.pairs::<String, LuaValue>() {
            let (key, value) = pair?;
            match (key.as_str(), value) {
                ("fix_suggestion", LuaValue::String(text)) => {
                    fix_suggestion =
                        Some(bounded_health_text(&text.to_str()?, MAX_HEALTH_TEXT_BYTES));
                }
                ("features", LuaValue::Table(list)) => {
                    for feature in list.sequence_values::<String>() {
                        if features.len() == MAX_HEALTH_FEATURES {
                            break;
                        }
                        features.push(bounded_health_text(&feature?, MAX_HEALTH_FEATURE_BYTES));
                    }
                }
                ("recoverable", LuaValue::Boolean(value)) => recoverable = value,
                ("fix_suggestion" | "features" | "recoverable", _) => {
                    return Err(mlua::Error::runtime(format!(
                        "mesh.diagnostics.{state}: detail '{key}' has the wrong type"
                    )));
                }
                _ => {
                    return Err(mlua::Error::runtime(format!(
                        "mesh.diagnostics.{state}: unknown detail '{key}'; expected fix_suggestion, features or recoverable"
                    )));
                }
            }
        }
    }
    Ok(serde_json::json!({
        "module_id": module_id,
        "state": state,
        "reason": reason.map(|reason| bounded_health_text(&reason, MAX_HEALTH_TEXT_BYTES)),
        "fix_suggestion": fix_suggestion,
        "degraded_features": features,
        "recoverable": recoverable,
    }))
}

#[allow(clippy::too_many_arguments)]
fn install_health_report_api(
    lua: &Lua,
    mesh: &Table,
    module_id: String,
    runtime: Arc<Mutex<BackendRuntime>>,
    resources: crate::policy::ResourceBudget,
    generation: u64,
    backend_identity: Arc<RwLock<mesh_core_runtime::BackendIdentity>>,
    host_side_effects_enabled: Arc<AtomicBool>,
) -> mlua::Result<()> {
    let diagnostics = lua.create_table()?;
    for state in ["healthy", "degraded", "unavailable"] {
        let module_id = module_id.clone();
        let runtime = Arc::clone(&runtime);
        let resources = resources.clone();
        let backend_identity = Arc::clone(&backend_identity);
        let host_side_effects_enabled = Arc::clone(&host_side_effects_enabled);
        diagnostics.set(
            state,
            lua.create_function(
                move |_lua, (reason, details): (Option<String>, Option<Table>)| {
                    require_started(&host_side_effects_enabled)?;
                    let reason = reason.filter(|reason| !reason.trim().is_empty());
                    if state == "healthy" {
                        if reason.is_some() || details.is_some() {
                            return Err(mlua::Error::runtime(
                                "mesh.diagnostics.healthy takes no arguments",
                            ));
                        }
                    } else if reason.is_none() {
                        return Err(mlua::Error::runtime(format!(
                            "mesh.diagnostics.{state} expects a reason"
                        )));
                    }
                    let payload = health_report_payload(&module_id, state, reason, details)?;
                    let mut runtime = runtime.lock().unwrap();
                    // Only the newest queued report matters, and replacing it
                    // keeps a provider that reports in a loop inside its
                    // event budget.
                    if let Some(queued) = runtime
                        .pending_events
                        .iter_mut()
                        .rev()
                        .find(|event| event.name == HEALTH_REPORT_EVENT)
                    {
                        let replacement = BackendScriptEvent {
                            payload,
                            ..queued.clone()
                        };
                        resources.release_queued_output(queued.queued_output_bytes());
                        if let Err(error) =
                            resources.reserve_queued_output(replacement.queued_output_bytes())
                        {
                            // The queued report keeps its place and its charge.
                            let _ = resources.reserve_queued_output(queued.queued_output_bytes());
                            return Err(mlua::Error::external(error.to_string()));
                        }
                        *queued = replacement;
                        return Ok(());
                    }
                    resources
                        .reserve_event()
                        .map_err(|error| mlua::Error::external(error.to_string()))?;
                    let output_bytes = BackendScriptEvent {
                        name: HEALTH_REPORT_EVENT.to_string(),
                        payload: payload.clone(),
                        generation,
                        identity: mesh_core_runtime::BackendIdentity::default(),
                    }
                    .queued_output_bytes();
                    if let Err(error) = reserve_side_effect(&resources, output_bytes) {
                        resources.release_event(1);
                        return Err(mlua::Error::external(error));
                    }
                    runtime.pending_events.push(BackendScriptEvent {
                        name: HEALTH_REPORT_EVENT.to_string(),
                        payload,
                        generation,
                        identity: *backend_identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()),
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    mesh.set("diagnostics", diagnostics)
}

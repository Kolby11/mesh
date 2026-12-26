//! Luau scripting bridge for MESH.
//!
//! This crate embeds Luau and injects host APIs for frontend component scripts
//! and backend service scripts. `mesh-core-backend` owns backend polling and
//! command orchestration on top of [`BackendScriptContext`].
//!
//! Scripts run through `mlua` in Luau mode with no source preprocessing. A
//! frontend component's public globals are its reactive state, read back into
//! [`ScriptState`] after each callback; `effect` and `computed` rerun when what
//! they read changes. A provider publishes its `state` global. Interfaces are
//! resolved with `require("mesh.<interface>@<range>")`, and reading a field of
//! the returned proxy subscribes the component to it.

pub mod backend;
pub mod clock;
pub mod context;
mod event_fields;
pub mod host_api;
mod json;
pub mod operation;
pub(crate) mod policy;
pub mod pool;
pub mod session;
pub mod storage;
mod util;

pub use backend::{
    BackendCommandArgument, BackendCommandRegistry, BackendCommandRun, BackendCommandSpec,
    BackendEventRegistry, BackendEventSpec, BackendScriptContext, BackendScriptError,
    BackendScriptEvent, BackendState, BackendTaskRun, HEALTH_REPORT_EVENT, ServiceObservation, StreamEvent,
    StreamEventKind,
    StreamExitStatus, StreamHandle, StreamId, StreamLine, StreamState, StreamStatus,
};
pub use context::{
    ContextBudgetCounters, ElementAction, LocaleBoundState, LuauLibraries, PublishedEvent,
    ScriptContext, ScriptDiagnostic, ScriptDiagnosticCategory, ScriptError, ScriptInterfaceImport,
    ScriptOrigin, ScriptState, SurfaceVm, observation_item_hash, service_observation_revision,
    task_schedule_revision,
};
pub use operation::{OperationRegistry, OperationRejection, ShellOperation};
pub use session::{
    ResourceBroker, ResourceKind, ResourceLease, ResourceLimit, RuntimeHost, RuntimeLifecycle,
    RuntimeLifecycleState, RuntimeRealm, RuntimeSession, RuntimeSessionConfig, RuntimeSessionError,
};

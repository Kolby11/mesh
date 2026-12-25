pub mod backend;
pub mod clock;
/// Luau scripting bridge for MESH.
///
/// This crate embeds Luau and injects host APIs for frontend component scripts
/// and backend service scripts. `mesh-core-backend` owns backend polling and command
/// orchestration on top of `BackendScriptContext`.
///
/// **Separation enforcement**:
/// - `mesh-core-elements` cannot import `mesh-core-service`
/// - the shell render stack cannot import `mesh-core-service`
/// - Frontend rendering goes through `mesh-core-render`
/// - Backend polling and command routing goes through `mesh-core-backend`
///
/// Both frontend and backend scripts run through `mlua` in Luau mode with
/// no source preprocessing. Reactive state is tracked via `mesh.state.set`,
/// and service bindings / subscriptions are registered at runtime via
/// `mesh.service.bind` and `mesh.service.on`.
pub mod context;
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
    BackendScriptEvent, BackendState, BackendTaskRun, HEALTH_REPORT_EVENT, StreamEvent,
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

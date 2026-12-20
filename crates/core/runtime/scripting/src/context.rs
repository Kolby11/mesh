use std::sync::atomic::{AtomicU64, Ordering};

static OBSERVATION_REVISION: AtomicU64 = AtomicU64::new(0);

/// A process-wide invalidation hint for cached service fingerprints. A new
/// revision can belong to another context or a temporary expression scope.
pub fn service_observation_revision() -> u64 {
    OBSERVATION_REVISION.load(Ordering::Acquire)
}

fn observations_changed() {
    OBSERVATION_REVISION.fetch_add(1, Ordering::Release);
}

mod element_ref;
mod errors;
mod lookup;
mod proxy;
mod runtime;
mod state;

pub use crate::policy::ContextBudgetCounters;
pub use element_ref::ElementAction;
pub use errors::{
    PublishedEvent, ScriptDiagnostic, ScriptDiagnosticCategory, ScriptError, ScriptInterfaceImport,
    ScriptOrigin, ServiceCallCompletion,
};
pub(crate) use errors::{ServiceCallCompletions, SharedServiceCallCompletions};
pub(crate) use runtime::tasks;
pub use runtime::{
    LuauLibraries, ScriptContext, SurfaceVm, observation_item_hash, task_schedule_revision,
};
pub use state::{LocaleBoundState, ScriptState};

#[cfg(test)]
mod tests;

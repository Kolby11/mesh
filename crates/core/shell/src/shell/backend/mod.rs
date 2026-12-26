#[cfg(test)]
use super::*;

mod candidates;
mod lifecycle;
pub(super) mod ingress;
mod spawn;
mod supervision;
#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
pub(in crate::shell) use candidates::backend_launch_candidates_from_graph;
pub(in crate::shell) use candidates::backend_launch_candidates_from_graph_with_capabilities;
pub(in crate::shell) use candidates::launch_candidate_for_provider_with_capabilities;
pub(in crate::shell) use supervision::{BackendRespawnContext, BackendSupervisionState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) enum BackendRuntimeStatus {
    NoActiveProvider,
    UnmetBackendRequirement,
    OptionalBackendUnavailable,
    OptionalBackendInactive,
    InvalidManifest,
    MissingCapability,
    MissingEntrypoint,
    MissingBinary,
    InitFailed,
    Running,
    CallbackFailed,
    Failed,
    Stopped,
    /// Benched by the supervisor for this session after exhausting restarts.
    Quarantined,
}

impl BackendRuntimeStatus {
    pub(in crate::shell) fn as_str(self) -> &'static str {
        match self {
            Self::NoActiveProvider => "no_active_provider",
            Self::UnmetBackendRequirement => "unmet_backend_requirement",
            Self::OptionalBackendUnavailable => "optional_backend_unavailable",
            Self::OptionalBackendInactive => "optional_backend_inactive",
            Self::InvalidManifest => "invalid_manifest",
            Self::MissingCapability => "missing_capability",
            Self::MissingEntrypoint => "missing_entrypoint",
            Self::MissingBinary => "missing_binary",
            Self::InitFailed => "init_failed",
            Self::Running => "running",
            Self::CallbackFailed => "callback_failed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Quarantined => "quarantined",
        }
    }

    pub(in crate::shell) fn from_str(status: &str) -> Self {
        match status {
            "no_active_provider" => Self::NoActiveProvider,
            "unmet_backend_requirement" => Self::UnmetBackendRequirement,
            "optional_backend_unavailable" => Self::OptionalBackendUnavailable,
            "optional_backend_inactive" => Self::OptionalBackendInactive,
            "invalid_manifest" => Self::InvalidManifest,
            "missing_capability" => Self::MissingCapability,
            "missing_entrypoint" => Self::MissingEntrypoint,
            "missing_binary" => Self::MissingBinary,
            "init_failed" => Self::InitFailed,
            "running" => Self::Running,
            "callback_failed" => Self::CallbackFailed,
            "stopped" => Self::Stopped,
            "quarantined" => Self::Quarantined,
            _ => Self::Failed,
        }
    }

    pub(in crate::shell) fn rejects_provider_messages(self) -> bool {
        matches!(
            self,
            Self::NoActiveProvider
                | Self::UnmetBackendRequirement
                | Self::OptionalBackendUnavailable
                | Self::OptionalBackendInactive
                | Self::InvalidManifest
                | Self::MissingCapability
                | Self::MissingEntrypoint
                | Self::MissingBinary
                | Self::InitFailed
                | Self::Failed
                | Self::Stopped
                | Self::Quarantined
        )
    }
}

#[derive(Debug, Clone)]
pub(in crate::shell) struct BackendRuntimeStatusEntry {
    pub(in crate::shell) interface: String,
    pub(in crate::shell) provider_id: String,
    pub(in crate::shell) status: BackendRuntimeStatus,
    pub(in crate::shell) message: String,
    pub(in crate::shell) identity: mesh_core_backend::BackendIdentity,
    /// Cumulative number of failure-category status updates recorded for this entry.
    pub(in crate::shell) failure_count: u64,
}

#[derive(Debug, Clone)]
pub(in crate::shell) struct BackendLaunchCandidate {
    pub(in crate::shell) module_id: String,
    pub(in crate::shell) interface: String,
    pub(in crate::shell) service_name: String,
    #[cfg(test)]
    pub(in crate::shell) entrypoint_path: PathBuf,
    pub(in crate::shell) script_source: String,
    /// `<module id>/<entrypoint>`, the chunk name backend errors show.
    pub(in crate::shell) script_name: String,
    pub(in crate::shell) capabilities: mesh_core_capability::CapabilitySet,
    pub(in crate::shell) settings: serde_json::Value,
    pub(in crate::shell) command_registry: Option<mesh_core_scripting::BackendCommandRegistry>,
    pub(in crate::shell) event_registry: Option<mesh_core_scripting::BackendEventRegistry>,
    pub(in crate::shell) demand: mesh_core_module::manifest::ProviderDemand,
    /// Interfaces whose state and events reach `on_service_event`.
    pub(in crate::shell) observes: Vec<super::observation::ObservedInterface>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BackendLifecycleStatusRecord {
    pub(super) interface: String,
    pub(super) provider_id: Option<String>,
    pub(super) status: &'static str,
    pub(super) message: String,
}

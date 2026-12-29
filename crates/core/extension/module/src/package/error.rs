use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleManifestDiagnosticSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleManifestDiagnostic {
    pub severity: ModuleManifestDiagnosticSeverity,
    pub path: PathBuf,
    pub module_id: Option<String>,
    pub field_path: Option<String>,
    pub message: String,
    pub suggested_action: String,
}

impl ModuleManifestDiagnostic {
    pub fn warning(
        path: impl Into<PathBuf>,
        module_id: Option<String>,
        field_path: Option<String>,
        message: impl Into<String>,
        suggested_action: impl Into<String>,
    ) -> Self {
        Self {
            severity: ModuleManifestDiagnosticSeverity::Warning,
            path: path.into(),
            module_id,
            field_path,
            message: message.into(),
            suggested_action: suggested_action.into(),
        }
    }

    pub fn error(
        path: impl Into<PathBuf>,
        module_id: Option<String>,
        field_path: Option<String>,
        message: impl Into<String>,
        suggested_action: impl Into<String>,
    ) -> Self {
        Self {
            severity: ModuleManifestDiagnosticSeverity::Error,
            path: path.into(),
            module_id,
            field_path,
            message: message.into(),
            suggested_action: suggested_action.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ModuleManifestError {
    #[error("failed to read module manifest {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("failed to parse module manifest {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },

    #[error("invalid MESH_HOME: {0}")]
    InvalidMeshHome(String),

    #[error("profile revision exhausted at {current}")]
    RevisionExhausted { current: u64 },

    #[error("invalid module manifest: {0}")]
    Validation(String),

    /// A profile, host or `extends` chain names a composition the graph does
    /// not hold.
    #[error("composition {module_id} is not an installed composition module")]
    MissingComposition { module_id: String },

    #[error("legacy manifest error for {path}: {message}")]
    LegacyManifest { path: PathBuf, message: String },

    /// The manifest declares a `mesh.minRuntime` above this binary's
    /// [`RUNTIME_REVISION`](super::RUNTIME_REVISION).
    #[error(
        "module {module_id} needs MESH runtime revision {required}; this MESH provides revision {available}"
    )]
    RuntimeTooOld {
        module_id: String,
        path: PathBuf,
        required: u32,
        available: u32,
    },

    #[error("module manifest diagnostic: {diagnostic:?}")]
    Diagnostic {
        diagnostic: ModuleManifestDiagnostic,
    },
}

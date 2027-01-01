//! Compatibility between a module and the MESH binary that loads it. See
//! `docs/spec/01-module-system.md` §3.5.

use super::ModuleManifestError;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Revision of the module-facing runtime: manifest fields, elements, `.mesh`
/// syntax, host APIs and core-provided interfaces.
///
/// Raise it by one in the commit that adds something a module can depend on.
/// A module that uses the addition declares the new value as
/// `mesh.minRuntime`, and binaries built before that commit hold the module
/// back instead of running it. The package version cannot serve here: it
/// stays the same across source rebuilds.
pub const RUNTIME_REVISION: u32 = 12;

/// What a graph did with a module whose manifest needs a newer runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeHold {
    /// The version the previous graph loaded stays in the graph.
    Held,
    /// No earlier version was loaded, so the module is left out.
    Excluded,
}

/// A module on disk that this binary must not activate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeIncompatibility {
    pub module_id: String,
    /// The manifest that declares the requirement.
    pub manifest_path: PathBuf,
    pub required_revision: u32,
    pub hold: RuntimeHold,
}

impl RuntimeIncompatibility {
    pub(crate) fn status(&self) -> &'static str {
        match self.hold {
            RuntimeHold::Held => "module_runtime_held",
            RuntimeHold::Excluded => "module_runtime_incompatible",
        }
    }

    pub(crate) fn message(&self) -> String {
        let outcome = match self.hold {
            RuntimeHold::Held => "the version already loaded keeps running",
            RuntimeHold::Excluded => "it was not loaded",
        };
        format!(
            "module {} needs MESH runtime revision {}, this MESH provides revision {RUNTIME_REVISION}; {outcome}",
            self.module_id, self.required_revision
        )
    }
}

/// Reject a manifest that declares a `mesh.minRuntime` above
/// [`RUNTIME_REVISION`].
///
/// This reads the raw document before the typed parse: a manifest written for
/// a newer runtime may use fields or values this binary cannot parse, and that
/// must be reported as a runtime requirement, not as a malformed manifest.
/// Anything else, including a document that is not JSON, is left to the parser.
pub(crate) fn check_runtime_requirement(
    content: &str,
    path: &Path,
) -> Result<(), ModuleManifestError> {
    let Ok(document) = serde_json::from_str::<serde_json::Value>(content) else {
        return Ok(());
    };
    let Some(required) = document
        .get("mesh")
        .and_then(|mesh| mesh.get("minRuntime"))
        .and_then(serde_json::Value::as_u64)
    else {
        return Ok(());
    };
    let Some(module_id) = document.get("name").and_then(serde_json::Value::as_str) else {
        return Ok(());
    };
    if required <= u64::from(RUNTIME_REVISION) {
        return Ok(());
    }
    Err(ModuleManifestError::RuntimeTooOld {
        module_id: module_id.to_string(),
        path: path.to_path_buf(),
        required: u32::try_from(required).unwrap_or(u32::MAX),
        available: RUNTIME_REVISION,
    })
}

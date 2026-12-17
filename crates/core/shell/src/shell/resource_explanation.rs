use mesh_core_resources::{
    ResourceExplanationDiagnostic, ResourceExplanationSnapshot, ResourceResolutionExplanation,
};
use std::sync::{Arc, Mutex, OnceLock};

/// A committed resource explanation whose per-module icon resolutions are
/// resolved on first read. Resolving every declared icon requirement against
/// the host themes can take over a second, and only inspection reads it, so
/// resource preparation and profile switches do not wait for it.
#[derive(Clone, Default)]
pub(in crate::shell) struct ResourceExplanation {
    inner: Arc<ExplanationState>,
}

#[derive(Default)]
struct ExplanationState {
    base: ResourceExplanationSnapshot,
    icons: Option<IconExplanationInputs>,
    complete: OnceLock<ResourceExplanationSnapshot>,
}

struct IconExplanationInputs {
    registry: Mutex<mesh_core_icon::IconRegistry>,
    /// `(module, semantic name, required)`, one entry per module and name.
    requirements: Vec<(String, String, bool)>,
    /// Where the icon diagnostics go among the base diagnostics.
    diagnostics_at: usize,
}

impl ResourceExplanation {
    pub(in crate::shell) fn complete(base: ResourceExplanationSnapshot) -> Self {
        Self {
            inner: Arc::new(ExplanationState {
                base,
                icons: None,
                complete: OnceLock::new(),
            }),
        }
    }

    /// `diagnostics_at` is the index in `base.diagnostics` where the
    /// missing-icon diagnostics belong.
    pub(in crate::shell) fn with_icon_resolutions(
        base: ResourceExplanationSnapshot,
        registry: mesh_core_icon::IconRegistry,
        requirements: Vec<(String, String, bool)>,
        diagnostics_at: usize,
    ) -> Self {
        Self {
            inner: Arc::new(ExplanationState {
                base,
                icons: Some(IconExplanationInputs {
                    registry: Mutex::new(registry),
                    requirements,
                    diagnostics_at,
                }),
                complete: OnceLock::new(),
            }),
        }
    }

    /// Everything except the per-module icon resolutions and their
    /// diagnostics; never performs host lookups.
    pub(in crate::shell) fn base(&self) -> &ResourceExplanationSnapshot {
        &self.inner.base
    }

    pub(in crate::shell) fn revision(&self) -> u64 {
        self.inner.base.revision
    }

    pub(in crate::shell) fn icon_requirements(&self) -> Vec<(String, String, bool)> {
        self.inner
            .icons
            .as_ref()
            .map(|icons| icons.requirements.clone())
            .unwrap_or_default()
    }

    /// The complete explanation. The first call resolves the icon
    /// requirements; concurrent callers wait for that one resolution.
    pub(in crate::shell) fn snapshot(&self) -> &ResourceExplanationSnapshot {
        let state = &*self.inner;
        let Some(icons) = state.icons.as_ref() else {
            return &state.base;
        };
        state.complete.get_or_init(|| {
            let mut explanation = state.base.clone();
            let mut registry = icons
                .registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut diagnostics = Vec::new();
            for (module_id, semantic_name, required) in &icons.requirements {
                let resolution = registry.resolve_for_module(module_id, semantic_name, 24);
                let resolution = super::discovery::icon_resolution_explanation(
                    module_id,
                    semantic_name,
                    *required,
                    resolution,
                    true,
                );
                if let Some(diagnostic) = missing_icon_diagnostic(&resolution) {
                    diagnostics.push(diagnostic);
                }
                explanation.icons.resolutions.push(resolution);
            }
            let at = icons.diagnostics_at.min(explanation.diagnostics.len());
            explanation.diagnostics.splice(at..at, diagnostics);
            explanation
        })
    }

    /// Resolves the icon requirements on a background thread so a later
    /// [`Self::snapshot`] finds them ready.
    pub(in crate::shell) fn resolve_in_background(&self) {
        if self.inner.icons.is_none() || self.inner.complete.get().is_some() {
            return;
        }
        let explanation = self.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("mesh-resource-explain".into())
            .spawn(move || {
                explanation.snapshot();
            })
        {
            tracing::debug!("resource explanation resolves on first read: {error}");
        }
    }
}

fn missing_icon_diagnostic(
    resolution: &ResourceResolutionExplanation,
) -> Option<ResourceExplanationDiagnostic> {
    if resolution.status != "missing" {
        return None;
    }
    let required = resolution.required;
    Some(ResourceExplanationDiagnostic {
        severity: if required { "error" } else { "warning" }.into(),
        code: if required {
            "missing_required_icon"
        } else {
            "missing_optional_icon"
        }
        .into(),
        module_id: Some(resolution.module_id.clone()),
        pack_id: None,
        message: format!(
            "{} icon '{}' did not resolve in the effective resource snapshot",
            if required { "required" } else { "optional" },
            resolution.semantic_name
        ),
    })
}

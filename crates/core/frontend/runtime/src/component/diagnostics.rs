use super::*;

pub(super) fn record_localized_miss(
    diagnostics: &Option<Diagnostics>,
    resolution: &mesh_core_locale::LocalizedTextResolution,
    field_path: Option<&str>,
) -> bool {
    let Some(key) = resolution.key.as_deref() else {
        return false;
    };
    let Some(diagnostics) = diagnostics else {
        return false;
    };
    let issue_code = format!("i18n-missing:{}:{key}", resolution.owner_module_id);
    if !resolution.missing {
        return diagnostics.resolve_issue(&issue_code);
    }
    let field = resolution
        .field_path
        .as_deref()
        .or(field_path)
        .unwrap_or("runtime");
    let subject = if resolution.field_path.is_some() || field_path.is_some() {
        "missing localized manifest text"
    } else {
        "missing localized text"
    };
    diagnostics.record_issue_with_source(
        issue_code,
        mesh_core_diagnostics::DiagnosticCategory::I18n,
        mesh_core_diagnostics::IssueSeverity::Warning,
        format!(
            "{subject}: module_id='{}' field_path='{field}' key='{key}' fallback='{}' source='{}' snapshot_revision={}",
            resolution.owner_module_id,
            resolution.fallback.as_deref().unwrap_or(""),
            resolution
                .source
                .as_ref()
                .map(|source| source.path.display().to_string())
                .unwrap_or_else(|| "missing".to_string()),
            resolution.snapshot_revision,
        ),
        resolution
            .source
            .as_ref()
            .map(|source| source.path.display().to_string()),
        None,
    )
}

impl FrontendSurfaceComponent {
    pub(super) fn record_frontend_runtime_issue(
        &self,
        phase: &str,
        instance_key: &str,
        error: impl std::fmt::Display,
    ) -> String {
        let message = format!(
            "frontend runtime '{instance_key}' failed during {phase}: {error}; the failed work was contained and the last successful tree or a bounded error placeholder is retained"
        );
        tracing::warn!(
            component_id = %self.compiled.manifest.package.id,
            instance_key,
            phase,
            error = %error,
            "frontend runtime failure contained"
        );
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.record_issue_with_source(
                format!(
                    "frontend-runtime:{phase}:{}:{instance_key}",
                    self.compiled.manifest.package.id
                ),
                mesh_core_diagnostics::DiagnosticCategory::Runtime,
                mesh_core_diagnostics::IssueSeverity::Error,
                message.clone(),
                Some(self.compiled.source_path.display().to_string()),
                None,
            );
        }
        message
    }

    pub(super) fn resolve_frontend_runtime_issue(&self, phase: &str, instance_key: &str) {
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.resolve_issue(&format!(
                "frontend-runtime:{phase}:{}:{instance_key}",
                self.compiled.manifest.package.id
            ));
        }
    }

    /// A root runtime that initialized supersedes every failure recorded for
    /// the one it replaced, whichever phase recorded it.
    pub(super) fn resolve_root_runtime_issues(&self) {
        let Some(diagnostics) = &self.diagnostics else {
            return;
        };
        let suffix = format!(
            ":{}:{}",
            self.compiled.manifest.package.id,
            self.root_instance_key()
        );
        for issue in diagnostics.active_issues() {
            if issue.issue_code.starts_with("frontend-runtime:")
                && issue.issue_code.ends_with(&suffix)
            {
                diagnostics.resolve_issue(&issue.issue_code);
            }
        }
    }

    pub(super) fn record_template_expression_failure(
        &self,
        instance_key: &str,
        expression: &str,
        error: impl std::fmt::Display,
    ) {
        let normalized_expression = expression.trim();
        self.template_expression_failure_marks.set(
            self.template_expression_failure_marks
                .get()
                .wrapping_add(1),
        );
        let key = (instance_key.to_string(), normalized_expression.to_string());
        self.template_expression_failures_this_pass
            .borrow_mut()
            .insert(key.clone());
        let issue_code = format!(
            "template-expression:{}:{instance_key}:{normalized_expression}",
            self.compiled.manifest.package.id
        );
        self.active_template_expression_issues
            .borrow_mut()
            .insert(key, issue_code.clone());
        let message = format!(
            "template expression '{expression}' failed for frontend runtime '{instance_key}': {error}; retaining the node's last-known-good value or empty fallback until the expression recovers"
        );
        tracing::warn!(
            component_id = %self.compiled.manifest.package.id,
            instance_key,
            expression,
            error = %error,
            "template expression failure contained"
        );
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.record_issue_with_source(
                issue_code,
                mesh_core_diagnostics::DiagnosticCategory::Template,
                mesh_core_diagnostics::IssueSeverity::Error,
                message,
                Some(self.compiled.source_path.display().to_string()),
                None,
            );
        }
    }

    /// Resolve every open template-expression diagnostic that did not recur
    /// during the just-completed full tree build.
    pub(super) fn reconcile_template_expression_failures_after_build(&self) {
        let failures = self.template_expression_failures_this_pass.borrow();
        let mut active = self.active_template_expression_issues.borrow_mut();
        let resolved: Vec<((String, String), String)> = active
            .iter()
            .filter(|(key, _)| !failures.contains(*key))
            .map(|(key, code)| (key.clone(), code.clone()))
            .collect();
        for (key, code) in resolved {
            active.remove(&key);
            if let Some(diagnostics) = &self.diagnostics {
                diagnostics.resolve_issue(&code);
            }
        }
    }

    /// Resolve open template-expression diagnostics for expressions that were
    /// re-evaluated during a write-time patch and succeeded, without touching
    /// sibling failures that were not part of the patch.
    pub(super) fn reconcile_evaluated_template_expression_failures(
        &self,
        evaluated: &HashSet<(String, String)>,
    ) {
        if evaluated.is_empty() {
            return;
        }
        let failures = self.template_expression_failures_this_pass.borrow();
        let mut active = self.active_template_expression_issues.borrow_mut();
        for key in evaluated {
            if !failures.contains(key)
                && let Some(code) = active.remove(key)
                && let Some(diagnostics) = &self.diagnostics
            {
                diagnostics.resolve_issue(&code);
            }
        }
    }

    pub(super) fn resolve_template_expression_failures_for_instance(&self, instance_key: &str) {
        let mut active = self.active_template_expression_issues.borrow_mut();
        let removed: Vec<((String, String), String)> = active
            .iter()
            .filter(|((instance, _), _)| instance == instance_key)
            .map(|(key, code)| (key.clone(), code.clone()))
            .collect();
        for (key, code) in removed {
            active.remove(&key);
            if let Some(diagnostics) = &self.diagnostics {
                diagnostics.resolve_issue(&code);
            }
        }
    }

    pub(super) fn record_child_surface_diagnostic(
        &self,
        diagnostic: &ChildSurfaceDiagnostic,
    ) -> bool {
        let Some(diagnostics) = &self.diagnostics else {
            return false;
        };
        let (issue_code, message) = match diagnostic {
            ChildSurfaceDiagnostic::Placement {
                node_key,
                diagnostic,
            } => (
                format!("popover-placement:{node_key}:{}", diagnostic.code()),
                format!("node '{node_key}': {diagnostic}"),
            ),
            ChildSurfaceDiagnostic::MissingTrigger {
                node_key,
                reference,
            } => (
                format!("popover-trigger:{node_key}"),
                format!(
                    "node '{node_key}' references missing popover trigger '{}'",
                    reference.reference
                ),
            ),
        };
        diagnostics.record_issue(
            issue_code,
            mesh_core_diagnostics::IssueSeverity::Error,
            message,
        )
    }

    pub(super) fn record_localized_miss(
        &self,
        resolution: &mesh_core_locale::LocalizedTextResolution,
        field_path: Option<&str>,
    ) -> bool {
        record_localized_miss(&self.diagnostics, resolution, field_path)
    }

    pub(super) fn record_declared_missing_icon_diagnostics(&self) {
        let required = &self.compiled.manifest.icon_requirements.required;
        let module_id = self.compiled.manifest.package.id.as_str();
        for semantic_name in required {
            match mesh_core_icon::resolve_icon_for_module(module_id, semantic_name, 24) {
                mesh_core_icon::IconResolution::Found { .. } => {}
                mesh_core_icon::IconResolution::Missing { tried, .. } => {
                    self.record_missing_icon_diagnostic(semantic_name, tried);
                }
            }
        }
        for semantic_name in &self.compiled.manifest.icon_requirements.optional {
            if let mesh_core_icon::IconResolution::Missing { tried, .. } =
                mesh_core_icon::resolve_icon_for_module(module_id, semantic_name, 24)
                && let Some(diagnostics) = &self.diagnostics
            {
                diagnostics.record_optional_missing_icon(semantic_name.clone(), tried);
            }
        }
    }

    pub(super) fn record_missing_icon_diagnostic(
        &self,
        semantic_name: &str,
        tried: Vec<String>,
    ) -> bool {
        let Some(diagnostics) = &self.diagnostics else {
            return false;
        };
        diagnostics.record_missing_icon(semantic_name.to_string(), tried)
    }

    #[cfg(test)]
    pub(super) fn record_focused_proof_diagnostic(
        &self,
        diagnostic: &mesh_core_render::FocusedProofDiagnostic,
    ) -> bool {
        let Some(diagnostics) = &self.diagnostics else {
            return false;
        };
        diagnostics.degraded(format!("focused renderer proof: {}", diagnostic.message));
        true
    }

    pub(super) fn record_keybind_diagnostic(&self, action_id: &str, reason: &str) -> bool {
        let Some(diagnostics) = &self.diagnostics else {
            return false;
        };
        diagnostics.degraded(format!(
            "keybind diagnostic: module_id='{}' surface_id='{}' action_id='{action_id}' reason='{reason}'",
            self.compiled.manifest.package.id,
            self.surface_id()
        ));
        true
    }
}

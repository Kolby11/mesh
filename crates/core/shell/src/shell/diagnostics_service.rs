//! The core-provided `mesh.diagnostics` interface.
//!
//! Core records and resolves issues; this projects the active ones, with a
//! readable module name and a one-line summary, so a diagnostics UI or a
//! toast module can show them. It also carries the health records of the
//! modules and interfaces that are not healthy. The state is published when
//! the projection changes, which the shell checks once per turn against the
//! collector's generation, the frontend catalog version and the health
//! authority's revision.

use super::*;
use mesh_core_diagnostics::{
    DIAGNOSTICS_INTERFACE, DiagnosticCategory, DiagnosticIssue, IssueSeverity,
    readable_module_name, summarize_issue_message,
};
use mesh_core_module::package::RuntimeHold;
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// Most issues one state publication carries, errors first, newest first.
pub(in crate::shell) const MAX_PUBLISHED_DIAGNOSTICS: usize = 50;

#[derive(Debug, Default)]
pub(in crate::shell) struct DiagnosticsServiceState {
    /// Collector generation, frontend catalog version, graph epoch, the
    /// installed binary's runtime revision and the health revision last
    /// projected.
    projected: Option<(u64, u64, u64, Option<u32>, u64)>,
    /// The published `issues`, `modules` and `interfaces` lists, compared to
    /// skip identical republishes: an issue re-recorded every frame changes
    /// its count, not its row.
    published: Option<serde_json::Value>,
    revision: u64,
    /// Issues a consumer dismissed. An id leaves the set once it is no longer
    /// active, so a recurrence is shown again.
    dismissed: HashSet<String>,
    /// First time each frontend catalog issue was seen; the catalog records
    /// no time of its own.
    catalog_first_seen: HashMap<String, SystemTime>,
    reveal: Option<serde_json::Value>,
    reveal_serial: u64,
}

/// One active issue, as consumers see it.
#[derive(Debug, Clone)]
struct ProjectedIssue {
    id: String,
    module_id: String,
    instance_id: String,
    severity: IssueSeverity,
    category: DiagnosticCategory,
    message: String,
    source_path: Option<String>,
    first_seen: SystemTime,
    /// Set on `compatibility` issues: what makes the module loadable.
    remedy: Option<super::runtime_compat::RuntimeRemedy>,
}

impl ProjectedIssue {
    fn from_issue(issue: DiagnosticIssue) -> Self {
        Self {
            id: format!(
                "{}|{}|{}",
                issue.module_id, issue.instance_id, issue.issue_code
            ),
            module_id: issue.module_id,
            instance_id: issue.instance_id,
            severity: issue.severity,
            category: issue.category,
            message: issue.message,
            source_path: issue.source_path,
            first_seen: issue.first_seen,
            remedy: None,
        }
    }

    fn to_json(&self) -> serde_json::Value {
        let module_name = readable_module_name(&self.module_id);
        serde_json::json!({
            "id": self.id,
            "module_id": self.module_id,
            "module_name": module_name,
            "instance_id": self.instance_id,
            "severity": self.severity,
            "category": self.category.as_str(),
            "title": format!("{module_name} ran into a problem"),
            "summary": match self.remedy {
                Some(_) => self.message.clone(),
                None => summarize_issue_message(&self.message),
            },
            "detail": self.message,
            "remedy": self.remedy,
            "source_path": self.source_path,
            "first_seen": unix_seconds(self.first_seen),
        })
    }
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Errors first, then the newest, then by id so the order is stable.
fn sort_issues(issues: &mut [ProjectedIssue]) {
    issues.sort_by(|left, right| {
        right
            .severity
            .cmp(&left.severity)
            .then(right.first_seen.cmp(&left.first_seen))
            .then(left.id.cmp(&right.id))
    });
}

impl Shell {
    fn projected_diagnostics(&mut self, installed_runtime: Option<u32>) -> Vec<ProjectedIssue> {
        let mut issues = self
            .diagnostics
            .active_issues()
            .into_iter()
            .map(ProjectedIssue::from_issue)
            .collect::<Vec<_>>();

        let catalog = self.frontend_catalog.snapshot().catalog;
        let now = SystemTime::now();
        let state = &mut self.diagnostics_service;
        let mut catalog_ids = HashSet::new();
        for diagnostic in &catalog.diagnostics {
            let source = diagnostic
                .source_file
                .as_ref()
                .unwrap_or(&diagnostic.source_path)
                .display()
                .to_string();
            let id = format!(
                "{}|{}|frontend-source:{}:{source}",
                diagnostic.module_id,
                diagnostic.contribution_id.as_deref().unwrap_or_default(),
                diagnostic.category.as_str(),
            );
            let first_seen = *state.catalog_first_seen.entry(id.clone()).or_insert(now);
            catalog_ids.insert(id.clone());
            issues.push(ProjectedIssue {
                id,
                module_id: diagnostic.module_id.clone(),
                instance_id: diagnostic.contribution_id.clone().unwrap_or_default(),
                severity: IssueSeverity::Error,
                category: diagnostic.category,
                message: diagnostic.message.clone(),
                source_path: Some(source),
                first_seen,
                remedy: None,
            });
        }
        for incompatibility in self
            .installed_module_graph
            .iter()
            .flat_map(|graph| graph.runtime_incompatibilities())
        {
            let id = format!("{}||runtime-incompatible", incompatibility.module_id);
            let first_seen = *state.catalog_first_seen.entry(id.clone()).or_insert(now);
            catalog_ids.insert(id.clone());
            issues.push(ProjectedIssue {
                id,
                module_id: incompatibility.module_id.clone(),
                instance_id: String::new(),
                severity: match incompatibility.hold {
                    RuntimeHold::Held => IssueSeverity::Warning,
                    RuntimeHold::Excluded => IssueSeverity::Error,
                },
                category: DiagnosticCategory::Compatibility,
                message: super::runtime_compat::incompatibility_summary(
                    incompatibility,
                    installed_runtime,
                ),
                source_path: Some(incompatibility.manifest_path.display().to_string()),
                first_seen,
                remedy: Some(super::runtime_compat::RuntimeRemedy::for_requirement(
                    incompatibility.required_revision,
                    installed_runtime,
                )),
            });
        }
        state
            .catalog_first_seen
            .retain(|id, _| catalog_ids.contains(id));

        let active = issues
            .iter()
            .map(|issue| issue.id.as_str())
            .collect::<HashSet<_>>();
        state.dismissed.retain(|id| active.contains(id.as_str()));
        issues.retain(|issue| !state.dismissed.contains(&issue.id));
        sort_issues(&mut issues);
        issues
    }

    /// Publish `mesh.diagnostics` when its projection changed since the last
    /// publication. Cheap when nothing was recorded or resolved.
    pub(in crate::shell) fn sync_diagnostics_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let installed_runtime = self.installed_runtime_revision();
        self.note_installed_runtime(installed_runtime);
        let mut requests = self.sync_module_health()?;
        let key = (
            self.diagnostics.generation(),
            self.frontend_catalog.snapshot().version,
            self.graph_epoch,
            installed_runtime,
            self.module_health.revision(),
        );
        if self.diagnostics_service.projected == Some(key) {
            return Ok(requests);
        }
        self.diagnostics_service.projected = Some(key);

        let issues = self.projected_diagnostics(installed_runtime);
        let error_count = issues
            .iter()
            .filter(|issue| issue.severity == IssueSeverity::Error)
            .count();
        let published = serde_json::json!({
            "issues": issues
                .iter()
                .take(MAX_PUBLISHED_DIAGNOSTICS)
                .map(ProjectedIssue::to_json)
                .collect::<Vec<_>>(),
            "modules": self.module_health.published_modules(),
            "interfaces": self.module_health.published_interfaces(),
        });
        if self.diagnostics_service.published.as_ref() == Some(&published) {
            return Ok(requests);
        }
        self.diagnostics_service.published = Some(published.clone());
        self.diagnostics_service.revision = self.diagnostics_service.revision.wrapping_add(1);
        let payload = serde_json::json!({
            "issues": published["issues"],
            "modules": published["modules"],
            "interfaces": published["interfaces"],
            "unhealthy_count": self.module_health.unhealthy_module_count(),
            "error_count": error_count,
            "warning_count": issues.len() - error_count,
            "total": issues.len(),
            "revision": self.diagnostics_service.revision.to_string(),
            "reveal_request": self.diagnostics_service.reveal,
        });
        requests.extend(self.broadcast_service_event(ServiceEvent::Updated {
            service: DIAGNOSTICS_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload,
        })?);
        Ok(requests)
    }

    /// Answer a `mesh.diagnostics` method. Callers were authorized against
    /// the contract before dispatch.
    pub(in crate::shell) fn apply_diagnostics_command(
        &mut self,
        command: &str,
        payload: &serde_json::Value,
    ) -> serde_json::Value {
        let Some(id) = payload
            .get("id")
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return serde_json::json!({ "ok": false, "error": "missing issue id", "status": "invalid_arguments" });
        };
        match command {
            "dismiss" => {
                self.diagnostics_service.dismissed.insert(id.to_string());
            }
            "reveal" => {
                self.diagnostics_service.reveal_serial += 1;
                self.diagnostics_service.reveal = Some(serde_json::json!({
                    "id": id,
                    "serial": self.diagnostics_service.reveal_serial,
                    "time": unix_seconds(SystemTime::now()),
                }));
            }
            _ => {
                return serde_json::json!({ "ok": false, "error": "unsupported_service_command", "status": "unsupported_service_command" });
            }
        }
        // Force a republish even though no issue changed.
        self.diagnostics_service.projected = None;
        self.diagnostics_service.published = None;
        match self.sync_diagnostics_service_state() {
            Ok(requests) => {
                self.enqueue_effects(requests);
                serde_json::json!({ "ok": true, "status": "applied" })
            }
            Err(error) => {
                serde_json::json!({ "ok": false, "error": error.to_string(), "status": "failed" })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(code: &str, severity: IssueSeverity, seconds: u64) -> ProjectedIssue {
        ProjectedIssue {
            id: code.into(),
            module_id: "@mesh/glass-widgets".into(),
            instance_id: String::new(),
            severity,
            category: DiagnosticCategory::Runtime,
            message: "boom".into(),
            source_path: None,
            first_seen: UNIX_EPOCH + std::time::Duration::from_secs(seconds),
            remedy: None,
        }
    }

    #[test]
    fn errors_sort_before_warnings_and_newest_first() {
        let mut issues = vec![
            issue("old-error", IssueSeverity::Error, 1),
            issue("warning", IssueSeverity::Warning, 9),
            issue("new-error", IssueSeverity::Error, 5),
        ];
        sort_issues(&mut issues);
        let order = issues.iter().map(|issue| issue.id.as_str()).collect::<Vec<_>>();
        assert_eq!(order, ["new-error", "old-error", "warning"]);
    }

    fn published(shell: &Shell) -> serde_json::Value {
        shell
            .latest_service_state
            .get(DIAGNOSTICS_INTERFACE)
            .map(|latest| (*latest.state).clone())
            .expect("mesh.diagnostics state was published")
    }

    const CODE: &str = "frontend-runtime:render:@mesh/glass-widgets:@mesh/glass-widgets#default";
    const MESSAGE: &str = "frontend runtime '@mesh/glass-widgets#default' failed during render: \
        component '@mesh/glass-widgets' script error: runtime error: \
        [string \"/home/user/mesh/modules/frontend/glass-widgets/src/main.mesh\"]:7: boom; \
        the failed work was contained and the last successful tree or a bounded error \
        placeholder is retained";

    fn record(diagnostics: &mesh_core_diagnostics::Diagnostics) {
        diagnostics.record_issue_with_source(
            CODE,
            DiagnosticCategory::Runtime,
            IssueSeverity::Error,
            MESSAGE,
            Some("/home/user/mesh/modules/frontend/glass-widgets/src/main.mesh".into()),
            None,
        );
    }

    #[test]
    fn publishes_a_recorded_issue_and_its_resolution() {
        let mut shell = Shell::new();
        let diagnostics = shell
            .diagnostics
            .register_instance("@mesh/glass-widgets", "@mesh/glass-widgets#default");
        shell.sync_diagnostics_service_state().unwrap();
        assert_eq!(published(&shell)["issues"], serde_json::json!([]));

        record(&diagnostics);
        shell.sync_diagnostics_service_state().unwrap();
        let state = published(&shell);
        assert_eq!(state["error_count"], 1);
        let issue = &state["issues"][0];
        assert_eq!(issue["module_id"], "@mesh/glass-widgets");
        assert_eq!(issue["module_name"], "Glass widgets");
        assert_eq!(issue["severity"], "error");
        assert_eq!(issue["category"], "runtime");
        assert_eq!(issue["summary"], "main.mesh:7: boom");
        assert_eq!(issue["detail"], MESSAGE);

        // Recording the same failure again changes its count, not its row.
        let revision = state["revision"].clone();
        record(&diagnostics);
        shell.sync_diagnostics_service_state().unwrap();
        assert_eq!(published(&shell)["revision"], revision);

        diagnostics.resolve_issue(CODE);
        shell.sync_diagnostics_service_state().unwrap();
        let state = published(&shell);
        assert_eq!(state["issues"], serde_json::json!([]));
        assert_eq!(state["error_count"], 0);
        assert_ne!(state["revision"], revision);
    }

    #[test]
    fn a_dismissed_issue_stays_hidden_until_it_recurs() {
        let mut shell = Shell::new();
        let diagnostics = shell
            .diagnostics
            .register_instance("@mesh/glass-widgets", "@mesh/glass-widgets#default");
        record(&diagnostics);
        shell.sync_diagnostics_service_state().unwrap();
        let id = published(&shell)["issues"][0]["id"].as_str().unwrap().to_string();

        let result = shell.apply_diagnostics_command("dismiss", &serde_json::json!({ "id": id }));
        assert_eq!(result["ok"], true);
        assert_eq!(published(&shell)["issues"], serde_json::json!([]));

        diagnostics.resolve_issue(CODE);
        shell.sync_diagnostics_service_state().unwrap();
        record(&diagnostics);
        shell.sync_diagnostics_service_state().unwrap();
        assert_eq!(published(&shell)["issues"][0]["id"], id.as_str());
    }

    #[test]
    fn reveal_publishes_a_request_for_diagnostics_uis() {
        let mut shell = Shell::new();
        shell.sync_diagnostics_service_state().unwrap();
        shell.apply_diagnostics_command("reveal", &serde_json::json!({ "id": "a|b|c" }));
        let request = &published(&shell)["reveal_request"];
        assert_eq!(request["id"], "a|b|c");
        assert_eq!(request["serial"], 1);
    }

    #[test]
    fn projected_issue_names_the_module_and_summarizes() {
        let json = issue("x", IssueSeverity::Error, 3).to_json();
        assert_eq!(json["module_name"], "Glass widgets");
        assert_eq!(json["title"], "Glass widgets ran into a problem");
        assert_eq!(json["summary"], "boom");
        assert_eq!(json["severity"], "error");
        assert_eq!(json["first_seen"], 3);
    }
}

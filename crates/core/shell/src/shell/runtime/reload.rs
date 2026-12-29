use super::super::types::watched_source_mtime;
use super::super::*;

const FRONTEND_RELOAD_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

impl Shell {
    pub(in crate::shell) fn reload_frontend_components_if_changed(
        &mut self,
    ) -> Result<(), ShellRunError> {
        let now = std::time::Instant::now();
        if now < self.next_frontend_reload_check {
            return Ok(());
        }
        // inotify is an acceleration path, not the correctness boundary. A
        // bounded metadata poll keeps reloads live when a watch is unavailable
        // or an event is lost during an atomic replacement.
        self.next_frontend_reload_check =
            self.next_reload_check(now, FRONTEND_RELOAD_POLL_INTERVAL);

        for component_index in 0..self.components.len() {
            let Some(trigger_index) = self.components[component_index]
                .source_paths
                .iter()
                .position(|(path, last_mtime)| watched_source_mtime(path) != *last_mtime)
            else {
                continue;
            };
            let trigger_display = self.components[component_index].source_paths[trigger_index]
                .0
                .display()
                .to_string();
            let reload_result = self.components[component_index].component.reload_source();
            match reload_result {
                Ok(reloaded) => {
                    self.resolve_component_reload_error(component_index);
                    let runtime = &mut self.components[component_index];
                    runtime.source_paths = runtime
                        .component
                        .watched_source_paths()
                        .into_iter()
                        .map(|path| {
                            let mtime = watched_source_mtime(&path);
                            (path, mtime)
                        })
                        .collect();
                    if reloaded {
                        tracing::info!(
                            "recompiled frontend component '{}' (triggered by change in {})",
                            runtime.component.id(),
                            trigger_display
                        );
                        let root = runtime.surface_id.clone();
                        self.retire_capture_for(&root);
                        self.clear_component_failure(component_index);
                        self.sync_frontend_catalog_components();
                        self.reseed_component_services(component_index);
                    }
                }
                Err(error) => self.reject_component_reload(component_index, &error.to_string()),
            }
        }

        Ok(())
    }

    /// The component rolled back to its last good source, so an edit that does
    /// not compile is reported without counting towards quarantine. The watched
    /// times stay as they were: the edit may be missing a file nothing watches
    /// yet, so each reload check tries again.
    fn reject_component_reload(&mut self, index: usize, error: &str) {
        let runtime = &mut self.components[index];
        if runtime.reload_error.as_deref() == Some(error) {
            return;
        }
        runtime.reload_error = Some(error.to_string());
        let module_id = runtime.component.id().to_string();
        let instance_id = runtime.surface_id.clone();
        tracing::warn!(
            component_id = %module_id,
            "keeping the last good source after a failed reload: {error}"
        );
        self.diagnostics
            .record_component_runtime_error(module_id, instance_id, "reload", error);
        self.invalidate_debug_snapshot_cache();
    }

    fn resolve_component_reload_error(&mut self, index: usize) {
        let runtime = &mut self.components[index];
        if runtime.reload_error.take().is_none() {
            return;
        }
        let module_id = runtime.component.id();
        let instance_id = &runtime.surface_id;
        self.diagnostics.resolve_instance_issue(
            module_id,
            instance_id,
            &format!("component-runtime:{module_id}:{instance_id}:reload"),
        );
        self.invalidate_debug_snapshot_cache();
    }

    pub(in crate::shell) fn tick_components(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let mut requests = VecDeque::new();
        for component_index in 0..self.components.len() {
            if self.component_is_quarantined(component_index) {
                continue;
            }
            let wants_tick = self.components[component_index].component.wants_tick();
            if !wants_tick {
                continue;
            }
            let runtime = &mut self.components[component_index];
            match runtime.component.tick() {
                Ok(component_requests) => {
                    requests.extend(runtime.effect_origin().attribute(component_requests))
                }
                Err(error) => {
                    self.contain_component_failure(component_index, "tick", &error);
                }
            }
        }
        Ok(requests)
    }
}

use super::types::COMPONENT_FAILURES_BEFORE_QUARANTINE;
use super::*;

use rustix::event::EventfdFlags;
use std::os::unix::io::AsFd;

mod action;
mod debug;
mod hover_bridge;
mod keybinds;
pub(in crate::shell) use hover_bridge::HoverBridge;
pub(crate) mod profiling;
mod reload;
mod render;
mod request;
pub(in crate::shell) mod secret_input;
mod service_state;
mod shortcuts;
mod sticky_keys;
pub(in crate::shell) mod theme;
mod wayland;

pub(in crate::shell) use debug::{DebugSnapshotCache, module_graph_entry_json};
pub(in crate::shell) use service_state::SeededServiceState;
pub(in crate::shell) use sticky_keys::StickyKeys;
pub(in crate::shell) use render::{AppearanceFade, BackdropScans};
pub(in crate::shell) use request::{
    EffectScheduler, ScheduledEffect, UserActivation, UserActivationSource,
};
#[cfg(test)]
pub(in crate::shell) use theme::THEME_PAYLOAD_BUILDS;
pub(in crate::shell) use theme::{
    ControlPlaneSettingsCandidate, ControlPlaneSettingsCommit, ThemePayloadInputs,
};

pub(in crate::shell) struct PendingControlPlaneCommit {
    pub(in crate::shell) worker: std::thread::JoinHandle<()>,
    pub(in crate::shell) theme: Option<(ThemeEngine, ThemeWatchState)>,
    pub(in crate::shell) locale: Option<LocaleEngine>,
    pub(in crate::shell) theme_effect: bool,
    pub(in crate::shell) locale_effect: bool,
    /// Core service calls answered when this commit lands.
    pub(in crate::shell) call_ids: Vec<u64>,
    pub(in crate::shell) preparation_guard:
        Option<(u64, u64, DurableControlPlaneRevision, Option<String>)>,
}

pub(in crate::shell) struct PendingProfileWrite {
    pub(in crate::shell) worker: std::thread::JoinHandle<()>,
    /// Core service calls answered when this write lands.
    pub(in crate::shell) call_ids: Vec<u64>,
    /// Set when the switch this pointer write belongs to was aborted.
    pub(in crate::shell) restore_pointer: Option<super::profile::PointerRestore>,
}

const MAX_SHELL_MESSAGE_DRAIN_PER_FRAME: usize = 256;
const DEV_WINDOW_POLL_SLEEP: Duration = Duration::from_millis(16);
const NO_PROGRESS_RENDER_RETRY: Duration = Duration::from_millis(16);
const SURFACE_PREWARM_DELAY: Duration = Duration::from_secs(1);
const IDLE_MAINTENANCE_MIN_SLEEP: Duration = Duration::from_millis(50);
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const HEAP_RECLAIM_DELAY: Duration = Duration::from_secs(2);
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const HEAP_RECLAIM_AFTER_INPUT_DELAY: Duration = Duration::from_secs(10);

impl Shell {
    fn schedule_heap_reclaim(&mut self) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            self.heap_reclaim_at = Some(std::time::Instant::now() + HEAP_RECLAIM_DELAY);
        }
    }

    /// A surface that stays visible can build and drop whole panels in script,
    /// so reclaim also follows interaction: input, and the IPC commands and
    /// global shortcuts that open such panels without any. Further interaction
    /// postpones it.
    fn schedule_heap_reclaim_after_input(&mut self) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            let quiet_at = std::time::Instant::now() + HEAP_RECLAIM_AFTER_INPUT_DELAY;
            self.heap_reclaim_at = Some(quiet_at);
        }
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn reclaim_heap_when_idle(&mut self, runtime: &Runtime, sleep: Duration) -> Duration {
        let Some(reclaim_at) = self.heap_reclaim_at else {
            return sleep;
        };
        if sleep < IDLE_MAINTENANCE_MIN_SLEEP {
            return sleep;
        }
        let remaining = reclaim_at.saturating_duration_since(std::time::Instant::now());
        if !remaining.is_zero() {
            return sleep.min(remaining);
        }
        self.heap_reclaim_at = None;
        // The script realm and these caches are thread-local to the painting
        // thread, so they are trimmed here, before the worker returns the freed pages.
        let started = std::time::Instant::now();
        let script_bytes = mesh_core_scripting::pool::release_unreferenced_realm_memory();
        let script_elapsed = started.elapsed();
        // Recordings hold effect rasters and images, so they go first.
        let recordings: usize = self
            .components
            .iter_mut()
            .flat_map(|runtime| std::iter::once(&mut runtime.parent).chain(
                runtime.children.iter_mut().map(|child| &mut child.target),
            ))
            .filter_map(|target| target.paint_buffer.as_mut())
            .map(|canvas| canvas.release_unpainted_recordings())
            .sum();
        let effect_rasters = mesh_core_render::release_unreferenced_effect_rasters();
        mesh_core_elements::retain_latest_theme_style_caches();
        let fonts = mesh_core_render::release_unused_fonts();
        tracing::debug!(
            script_bytes,
            script_in_use = mesh_core_scripting::pool::thread_vm().used_memory(),
            text_layouts = mesh_core_render::SharedTextMeasurer.layout_cache_bytes(),
            ?script_elapsed,
            recordings,
            effect_rasters,
            fonts,
            "released idle script memory, effect rasters and fonts"
        );
        runtime.spawn_blocking(|| {
            let started = std::time::Instant::now();
            mesh_core_render::release_backdrop_source_pixels();
            let images = mesh_core_render::release_unreferenced_images();
            // SAFETY: glibc's malloc_trim is thread-safe and takes no pointers.
            let released = unsafe { libc::malloc_trim(0) } != 0;
            // SAFETY: mallinfo2 only reads allocator counters.
            let heap = unsafe { libc::mallinfo2() };
            tracing::debug!(
                released,
                images,
                heap_in_use = heap.uordblks,
                heap_free = heap.fordblks,
                mapped_blocks = heap.hblkhd,
                elapsed = ?started.elapsed(),
                "reclaimed idle heap pages"
            );
        });
        sleep
    }

    /// Contain one component's failure at the shell boundary. Component
    /// effects are only appended after a successful callback, so an error
    /// discards the failed batch while sibling components continue running.
    pub(in crate::shell) fn contain_component_failure(
        &mut self,
        index: usize,
        phase: &str,
        error: impl std::fmt::Display,
    ) {
        self.invalidate_debug_snapshot_cache();
        let message = error.to_string();
        let Some((module_id, instance_id, was_quarantined, newly_quarantined, component_recorded)) =
            self.components.get_mut(index).map(|runtime| {
                let module_id = runtime.component.id().to_string();
                let instance_id = runtime.surface_id.clone();
                let was_quarantined = runtime.quarantined;
                let newly_quarantined = runtime.note_failure();
                let component_recorded = runtime.component.isolate_runtime_failure(phase, &message);
                (
                    module_id,
                    instance_id,
                    was_quarantined,
                    newly_quarantined,
                    component_recorded,
                )
            })
        else {
            return;
        };

        if !component_recorded {
            self.diagnostics.record_component_runtime_error(
                module_id.clone(),
                instance_id.clone(),
                phase,
                message.clone(),
            );
        }
        if let Some(module) = self.modules.get_mut(&module_id) {
            if !was_quarantined {
                let _ = module.mark_failed(message.clone());
            }
            if newly_quarantined {
                let quarantine_message = format!(
                    "component instance '{instance_id}' failed {COMPONENT_FAILURES_BEFORE_QUARANTINE} supervised runtime operations; quarantined until source or activation recovery"
                );
                let _ = module.mark_quarantined(quarantine_message.clone());
                self.diagnostics.record_component_runtime_error(
                    module_id.clone(),
                    instance_id.clone(),
                    "quarantine",
                    quarantine_message,
                );
            }
        } else if newly_quarantined {
            let quarantine_message = format!(
                "component instance '{instance_id}' failed {COMPONENT_FAILURES_BEFORE_QUARANTINE} supervised runtime operations; quarantined until source or activation recovery"
            );
            self.diagnostics.record_component_runtime_error(
                module_id.clone(),
                instance_id.clone(),
                "quarantine",
                quarantine_message,
            );
        }

        if newly_quarantined {
            tracing::warn!(
                component_id = %module_id,
                instance_id = %instance_id,
                "quarantined frontend component after repeated runtime failures"
            );
            self.destroy_all_child_surfaces(index);
            self.components[index].parent.force_full_present = true;
        }
    }

    pub(in crate::shell) fn clear_component_failure(&mut self, index: usize) {
        let Some(runtime) = self.components.get_mut(index) else {
            return;
        };
        let module_id = runtime.component.id().to_string();
        let was_unhealthy = runtime.quarantined || runtime.failure_count != 0;
        runtime.clear_failure_state();
        runtime.component.clear_runtime_failure();
        self.lift_effect_quarantine(index);
        if was_unhealthy {
            self.invalidate_debug_snapshot_cache();
            let another_instance_unhealthy = self.components.iter().any(|other| {
                other.component.id() == module_id && (other.failure_count != 0 || other.quarantined)
            });
            if !another_instance_unhealthy && let Some(module) = self.modules.get_mut(&module_id) {
                module.clear_quarantine();
                let _ = module.mark_running();
            }
            tracing::info!(component_id = %module_id, "component runtime recovered");
        }
    }

    pub(in crate::shell) fn component_is_quarantined(&self, index: usize) -> bool {
        self.components
            .get(index)
            .is_some_and(|runtime| runtime.quarantined)
    }

    pub(in crate::shell) fn start_profile_write<F>(
        &mut self,
        operation: ProfileWriteOperation,
        write: F,
    ) -> Result<(), ShellRunError>
    where
        F: FnOnce() -> Result<DurableProfileWriteResult, String> + Send + 'static,
    {
        if self.pending_profile_write.is_some() || self.pending_control_plane_commit.is_some() {
            return Err(ShellRunError::Package(
                "profile mutation rejected while another durable control-plane write is pending"
                    .into(),
            ));
        }
        let Some(tx) = self.file_watcher_tx.clone() else {
            return Err(ShellRunError::Package(
                "profile mutation worker is unavailable".into(),
            ));
        };
        let wake = self.wake_handle.clone();
        let worker = std::thread::spawn(move || {
            let result = write();
            let _ = tx.send(ShellMessage::ProfileWriteFinished { operation, result });
            if let Some(wake) = wake {
                wake.wake();
            }
        });
        self.pending_profile_write = Some(PendingProfileWrite {
            worker,
            call_ids: Vec::new(),
            restore_pointer: None,
        });
        Ok(())
    }

    /// Presentation reports the compositor-facing buffer size. Parent layer
    /// surfaces may include transparent tooltip reserve in that size, while
    /// component layout and input always use the content rectangle.
    pub(in crate::shell) fn content_size_for_target(
        &self,
        index: usize,
        target: TargetRef,
        padded: (u32, u32),
    ) -> (u32, u32) {
        let padding = self.components[index]
            .target(target)
            .last_surface_config
            .as_ref()
            .map(|config| config.padding())
            .unwrap_or_default();
        (
            padded
                .0
                .saturating_sub(padding.left.saturating_add(padding.right))
                .max(1),
            padded
                .1
                .saturating_sub(padding.top.saturating_add(padding.bottom))
                .max(1),
        )
    }

    pub(in crate::shell) fn surface_is_effectively_visible(&self, surface_id: &str) -> bool {
        self.core
            .surfaces
            .get(surface_id)
            .map(|state| state.visible)
            .or_else(|| self.surfaces.get(surface_id).map(|surface| surface.visible))
            .unwrap_or(true)
    }

    pub(in crate::shell) fn rebuild_component_surface_index(&mut self) {
        self.component_by_surface.clear();
        // A component owns its parent surface plus any auto-derived child
        // surfaces, so map *every* target's surface id back to the component.
        for (index, runtime) in self.components.iter().enumerate() {
            for target in runtime.targets() {
                self.component_by_surface
                    .insert(target.surface_id.clone(), index);
            }
        }
    }

    /// Resolve a surface id to the owning component and which of its surface
    /// targets (parent or a child popup) it refers to. Rebuilds the index
    /// lazily on a miss or a stale mapping (e.g. after hot reload or after a
    /// child surface was added/removed), so the map may hold more entries than
    /// there are components.
    pub(in crate::shell) fn component_target_for_surface(
        &mut self,
        surface_id: &str,
    ) -> Option<(usize, TargetRef)> {
        if let Some(index) = self.component_by_surface.get(surface_id).copied()
            && let Some(target) = self
                .components
                .get(index)
                .and_then(|runtime| runtime.target_ref_for_surface(surface_id))
        {
            return Some((index, target));
        }

        self.rebuild_component_surface_index();
        let index = self.component_by_surface.get(surface_id).copied()?;
        let target = self
            .components
            .get(index)?
            .target_ref_for_surface(surface_id)?;
        Some((index, target))
    }

    pub(in crate::shell) fn component_index_for_surface(
        &mut self,
        surface_id: &str,
    ) -> Option<usize> {
        self.component_target_for_surface(surface_id)
            .map(|(index, _)| index)
    }

    pub(in crate::shell) fn next_runtime_sleep(
        &self,
        shell_message_backlog_likely: bool,
    ) -> Duration {
        if self.core.shutting_down {
            return Duration::ZERO;
        }
        let render_ready = self.components_have_ready_render_work();
        if shell_message_backlog_likely
            || self.effect_scheduler.has_pending()
            || self.hidden_effects_pending
            || !self.pending_wayland_events.is_empty()
            || (render_ready && !self.render_stalled)
        {
            return Duration::ZERO;
        }
        if self.pending_resource_preparation.is_some() {
            return Duration::from_millis(1);
        }
        // With the completion waker installed, the resource worker writes the
        // loop eventfd when a job settles, so pending jobs need no polling.
        if !mesh_core_render::resource_completion_waker_installed()
            && (mesh_core_render::icon_resolution_jobs_pending()
                || mesh_core_render::icon_raster_jobs_pending()
                || mesh_core_render::glyph_raster_jobs_pending()
                || mesh_core_render::image_decode_jobs_pending())
        {
            return Duration::from_millis(1);
        }

        let now = std::time::Instant::now();
        if now >= self.next_frontend_reload_check
            || now >= self.next_theme_reload_check
            || now >= self.next_shell_settings_reload_check
        {
            return Duration::ZERO;
        }

        let mut next_deadline = self
            .next_frontend_reload_check
            .min(self.next_theme_reload_check)
            .min(self.next_shell_settings_reload_check)
            .min(self.next_watch_reconcile);

        if let Some(repeat_at) = self.presentation_engine.next_keyboard_repeat_at() {
            if repeat_at <= now {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(repeat_at);
        }

        if let Some(deadline) = self.presentation_engine.next_focus_grab_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.session_lock_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.auth_agent_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.profile_candidate_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.rejected_reconciliation_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.automation_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.keybind_refresh_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.next_pending_backend_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        if let Some(deadline) = self.module_health_probe_deadline() {
            next_deadline = next_deadline.min(deadline);
        }
        for runtime in &self.components {
            if runtime.quarantined
                || (!runtime.component.wants_render()
                    && !runtime.targets().any(|target| target.resource_paints.is_ready())
                    && !runtime.children.iter().any(|child| child.paint_deferred))
            {
                continue;
            }
            for target in runtime.targets() {
                let surface_id = target.surface_id.as_str();
                if self.surface_is_effectively_visible(surface_id)
                    && self
                        .presentation_engine
                        .surface_waiting_for_frame_callback(surface_id)
                    && let Some(deadline) = self
                        .presentation_engine
                        .surface_frame_callback_deadline(surface_id)
                {
                    next_deadline = next_deadline.min(deadline);
                }
            }
        }

        for state in self.command_throttle.values() {
            if state.pending.is_none() {
                continue;
            }
            let command_due_at = state
                .last_send
                .checked_add(request::COMMAND_THROTTLE_INTERVAL)
                .unwrap_or(now);
            if command_due_at <= now {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(command_due_at);
        }

        for (surface_id, surface) in &self.core.surfaces {
            let Some(closing_until) = surface.closing_until else {
                continue;
            };
            if closing_until <= now || self.surface_exit_settled(surface_id) {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(closing_until);
        }

        if let Some(deadline) = self.profile_handoff_deadline() {
            if deadline <= now {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(deadline);
        }

        for hide_at in self.pending_popover_hides.values() {
            if *hide_at <= now {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(*hide_at);
        }

        if let Some(deadline) = self.service_demand_deadline() {
            if deadline <= now {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(deadline);
        }

        for runtime in &self.components {
            if !self.surface_is_effectively_visible(runtime.surface_id.as_str()) {
                continue;
            }
            if runtime.quarantined || !runtime.component.wants_tick() {
                continue;
            }
            let Some(tick_deadline) = runtime.component.next_tick_deadline() else {
                continue;
            };
            if tick_deadline <= now {
                return Duration::ZERO;
            }
            next_deadline = next_deadline.min(tick_deadline);
        }

        let sleep_for = next_deadline.saturating_duration_since(now);
        // A component that keeps asking to render but presented nothing in the
        // last pass (for example a fully clipped infinite animation) waits for
        // the next deadline or one frame interval instead of spinning.
        if render_ready {
            sleep_for.min(NO_PROGRESS_RENDER_RETRY)
        } else {
            sleep_for
        }
    }

    fn surface_has_present_slot(&self, id: &str) -> bool {
        self.surface_is_effectively_visible(id)
            && !self
                .presentation_engine
                .surface_waiting_for_frame_callback(id)
            && !self
                .presentation_engine
                .surface_waiting_for_buffer_release(id)
            && self.presentation_engine.surface_ready_to_present(id)
    }

    fn deferred_child_paint_ready(&self, runtime: &types::ComponentRuntime) -> bool {
        runtime.children.iter().any(|child| {
            child.paint_deferred && self.surface_has_present_slot(&child.target.surface_id)
        })
    }

    fn animation_children_ready(&self, runtime: &types::ComponentRuntime) -> Option<bool> {
        let keys: Vec<_> = runtime
            .children
            .iter()
            .filter(|child| child.kind == types::ChildSurfaceKind::Popover)
            .map(|child| child.node_key.as_str())
            .collect();
        if keys.is_empty() {
            return None;
        }
        let targets = runtime.component.animation_child_render_targets(&keys)?;
        Some(runtime.children.iter().any(|child| {
            targets.contains(&child.node_key)
                && self.surface_has_present_slot(child.target.surface_id.as_str())
        }))
    }

    fn compositor_redraw_ready(&self, runtime: &types::ComponentRuntime) -> bool {
        runtime.targets().any(|target| {
            let id = target.surface_id.as_str();
            self.presentation_engine.surface_needs_full_redraw(id)
                && self.surface_has_present_slot(id)
        })
    }

    fn resource_repaint_ready(
        &self,
        runtime: &types::ComponentRuntime,
        revision: u64,
    ) -> bool {
        // A popup can still own its old buffer after the parent has refreshed.
        // Another surface's frame callback cannot make this target writable.
        runtime.targets().any(|target| {
            target
                .last_paint_resource_revision
                .is_some_and(|seen| seen != revision)
                && self.surface_has_present_slot(target.surface_id.as_str())
        })
    }

    pub(in crate::shell) fn components_have_ready_render_work(&self) -> bool {
        let resource_revision = mesh_core_resources::resource_revision();
        self.components.iter().any(|runtime| {
            if !runtime.quarantined && self.deferred_child_paint_ready(runtime) {
                return true;
            }
            let resource_revision_changed = self.resource_repaint_ready(runtime, resource_revision);
            let compositor_redraw = self.compositor_redraw_ready(runtime)
                || (self.wallpaper_placement_changed(&runtime.parent)
                    && self.surface_has_present_slot(runtime.parent.surface_id.as_str()));
            let resource_paint_ready = runtime
                .targets()
                .any(|target| target.resource_paints.is_ready());
            if !runtime.component.wants_render()
                && !resource_paint_ready
                && !resource_revision_changed
                && !compositor_redraw
            {
                return false;
            }
            if !resource_paint_ready
                && !resource_revision_changed
                && !compositor_redraw
                && let Some(ready) = self.animation_children_ready(runtime)
            {
                return ready;
            }
            // A component drives its parent surface plus any child popups from
            // one VM; it has ready work if any of its targets can present now.
            runtime.targets().any(|target| {
                let surface_id = target.surface_id.as_str();
                self.surface_is_effectively_visible(surface_id)
                    && !self
                        .presentation_engine
                        .surface_waiting_for_frame_callback(surface_id)
                    && !self
                        .presentation_engine
                        .surface_waiting_for_buffer_release(surface_id)
                    && self
                        .presentation_engine
                        .surface_ready_to_present(surface_id)
            })
        })
    }

    pub fn run(&mut self) -> Result<(), ShellRunError> {
        if self.shutdown_complete {
            return Ok(());
        }
        self.presentation_engine
            .require_display()
            .map_err(ShellRunError::Presentation)?;
        let timeline = self
            .startup_timeline
            .get_or_insert_with(|| super::timeline::PhaseTimeline::held_since_exec("startup"));
        timeline.mark("run began");
        timeline.flush();
        self.discover_modules();
        self.mark_startup("modules discovered");
        if self.composition_mode.is_recovery() {
            let reason = self
                .composition_mode
                .recovery_reason()
                .unwrap_or("configured shell state is invalid");
            tracing::error!(
                "starting explicit shell recovery without configured modules: {reason}"
            );
        } else {
            if let Some(graph) = self.installed_module_graph.as_ref() {
                match prepare_theme_state_for_graph(&self.settings, graph) {
                    Ok(prepared) => self.install_prepared_theme(prepared),
                    Err(error) => tracing::warn!(
                        "failed to compose selected graph theme '{}': {error}; retaining recovery theme",
                        self.settings.theme.active
                    ),
                }
            }
            self.mark_startup("theme prepared");
            let prepared = self.resolve_modules().and_then(|_| {
                self.mark_startup("modules resolved");
                self.load_frontend_components()
            });
            if let Err(error) = prepared {
                let message = format!(
                    "configured shell graph/profile could not prepare an active composition: {error}"
                );
                tracing::error!("{message}");
                self.enter_composition_recovery(message);
            }
        }

        let runtime = Runtime::new().map_err(ShellRunError::RuntimeInit)?;
        let (tx, mut rx) = mpsc::unbounded_channel::<ShellMessage>();

        let eventfd = rustix::event::eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)
            .map_err(|e| ShellRunError::EventfdCreate(format!("eventfd: {e}")))?;
        let wake = WakeHandle::from_fd(&eventfd)
            .map_err(|e| ShellRunError::EventfdCreate(format!("eventfd wake handle: {e}")))?;
        self.eventfd_fd = Some(eventfd);
        self.wake_handle = Some(wake.clone());
        let resource_wake = wake.clone();
        mesh_core_render::set_resource_completion_waker(Some(std::sync::Arc::new(move || {
            resource_wake.wake()
        })));

        if self.accessibility.is_none() {
            let accessibility_wake = wake.clone();
            let platform = self
                .presentation_engine
                .accessibility_platform(move || accessibility_wake.wake());
            self.set_accessibility_platform(platform);
        }

        if let Err(error) =
            super::signals::spawn_signal_shutdown(&runtime, tx.clone(), wake.clone())
        {
            tracing::warn!("signal shutdown handler unavailable: {error}");
        }
        self.file_watcher_tx = Some(tx.clone());
        self.reconcile_file_watcher();
        self.backend_respawn = Some(backend::BackendRespawnContext {
            handle: runtime.handle().clone(),
            tx: tx.clone(),
            wake: wake.clone(),
        });
        #[cfg(test)]
        let spawn_backends = !self
            .replay
            .as_ref()
            .is_some_and(|replay| replay.suppress_backends);
        #[cfg(not(test))]
        let spawn_backends = true;
        self.mark_startup("frontend components loaded");
        if spawn_backends {
            self.spawn_backend_modules(runtime.handle(), tx.clone(), wake.clone());
        }
        self.mark_startup("backends spawned");
        if spawn_backends {
            self.start_auth_agent(
                runtime.handle(),
                super::auth_agent::BusAddress::System,
                wake.clone(),
            );
        }
        let ipc_socket_path = default_ipc_socket_path();
        let run_result = (|| -> Result<(), ShellRunError> {
            self.ipc_server = Some(
                spawn_ipc_server(&runtime, ipc_socket_path.clone(), tx.clone(), wake.clone())
                    .map_err(|source| ShellRunError::IpcInit {
                        path: ipc_socket_path.clone(),
                        source,
                    },
                )?,
            );
            // Automation is optional, so a shell without it still runs.
            let automation_path = super::automation::default_automation_socket_path();
            match super::automation::spawn_automation_server(
                &runtime,
                automation_path.clone(),
                tx,
                wake.clone(),
            ) {
                Ok(server) => {
                    self.automation_server = Some(server);
                    self.automation.socket_active = true;
                }
                Err(error) => {
                    let message =
                        format!("no automation at {}: {error}", automation_path.display());
                    tracing::warn!("{message}");
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/shell",
                        "automation_unavailable",
                        message,
                    );
                }
            }

            let mut pending = VecDeque::new();
            pending.extend(self.mount_components()?);
            self.mark_startup("components mounted");
            pending.extend(self.replay_cached_service_events()?);
            self.mark_startup("cached service events replayed");
            pending.extend(self.sync_theme_service_state()?);
            self.mark_startup("theme service synced");
            pending.extend(self.mark_components_locale_changed()?);
            pending.extend(self.sync_locale_service_state()?);
            self.mark_startup("locale synced");
            pending.extend(self.broadcast_core_event(CoreEvent::Started)?);
            self.enqueue_effects(std::mem::take(&mut pending));
            self.core.startup_sound_until = Some(std::time::Instant::now() + STARTUP_SOUND_WINDOW);

            tracing::info!(
                "MESH shell core is running with {} frontend component(s)",
                self.components.len()
            );
            self.mark_startup("core running");

            let prewarm_after = std::time::Instant::now() + SURFACE_PREWARM_DELAY;
            self.schedule_heap_reclaim();
            let mut shortcuts = shortcuts::GlobalActions::default();
            while !self.core.shutting_down {
                self.reap_completed_backend_tasks();
                let loop_started = std::time::Instant::now();
                if loop_started >= self.next_watch_reconcile {
                    self.next_watch_reconcile = loop_started
                        + if self.file_watcher_active {
                            WATCHED_RECONCILE_INTERVAL
                        } else {
                            WATCH_RECONCILE_INTERVAL
                        };
                    self.reconcile_file_watcher();
                }
                pending.extend(self.reload_theme_if_changed()?);
                pending.extend(self.reload_locale_if_settings_changed()?);
                // Settings reach `self.settings` through several commit paths
                // (control-plane writes, reloads, profile switches); time
                // formatting reads the preference process-wide.
                mesh_core_locale::set_hour_cycle(self.settings.i18n.hour_cycle);
                mesh_core_locale::set_week_start(self.settings.i18n.first_day);
                self.reload_frontend_components_if_changed()?;
                self.dispatch_wayland_inner()?;
                #[cfg(test)]
                self.run_replay_driver();

                let mut shell_messages = CoalescedShellMessages::default();
                let mut drained_shell_message_count = 0;
                for _ in 0..MAX_SHELL_MESSAGE_DRAIN_PER_FRAME {
                    let Ok(message) = rx.try_recv() else {
                        break;
                    };
                    drained_shell_message_count += 1;
                    shell_messages.push(message);
                }
                let shell_message_backlog_likely =
                    drained_shell_message_count == MAX_SHELL_MESSAGE_DRAIN_PER_FRAME;
                for message in shell_messages.into_vec() {
                    self.handle_shell_message(&mut pending, message)?;
                }
                if self.core.shutting_down {
                    break;
                }

                pending.extend(self.dispatch_accessibility_events());
                pending.extend(self.sync_session_lock()?);
                shortcuts.dispatch(self, &mut pending)?;
                pending.extend(self.process_automation());
                pending.extend(self.sync_auth_agent()?);
                self.show_secret_lengths();
                pending.extend(self.tick_components()?);
                pending.extend(self.complete_due_surface_transitions()?);
                self.expire_pending_backend_runtimes(std::time::Instant::now());
                // Ahead of preparation, so a candidate prepared this turn first
                // drains the readiness its providers queued meanwhile.
                pending.extend(self.commit_profile_switch_when_ready());
                pending.extend(self.poll_pending_resource_preparation());
                pending.extend(self.start_queued_profile_switch());
                pending.extend(self.retry_pending_graph_reconciliation());
                pending.extend(self.advance_profile_handoff());
                let placement_requests = self.reconcile_output_placement();
                let placement_changed = !placement_requests.is_empty();
                pending.extend(placement_requests);
                if placement_changed || self.session_lock.phase().is_held() {
                    // Re-sync lock visibility on the same turn so newly mounted
                    // per-output lock UIs (from locking or hotplug while locked)
                    // map immediately without waiting for the next loop turn.
                    pending.extend(self.sync_session_lock()?);
                }
                self.enqueue_effects(std::mem::take(&mut pending));
                self.process_effects();
                if self.core.shutting_down {
                    break;
                }
                let capture_effects = self.sync_capture()?;
                self.enqueue_effects(capture_effects);
                self.flush_throttled_commands();
                self.render_components_inner()?;
                self.publish_accessibility();
                self.finish_automation_turn();
                self.yield_overflow_copies();
                self.sync_outside_dismissal_surfaces();
                self.sync_idle_inhibition();
                self.presentation_engine
                    .finish_frame()
                    .map_err(ShellRunError::Presentation)?;
                self.flush_wayland()?;
                self.mark_startup_painted();
                self.start_pending_mount_checks();
                // Rendering records template reads, so demand follows it.
                self.update_service_demand();
                let keybind_requests = self.publish_first_keybind_state()?;
                self.enqueue_effects(keybind_requests);

                let mut deadline = self.next_runtime_sleep(shell_message_backlog_likely);
                // One hidden surface per idle turn, so input arriving meanwhile
                // waits for at most one paint.
                if deadline >= IDLE_MAINTENANCE_MIN_SLEEP && loop_started >= prewarm_after {
                    if self.prewarm_hidden_surface()? {
                        self.schedule_heap_reclaim();
                        deadline = self
                            .next_runtime_sleep(shell_message_backlog_likely)
                            .min(IDLE_MAINTENANCE_MIN_SLEEP);
                    } else {
                        self.finish_startup_timeline();
                    }
                }
                #[cfg(all(target_os = "linux", target_env = "gnu"))]
                let deadline = self.reclaim_heap_when_idle(&runtime, deadline);
                #[cfg(test)]
                let deadline = self.clamp_to_replay_wake(deadline);
                if self.presentation_engine.supports_blocking_dispatch() {
                    let wait_started = self.profiling_enabled().then(std::time::Instant::now);
                    let eventfd_borrowed = self
                        .eventfd_fd
                        .as_ref()
                        .expect("eventfd must be created before shell loop")
                        .as_fd();
                    let result = self
                        .presentation_engine
                        .wait_for_events(deadline, eventfd_borrowed)
                        .map_err(ShellRunError::Presentation)?;
                    if let Some(started) = wait_started {
                        self.record_shell_profiling_stage(
                            mesh_core_debug::ProfilingStage::SchedulerIdle,
                            started.elapsed(),
                            Some(result.reason.as_str()),
                        );
                    }
                } else {
                    let sleep_for = if deadline.is_zero() {
                        DEV_WINDOW_POLL_SLEEP
                    } else if self.presentation_engine.needs_polling_dispatch() {
                        deadline.min(DEV_WINDOW_POLL_SLEEP)
                    } else {
                        deadline
                    };
                    let eventfd_borrowed = self
                        .eventfd_fd
                        .as_ref()
                        .expect("eventfd must be created before shell loop")
                        .as_fd();
                    wait_for_eventfd(sleep_for, eventfd_borrowed);
                }
            }
            Ok(())
        })();

        let shutdown_result = self.shutdown_runtime(&runtime);
        match (run_result, shutdown_result) {
            (Err(error), _) => Err(error),
            (Ok(()), Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    /// Execute the one teardown path for normal shutdown and every setup or
    /// event-loop error. Each phase is safe to repeat, and later phases still
    /// run after an earlier phase reports an error.
    fn shutdown_runtime(
        &mut self,
        runtime: &Runtime,
    ) -> Result<(), ShellRunError> {
        if self.shutdown_complete || self.shutdown_phase.is_stopped() {
            return Ok(());
        }
        self.begin_shutdown();
        self.package_jobs.cancel_all();
        let mut first_error = None;
        let discarded_before_shutdown = self.discard_scheduled_effects();

        self.advance_shutdown_phase(ShellShutdownPhase::StoppingComponents);
        self.shutdown_effects_allowed = true;
        let shutdown_requests = match self.broadcast_core_event(CoreEvent::ShuttingDown) {
            Ok(requests) => requests,
            Err(error) => {
                first_error = Some(error);
                VecDeque::new()
            }
        };
        self.enqueue_effects(shutdown_requests);
        let unmount_requests = self.unmount_components();
        self.enqueue_effects(unmount_requests);
        self.process_effects();
        self.shutdown_effects_allowed = false;

        self.cancel_profile_candidate_load();
        if let Some(mut pending) = self.pending_resource_preparation.take() {
            self.retire_profile_candidates();
            pending.resource_job.cancel();
            if let Err(error) = pending.resource_job.wait() {
                tracing::warn!("resource preparation cleanup failed: {error}");
            }
            if let Some(rollback) = pending.rollback {
                let _ = rollback.restore();
            }
            super::profile::abort_package_transaction(
                pending.package_transaction,
                pending.package_rollback,
                self,
            );
        }
        if let Some(pending) = self.pending_profile_switch.take() {
            self.abort_profile_candidate(pending, "shell runtime is shutting down".into());
        }

        self.advance_shutdown_phase(ShellShutdownPhase::StoppingProviders);
        self.presentation_engine.set_idle_inhibited(false);
        self.backend_ingress.close();
        self.shutdown_backend_runtimes(runtime);
        self.backend_supervision.clear();

        self.advance_shutdown_phase(ShellShutdownPhase::DestroyingPresentation);
        self.accessibility = None;
        self.destroy_presentation_surfaces();

        self.advance_shutdown_phase(ShellShutdownPhase::StoppingWorkers);
        self.backend_respawn = None;
        let restart_tasks = self.backend_restart_tasks.drain(..).collect::<Vec<_>>();
        for task in &restart_tasks {
            task.abort();
        }
        for state in self.backend_supervision.values_mut() {
            state.invalidate_pending_restart();
        }
        if !restart_tasks.is_empty() {
            runtime.block_on(async move {
                for task in restart_tasks {
                    let _ = task.await;
                }
            });
        }
        if let Some(pending) = self.pending_control_plane_commit.take() {
            if pending.worker.join().is_err() {
                first_error.get_or_insert_with(|| {
                    ShellRunError::Package(
                        "durable settings worker panicked during shutdown".into(),
                    )
                });
            }
        }
        if let Some(pending) = self.pending_profile_write.take() {
            if pending.worker.join().is_err() {
                first_error.get_or_insert_with(|| {
                    ShellRunError::Package("profile write worker panicked during shutdown".into())
                });
            }
            if let Some(restore) = pending.restore_pointer {
                restore.restore();
            }
        }
        self.automation = Default::default();
        for server in [self.ipc_server.take(), self.automation_server.take()]
            .into_iter()
            .flatten()
        {
            runtime.block_on(server.shutdown());
        }
        if let Some(file_watcher) = self.file_watcher.take() {
            file_watcher.stop_and_join();
        }
        self.file_watcher_tx = None;
        self.file_watcher_active = false;

        self.advance_shutdown_phase(ShellShutdownPhase::Flushing);
        let dropped_effects =
            discarded_before_shutdown.saturating_add(self.discard_scheduled_effects());
        if dropped_effects > 0 {
            self.diagnostics.record_lifecycle_error(
                "@mesh/shell",
                "shutdown_effects_discarded",
                format!(
                    "discarded {dropped_effects} shell effects after shutdown entered quiescing"
                ),
            );
        }
        self.pending_service_call_routes.clear();
        self.pending_bound_service_state.clear();
        self.bound_service_state_transactions.clear();
        self.command_throttle.clear();
        self.candidate_preview = None;
        mesh_core_render::set_resource_completion_waker(None);
        self.wake_handle.take();
        self.eventfd_fd.take();
        self.advance_shutdown_phase(ShellShutdownPhase::Stopped);
        self.shutdown_complete = true;
        tracing::info!("shell event loop stopped");
        first_error.map_or(Ok(()), Err)
    }

    fn destroy_presentation_surfaces(&mut self) {
        self.invalidate_debug_snapshot_cache();
        for index in (0..self.components.len()).rev() {
            self.destroy_all_child_surfaces(index);
            let surface_id = self.components[index].surface_id.clone();
            let module_id = self.components[index].component.id().to_string();
            self.presentation_engine.destroy_surface(&surface_id);
            self.diagnostics.unregister(&module_id, &surface_id);
            self.core.surfaces.remove(&surface_id);
            self.surfaces.remove(&surface_id);
            self.pending_popover_hides.remove(&surface_id);
            self.transfer_owned_keyboard_modes.remove(&surface_id);
        }
        for surface_id in self.core.surfaces.keys().cloned().collect::<Vec<_>>() {
            self.presentation_engine.destroy_surface(&surface_id);
        }
        self.components.clear();
        self.component_by_surface.clear();
        self.core.surfaces.clear();
        self.surfaces.clear();
        self.hover_bridge = None;
        self.pending_popover_hides.clear();
        self.transfer_owned_keyboard_modes.clear();
        self.keyboard_focus_surface = None;
        self.service_delivery_index.mark_dirty();
    }

    pub(in crate::shell) fn handle_shell_message(
        &mut self,
        pending: &mut VecDeque<SourcedRequest>,
        message: ShellMessage,
    ) -> Result<(), ShellRunError> {
        if !self.shutdown_phase.accepts_external_work() {
            tracing::debug!(phase = ?self.shutdown_phase, "rejected shell work after shutdown quiescing");
            if let ShellMessage::IpcProfileSwitch {
                profile_id,
                response,
            } = message
            {
                let _ = response.send(IpcProfileSwitchResponse::Rejected {
                    profile_id: profile_id.unwrap_or_default(),
                    generation: self.activation_generation,
                    reason: format!("shell is shutting down ({:?})", self.shutdown_phase),
                });
            } else if let ShellMessage::IpcFocus { response, .. } = message {
                let _ = response.send(super::types::IpcFocusResponse::ShuttingDown);
            } else if let ShellMessage::IpcLock { response } = message {
                let _ = response.send(IpcLockResponse::Refused {
                    reason: format!("shell is shutting down ({:?})", self.shutdown_phase),
                });
            } else if let ShellMessage::IpcAutomationGrant { response, .. }
            | ShellMessage::IpcAutomationRevoke { response, .. } = message
            {
                let _ = response.send(super::automation::GrantOutcome::Refused {
                    reason: "the shell is shutting down".into(),
                });
            } else if let ShellMessage::IpcAction { response, .. } = message {
                let _ = response.send(super::types::IpcActionResponse::Refused {
                    reason: format!("shell is shutting down ({:?})", self.shutdown_phase),
                });
            }
            return Ok(());
        }
        let message = match message {
            ShellMessage::BackendIngress(entry) => entry.take(),
            message => message,
        };
        if matches!(message, ShellMessage::Ipc(_) | ShellMessage::IpcFocus { .. }) {
            self.schedule_heap_reclaim_after_input();
        }
        let message_started = self.profiling_enabled().then(std::time::Instant::now);
        let trigger_kind = match &message {
            ShellMessage::BackendIngress(_) => unreachable!("ingress entry must be drained"),
            ShellMessage::BackendServiceUpdate { .. } => "backend_service_update",
            ShellMessage::BackendLifecycle { .. } => "backend_lifecycle",
            ShellMessage::BackendCommandResult { .. } => "backend_command_result",
            ShellMessage::BackendInterfaceEvent { .. } => "backend_interface_event",
            ShellMessage::BackendRestartDue { .. } => "backend_restart_due",
            ShellMessage::FilesystemChanged { .. } => "filesystem_changed",
            ShellMessage::FileWatcherStatus { .. } => "file_watcher_status",
            ShellMessage::FileWatcherStopped { .. } => "file_watcher_stopped",
            ShellMessage::Ipc(_) => "ipc",
            ShellMessage::IpcFocus { .. } => "ipc_focus",
            ShellMessage::IpcProfileSwitch { .. } => "ipc_profile_switch",
            ShellMessage::IpcLock { .. } => "ipc_lock",
            ShellMessage::IpcAction { .. } => "ipc_action",
            ShellMessage::Automation(_) => "automation",
            ShellMessage::IpcAutomationList { .. }
            | ShellMessage::IpcAutomationGrant { .. }
            | ShellMessage::IpcAutomationRevoke { .. } => "ipc_automation",
            ShellMessage::IpcRenderPath { .. } => "ipc_render_path",
            ShellMessage::IpcHealth { .. } => "ipc_health",
            ShellMessage::ThemePreparationFinished { .. } => "theme_preparation_finished",
            ShellMessage::ControlPlaneSettingsCommitFinished { .. } => {
                "control_plane_settings_commit_finished"
            }
            ShellMessage::PackageQueryFinished { .. } => "package_query_finished",
            ShellMessage::ProfileWriteFinished { .. } => "profile_write_finished",
            ShellMessage::ProfileCandidateLoaded { .. } => "profile_candidate_loaded",
            ShellMessage::GraphCandidateLoaded { .. } => "graph_candidate_loaded",
            ShellMessage::DependencyProbeFinished { .. } => "dependency_probe_finished",
        };
        match message {
            ShellMessage::BackendIngress(_) => unreachable!("ingress entry must be drained"),
            ShellMessage::BackendServiceUpdate {
                interface,
                provider_id,
                identity,
                event,
            } => {
                if self.capture_pending_backend_update_at_identity(
                    &interface,
                    &provider_id,
                    identity,
                    &event,
                ) || self.capture_profile_backend_update_at_identity(
                    &interface,
                    &provider_id,
                    identity,
                    &event,
                ) {
                    return Ok(());
                }
                let (provider_id, identity) =
                    self.current_incarnation_update_route(&interface, provider_id, identity);
                let provider_is_active =
                    self.backend_provider_is_active_at_identity(&interface, &provider_id, identity);
                if !provider_is_active {
                    tracing::debug!(
                        interface,
                        provider_id,
                        "ignored service update from a prepared or obsolete provider"
                    );
                    return Ok(());
                }
                let profiling_started = self.profiling_enabled().then(std::time::Instant::now);
                let event = self.normalize_service_event(event);
                if self.record_latest_service_state_at_identity(&event, identity) {
                    pending.extend(self.deliver_service_event(&event)?);
                    if let Some(started) = profiling_started {
                        self.record_backend_profiling_stage(
                            &interface,
                            &provider_id,
                            mesh_core_debug::ProfilingBackendStage::PollUpdate,
                            started.elapsed(),
                            Some("service_update"),
                        );
                    }
                }
            }
            ShellMessage::BackendLifecycle {
                interface,
                provider_id,
                identity,
                stage,
                status,
                message,
            } => self.handle_backend_lifecycle_at_identity(
                interface,
                provider_id,
                identity,
                stage,
                status,
                message,
            ),
            ShellMessage::BackendCommandResult {
                interface,
                provider_id,
                identity,
                generation,
                call_id,
                command,
                result,
                outcome,
            } => {
                let provider_is_active = (self.backend_provider_is_active_at_identity(
                    &interface,
                    &provider_id,
                    identity,
                )) && self
                    .backend_runtimes
                    .get(&interface)
                    .is_some_and(|slot| slot.generation == generation);
                if provider_is_active {
                    let contract = self.interfaces.resolve(&interface, None).compiled_contract;
                    let warnings = match (outcome, contract) {
                        (mesh_core_backend::BackendCommandOutcome::Completed, Some(contract)) => {
                            contract.method_result_warnings(&command, &result)
                        }
                        (mesh_core_backend::BackendCommandOutcome::Failed, Some(contract)) => {
                            contract.method_failure_warnings(&command, &result)
                        }
                        _ => Vec::new(),
                    };
                    if warnings.is_empty() {
                        self.record_backend_method_result(
                            interface,
                            provider_id,
                            call_id,
                            command,
                            result.clone(),
                            outcome,
                        );
                        self.complete_service_call_route(call_id, outcome.as_str(), &result);
                    } else {
                        let message = warnings.join("; ");
                        tracing::warn!(
                            interface,
                            provider_id,
                            command,
                            error = %message,
                            "rejected service command result with invalid contract payload"
                        );
                        self.diagnostics.record_lifecycle_error(
                            provider_id.clone(),
                            "invalid_service_command_result",
                            message.clone(),
                        );
                        let invalid_result = serde_json::json!({
                            "ok": false,
                            "status": "invalid_service_command_result",
                            "error": message,
                        });
                        self.record_backend_method_result(
                            interface,
                            provider_id,
                            call_id,
                            command,
                            invalid_result.clone(),
                            mesh_core_backend::BackendCommandOutcome::Failed,
                        );
                        self.complete_service_call_route(
                            call_id,
                            "invalid_service_command_result",
                            &invalid_result,
                        );
                    }
                } else {
                    let stale_status = if self
                        .backend_runtimes
                        .get(&interface)
                        .is_some_and(|slot| slot.generation != generation)
                    {
                        "stale_generation"
                    } else if self.backend_runtimes.get(&interface).is_some_and(|slot| {
                        slot.identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .activation_generation
                            != identity.activation_generation
                    }) {
                        "stale_activation_generation"
                    } else if self.backend_runtimes.get(&interface).is_some_and(|slot| {
                        slot.identity
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .provider_epoch
                            != identity.provider_epoch
                    }) {
                        "stale_provider_epoch"
                    } else {
                        "stale_provider"
                    };
                    self.complete_service_call_route(
                        call_id,
                        stale_status,
                        &serde_json::json!({
                            "ok": false,
                            "status": stale_status,
                            "error": "backend activation or provider epoch is no longer active",
                        }),
                    );
                }
            }
            ShellMessage::BackendInterfaceEvent {
                interface,
                provider_id,
                identity,
                name,
                payload,
                generation,
            } => {
                pending.extend(self.broadcast_backend_interface_event_at_identity(
                    interface,
                    provider_id,
                    identity,
                    name,
                    payload,
                    generation,
                )?);
            }
            ShellMessage::BackendRestartDue {
                interface,
                provider_id,
                identity,
                restart_generation,
            } => {
                self.handle_backend_restart_due_at_identity(
                    &interface,
                    &provider_id,
                    identity,
                    restart_generation,
                );
            }
            ShellMessage::FilesystemChanged { generation, paths } => {
                if generation <= self.file_watch_set.generation {
                    self.schedule_reload_checks_now();
                    if generation == self.file_watch_set.generation
                        && let Some(paths) = paths.as_deref()
                        && self.filesystem_change_is_settings_only(paths)
                    {
                        if self.pending_control_plane_commit.is_some()
                            || self.pending_profile_write.is_some()
                        {
                            self.pending_profile_file_reconciliation = true;
                        } else if !self.configured_profile_matches_authoring() {
                            pending.extend(self.reconcile_installed_graph());
                        }
                    } else if generation < self.file_watch_set.generation {
                        self.pending_graph_reconciliation = true;
                        pending.extend(self.retry_pending_graph_reconciliation());
                    } else {
                        pending.extend(self.reconcile_installed_graph());
                    }
                }
            }
            ShellMessage::FileWatcherStatus {
                generation,
                active,
                watched_paths,
            } => {
                if generation == self.file_watch_set.generation {
                    self.file_watcher_active = active;
                    if active {
                        self.diagnostics
                            .resolve_lifecycle_error("@mesh/shell", "file_watcher");
                        tracing::debug!(generation, watched_paths, "file watcher is healthy");
                    } else {
                        let message = format!(
                            "watch generation {generation} has no existing directories; bounded metadata polling is active"
                        );
                        self.diagnostics.record_lifecycle_error(
                            "@mesh/shell",
                            "file_watcher",
                            message,
                        );
                        tracing::warn!(generation, "file watcher has no active directories");
                    }
                }
            }
            ShellMessage::FileWatcherStopped { generation } => {
                if generation == self.file_watch_set.generation {
                    let was_active = self.file_watcher_active;
                    tracing::warn!(
                        generation,
                        "file watcher stopped; bounded reload polling remains active"
                    );
                    self.file_watcher_active = false;
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/shell",
                        "file_watcher",
                        format!(
                            "watch generation {generation} stopped; using bounded metadata polling"
                        ),
                    );
                    if was_active {
                        self.schedule_reload_checks_now();
                    }
                }
            }
            ShellMessage::Ipc(request) => {
                if matches!(
                    request,
                    CoreRequest::ShowSurface { .. } | CoreRequest::ToggleSurface { .. }
                ) {
                    self.user_activation = Some(UserActivation {
                        source: UserActivationSource::Ipc,
                        at: std::time::Instant::now(),
                    });
                }
                pending.push_back(request.into());
            }
            ShellMessage::IpcFocus {
                surface_id,
                response,
            } => {
                use super::types::IpcFocusResponse;
                let result = match self.try_resolve_surface_targets(surface_id) {
                    Ok(targets) => {
                        if let Some(surface_id) = targets.into_iter().next() {
                            pending.push_back(CoreRequest::FocusSurface { surface_id }.into());
                        }
                        IpcFocusResponse::Queued
                    }
                    Err(id) => IpcFocusResponse::UnknownSurface(id),
                };
                let _ = response.send(result);
            }
            ShellMessage::IpcProfileSwitch {
                profile_id,
                response,
            } => match profile_id.or_else(|| self.next_profile_id()) {
                Some(profile_id) => {
                    pending.extend(self.apply_switch_profile_with_ack(&profile_id, Some(response)))
                }
                None => {
                    let _ = response.send(super::types::IpcProfileSwitchResponse::Rejected {
                        profile_id: String::new(),
                        generation: self.activation_generation,
                        reason: "no other shell profile is installed".into(),
                    });
                }
            },
            ShellMessage::IpcLock { response } => {
                pending.extend(self.apply_ipc_lock(response)?);
            }
            ShellMessage::IpcAction {
                surface,
                action,
                response,
            } => {
                let (outcome, requests) = self.apply_ipc_action(&surface, &action)?;
                pending.extend(requests);
                let _ = response.send(outcome);
            }
            ShellMessage::Automation(inbound) => self.receive_automation(inbound),
            ShellMessage::IpcAutomationList { response } => {
                let (clients, requests) = self.automation_clients();
                let _ = response.send(serde_json::json!({
                    "ok": true,
                    "available": self.automation.socket_active,
                    "clients": clients,
                    "requests": requests,
                }));
            }
            ShellMessage::IpcAutomationGrant {
                client,
                scopes,
                response,
            } => self.grant_automation_client(&client, scopes, response),
            ShellMessage::IpcAutomationRevoke { client, response } => {
                let _ = self.revoke_automation_client(&client, Some(response));
            }
            ShellMessage::IpcRenderPath { response } => {
                let _ = response.send(self.presentation_engine.render_path_report());
            }
            ShellMessage::IpcHealth { response } => {
                let _ = response.send(self.module_health_report());
            }
            ShellMessage::ThemePreparationFinished { result } => {
                let Some(preparing) = self.pending_control_plane_commit.take() else {
                    tracing::warn!(
                        "ignored theme preparation completion without a pending request"
                    );
                    return Ok(());
                };
                let call_ids = preparing.call_ids;
                let outcome = if preparing.worker.join().is_err() {
                    Err("theme preparation worker panicked".to_string())
                } else if preparing.preparation_guard.as_ref().is_none_or(
                    |(graph, activation, revision, profile)| {
                        self.installed_module_graph
                            .as_ref()
                            .map(InstalledModuleGraph::revision)
                            != Some(*graph)
                            || self.activation_generation != *activation
                            || self.control_plane_revision != *revision
                            || self.active_profile_id != *profile
                    },
                ) {
                    Err("theme preparation became stale before commit".to_string())
                } else {
                    result.and_then(|(candidate, prepared)| {
                        let settings = mesh_core_config::resolve_shell_locale_settings(
                            candidate.store.shell(),
                        );
                        let graph = self
                            .installed_module_graph
                            .as_ref()
                            .expect("guard checked graph");
                        let fingerprint = theme::theme_source_fingerprint_for(&settings, graph)
                            .map_err(|error| error.to_string())?;
                        if prepared.watch.fingerprint != Some(fingerprint) {
                            return Err("theme source changed during preparation".to_string());
                        }
                        let mut theme = prepared.engine;
                        theme.update_active(|active| {
                            crate::shell::discovery::apply_font_registry_tokens(
                                active,
                                &self.font_registry,
                            );
                        });
                        self.commit_control_plane_settings(
                            candidate,
                            Some((theme, prepared.watch)),
                            None,
                            true,
                            false,
                        )
                        .map_err(|error| error.to_string())
                    })
                };
                match outcome {
                    Ok(effects) => {
                        pending.extend(effects);
                        if let Some(commit) = self.pending_control_plane_commit.as_mut() {
                            commit.call_ids.extend(call_ids);
                        } else {
                            for call_id in call_ids {
                                self.settle_core_service_call(call_id, Ok(()));
                            }
                            self.release_parked_durable_writes();
                        }
                    }
                    Err(error) => {
                        self.diagnostics.record_lifecycle_error(
                            "@mesh/settings",
                            "theme_preparation_rejected",
                            error.clone(),
                        );
                        for call_id in call_ids {
                            self.settle_core_service_call(call_id, Err(error.clone()));
                        }
                        self.release_parked_durable_writes();
                    }
                }
            }
            ShellMessage::GraphCandidateLoaded { ticket, result } => {
                pending.extend(self.finish_graph_candidate_load(ticket, result));
            }
            ShellMessage::ProfileCandidateLoaded { ticket, result } => {
                pending.extend(self.finish_profile_candidate_load(ticket, result));
            }
            ShellMessage::DependencyProbeFinished { ticket, results } => {
                self.finish_dependency_probe(ticket, results);
            }
            ShellMessage::ControlPlaneSettingsCommitFinished { result } => {
                let Some(pending_commit) = self.pending_control_plane_commit.take() else {
                    tracing::warn!("ignored durable settings completion without a pending commit");
                    return Ok(());
                };
                let call_ids = pending_commit.call_ids;
                let outcome = if pending_commit.worker.join().is_err() {
                    let message = "durable settings worker panicked before acknowledgement";
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/settings",
                        "control_plane_commit_worker_panicked",
                        message,
                    );
                    Err(message.to_string())
                } else {
                    match result.and_then(|commit| {
                        self.commit_control_plane_batch(
                            commit,
                            pending_commit.theme,
                            pending_commit.locale,
                            pending_commit.theme_effect,
                            pending_commit.locale_effect,
                        )
                        .map_err(|error| error.to_string())
                    }) {
                        Ok(effects) => {
                            pending.extend(effects);
                            Ok(())
                        }
                        Err(error) => {
                            self.diagnostics.record_lifecycle_error(
                                "@mesh/settings",
                                "control_plane_commit_rejected",
                                error.clone(),
                            );
                            Err(error)
                        }
                    }
                };
                for call_id in call_ids {
                    self.settle_core_service_call(call_id, outcome.clone());
                }
                self.release_parked_durable_writes();
            }
            ShellMessage::PackageQueryFinished { call_id, result } => {
                self.finish_package_query(call_id, result);
            }
            ShellMessage::ProfileWriteFinished { operation, result } => {
                let Some(pending_write) = self.pending_profile_write.take() else {
                    tracing::warn!("ignored profile write completion without a pending write");
                    return Ok(());
                };
                let call_ids = pending_write.call_ids;
                let worker = pending_write.worker.join();
                if let Some(restore) = pending_write.restore_pointer {
                    restore.restore();
                }
                let outcome = if worker.is_err() {
                    let message = "profile write worker panicked before acknowledgement";
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/settings",
                        "profile_write_worker_panicked",
                        message,
                    );
                    Err(message.to_string())
                } else if matches!(operation, ProfileWriteOperation::Package) {
                    let outcome = self.finish_package_write().and(result).and_then(|prepared| {
                        let DurableProfileWriteResult::Package(change) = prepared else {
                            return Err("missing package transaction".to_owned());
                        };
                        self.publish_package(*change)
                            .map(|requests| pending.extend(requests))
                            .map_err(|error| error.to_string())
                    });
                    if let Err(message) = &outcome {
                        self.diagnostics.record_lifecycle_error(
                            "@mesh/shell",
                            "package_change_rejected",
                            message.clone(),
                        );
                    }
                    outcome
                } else {
                    let outcome = result.as_ref().map(|_| ()).map_err(Clone::clone);
                    pending.extend(self.complete_profile_write(operation, result));
                    outcome
                };
                for call_id in call_ids {
                    self.settle_core_service_call(call_id, outcome.clone());
                }
                self.release_parked_durable_writes();
            }
        }
        if let Some(started) = message_started {
            self.record_shell_profiling_stage(
                mesh_core_debug::ProfilingStage::RuntimeUpdateHandling,
                started.elapsed(),
                Some(trigger_kind),
            );
        }
        Ok(())
    }

    fn filesystem_change_is_settings_only(&self, paths: &[PathBuf]) -> bool {
        let profile_path = mesh_core_module::package::ProfilePaths::from_root_graph(
            &self.installed_module_graph_path(),
        )
        .ok()
        .and_then(|paths| {
            self.active_profile_id
                .as_ref()
                .and_then(|id| paths.profile_path(id).ok())
        });
        !paths.is_empty()
            && paths.iter().all(|path| {
                std::iter::once(&self.settings_watch.path)
                    .chain(profile_path.iter())
                    .any(|settings_path| settings_write_path_matches(path, settings_path))
            })
    }

    fn file_watch_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut push_path = |path: PathBuf| {
            if !path.as_os_str().is_empty() {
                paths.push(path);
            }
        };

        let graph_path = self.installed_module_graph_path();
        push_path(graph_path.clone());
        push_path(graph_path.with_file_name("mesh.lock"));
        if let Ok(profile_paths) =
            mesh_core_module::package::ProfilePaths::from_root_graph(&graph_path)
        {
            push_path(profile_paths.active_profile_path());
            push_path(profile_paths.profiles_dir());
            if let Some(profile_id) = &self.active_profile_id
                && let Ok(path) = profile_paths.profile_path(profile_id)
            {
                push_path(path);
            }
        }
        push_path(self.theme_watch.path.clone());
        push_path(self.settings_watch.path.clone());
        for path in &self.module_dirs {
            push_path(path.clone());
        }
        for module in self.modules.values() {
            push_path(module.path.clone());
            push_path(module.manifest_path.clone());
        }
        for runtime in &self.components {
            for (path, _) in &runtime.source_paths {
                push_path(path.clone());
            }
        }

        if let Some(graph) = &self.installed_module_graph {
            for module in graph.modules() {
                push_path(PathBuf::from(&module.path));
                push_path(module.manifest_path.clone());
            }
            for theme in graph.theme_catalog().iter() {
                for mode in theme.modes.values() {
                    push_path(mode.source.candidate_path());
                }
            }
            for resource in graph
                .contributed_icons()
                .iter()
                .chain(graph.contributed_fonts())
            {
                push_path(resource.source.manifest_path.clone());
                if let Some(root) = resource.source.manifest_path.parent() {
                    push_path(root.join(&resource.path));
                }
            }
            for catalog in graph.contributed_i18n() {
                push_path(catalog.source.manifest_path.clone());
                if let Some(root) = catalog.source.manifest_path.parent() {
                    push_path(root.join(&catalog.path));
                }
            }
            for schema in graph.settings_schemas() {
                push_path(schema.source.manifest_path.clone());
                if let Some(entry) = &schema.settings_page
                    && let Some(root) = schema.source.manifest_path.parent()
                {
                    push_path(root.join(entry));
                }
            }
            for source in graph
                .frontend_entrypoints()
                .iter()
                .map(|entry| (&entry.source, entry.path.as_str()))
                .chain(
                    graph
                        .frontend_surfaces()
                        .iter()
                        .map(|surface| (&surface.source, surface.path.as_str())),
                )
                .chain(
                    graph
                        .contributed_layouts()
                        .iter()
                        .map(|layout| (&layout.source, layout.path.as_str())),
                )
                .chain(
                    graph
                        .contributed_libraries()
                        .iter()
                        .map(|library| (&library.source, library.path.as_str())),
                )
            {
                push_path(source.0.manifest_path.clone());
                if let Some(root) = source.0.manifest_path.parent() {
                    push_path(root.join(source.1));
                }
            }
            if let Ok((catalogs, _)) = graph.locale_catalog_sources() {
                for catalog in catalogs {
                    push_path(catalog.path);
                }
            }
        }

        // Host icon, font and data directories are left out: no reload path
        // reads them, icon lookups compare their modification times, and every
        // program that writes to `~/.local/share` would reload the graph.
        for asset in self
            .resource_snapshot
            .icon_assets
            .iter()
            .chain(self.resource_snapshot.font_assets.iter())
        {
            push_path(asset.handle.candidate_path());
        }
        paths
    }

    /// Reconcile the worker with the inputs of the latest active catalog,
    /// profile, resource snapshot, theme, and mounted component graph. The
    /// worker owns the inotify descriptors; this shell-side generation is the
    /// authority for watcher status; delayed change events remain reload hints.
    pub(in crate::shell) fn reconcile_file_watcher(&mut self) {
        let paths = file_watch::WatchSet::new(0, self.file_watch_paths()).paths;
        let paths_changed = self.file_watch_set.paths != paths;
        let generation = if !paths_changed {
            self.file_watch_set.generation
        } else {
            self.file_watch_set.generation.saturating_add(1)
        };
        let watch_set = file_watch::WatchSet::new(generation, paths);
        let Some(tx) = self.file_watcher_tx.clone() else {
            self.file_watch_set = watch_set;
            return;
        };
        let Some(wake) = self.wake_handle.clone() else {
            self.file_watch_set = watch_set;
            return;
        };

        if !paths_changed {
            return;
        }

        self.file_watch_set = watch_set.clone();
        self.file_watcher_active = false;
        if paths_changed
            && let Some(watcher) = self.file_watcher.as_ref()
            && watcher.replace(watch_set.clone())
        {
            self.schedule_reload_checks_now();
            return;
        }
        if let Some(watcher) = self.file_watcher.take() {
            watcher.stop_and_join();
        }
        self.file_watcher = file_watch::spawn_file_watcher(watch_set, tx, wake);
        if self.file_watcher.is_none() {
            self.diagnostics.record_lifecycle_error(
                "@mesh/shell",
                "file_watcher",
                "could not start managed file watcher; using bounded metadata polling",
            );
        }
        self.schedule_reload_checks_now();
    }

    /// Interval of the bounded metadata-poll fallback for hot reload. While
    /// the managed watcher reports healthy it delivers changes directly, so
    /// the poll only has to catch a lost event and runs far less often.
    pub(in crate::shell) fn reload_poll_interval(&self, unwatched: Duration) -> Duration {
        if self.file_watcher_active {
            unwatched.max(WATCHED_RELOAD_POLL_INTERVAL)
        } else {
            unwatched
        }
    }

    pub(in crate::shell) fn next_reload_check(
        &self,
        now: std::time::Instant,
        unwatched: Duration,
    ) -> std::time::Instant {
        if self.file_watcher_active && self.next_watch_reconcile > now {
            self.next_watch_reconcile
        } else {
            now + self.reload_poll_interval(unwatched)
        }
    }

    fn schedule_reload_checks_now(&mut self) {
        let now = std::time::Instant::now();
        self.next_theme_reload_check = now;
        self.next_shell_settings_reload_check = now;
        self.next_frontend_reload_check = now;
        self.next_watch_reconcile = now;
    }
}

/// Watch-set maintenance interval without a healthy watcher.
const WATCH_RECONCILE_INTERVAL: Duration = Duration::from_secs(1);
/// Watch-set safety reconcile while the managed watcher is healthy. Graph,
/// profile, theme and reload commits reconcile the set themselves; the timer
/// only catches inputs that changed some other way.
const WATCHED_RECONCILE_INTERVAL: Duration = Duration::from_secs(10);
/// Metadata-poll fallback interval while the managed file watcher is healthy.
const WATCHED_RELOAD_POLL_INTERVAL: Duration = Duration::from_secs(2);

fn wait_for_eventfd(timeout: Duration, eventfd_fd: std::os::unix::io::BorrowedFd<'_>) {
    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::io::read as eventfd_read;

    let timeout_ms = mesh_core_presentation::poll_timeout_ms(timeout);
    let mut fds = [PollFd::new(
        &eventfd_fd,
        PollFlags::IN | PollFlags::ERR | PollFlags::HUP,
    )];
    let ready = match poll(&mut fds, timeout_ms) {
        Ok(0) | Err(rustix::io::Errno::INTR) => false,
        Ok(_) => fds[0]
            .revents()
            .intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP),
        Err(err) => {
            tracing::warn!("eventfd wait failed: {err}");
            false
        }
    };
    if ready {
        let mut counter = [0u8; 8];
        let _ = eventfd_read(&eventfd_fd, &mut counter);
    }
}

fn settings_write_path_matches(path: &std::path::Path, settings: &std::path::Path) -> bool {
    if path == settings {
        return true;
    }
    if path.parent() != settings.parent() {
        return false;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name == ".mesh-control-plane.lock" {
        return true;
    }
    let Some(target) = settings.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.strip_prefix(&format!(".{target}.tmp-"))
        .and_then(|suffix| suffix.split_once('-'))
        .is_some_and(|(pid, sequence)| {
            !pid.is_empty()
                && !sequence.is_empty()
                && pid.bytes().all(|byte| byte.is_ascii_digit())
                && sequence.bytes().all(|byte| byte.is_ascii_digit())
        })
}

#[derive(Default)]
struct CoalescedShellMessages {
    messages: Vec<ShellMessage>,
    backend_update_index: HashMap<String, HashMap<String, usize>>,
    filesystem_change_generations: HashMap<u64, usize>,
}

impl CoalescedShellMessages {
    fn push(&mut self, message: ShellMessage) {
        let message = match message {
            ShellMessage::BackendIngress(entry) => entry.take(),
            message => message,
        };
        if let ShellMessage::FilesystemChanged { generation, paths } = &message {
            if let Some(index) = self.filesystem_change_generations.get(generation).copied() {
                if let ShellMessage::FilesystemChanged {
                    paths: existing, ..
                } = &mut self.messages[index]
                {
                    match (existing.as_mut(), paths) {
                        (Some(existing_paths), Some(paths)) => {
                            existing_paths.extend(paths.iter().cloned());
                            existing_paths.sort();
                            existing_paths.dedup();
                            if existing_paths.len() > 1024 {
                                *existing = None;
                            }
                        }
                        _ => *existing = None,
                    }
                }
                return;
            }
            self.filesystem_change_generations
                .insert(*generation, self.messages.len());
        }

        if let ShellMessage::BackendServiceUpdate {
            interface,
            provider_id,
            identity,
            ..
        } = &message
        {
            let provider_key = format!("{provider_id}:{identity:?}");
            if let Some(index) = self
                .backend_update_index
                .get(interface.as_str())
                .and_then(|providers| providers.get(&provider_key))
                .copied()
            {
                self.messages[index] = message;
                return;
            }
            self.backend_update_index
                .entry(interface.clone())
                .or_default()
                .insert(provider_key, self.messages.len());
        } else {
            // Lifecycle, command-result, named interface-event, IPC, and
            // filesystem messages are ordering barriers. Updates after one
            // must not replace a slot before it, otherwise consumers can see
            // the newest state before an event that was emitted against the
            // older state.
            self.backend_update_index.clear();
        }

        self.messages.push(message);
    }

    fn into_vec(self) -> Vec<ShellMessage> {
        self.messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filesystem_coalescing_preserves_paths_and_unknown_events() {
        let mut coalesced = CoalescedShellMessages::default();
        for path in ["settings.json", "module.json", "settings.json"] {
            coalesced.push(ShellMessage::FilesystemChanged {
                generation: 1,
                paths: Some(vec![PathBuf::from(path)]),
            });
        }
        let ShellMessage::FilesystemChanged { paths, .. } = &coalesced.messages[0] else {
            panic!("expected filesystem notification");
        };
        assert_eq!(paths.as_ref().unwrap(), &vec![PathBuf::from("module.json"), PathBuf::from("settings.json")]);
        coalesced.push(ShellMessage::FilesystemChanged { generation: 1, paths: None });
        coalesced.push(ShellMessage::FilesystemChanged { generation: 1, paths: Some(vec![PathBuf::from("settings.json")]) });
        assert!(matches!(&coalesced.messages[0], ShellMessage::FilesystemChanged { paths: None, .. }));
    }

    #[test]
    fn settings_notifications_cover_only_the_target_and_its_write_files() {
        let settings = std::path::Path::new("/config/profiles/glass.json");
        for name in ["glass.json", ".glass.json.tmp-123-4", ".mesh-control-plane.lock"] {
            assert!(settings_write_path_matches(&settings.with_file_name(name), settings));
        }
        for path in ["/config/profiles/other.json", "/config/profiles/.glass.json.tmp-no-pid", "/other/glass.json", "/config/profiles/module.json"] {
            assert!(!settings_write_path_matches(std::path::Path::new(path), settings));
        }
    }

    fn backend_update(interface: &str, provider_id: &str, value: i64) -> ShellMessage {
        ShellMessage::BackendServiceUpdate {
            interface: interface.to_string(),
            provider_id: provider_id.to_string(),
            identity: BackendIdentity::default(),
            event: ServiceEvent::Updated {
                service: interface.to_string(),
                source_module: provider_id.to_string(),
                payload: serde_json::json!({ "value": value }),
            },
        }
    }

    #[test]
    fn coalesced_shell_messages_keep_latest_backend_update_per_provider() {
        let mut coalesced = CoalescedShellMessages::default();
        coalesced.push(backend_update("mesh.audio", "@mesh/pipewire-audio", 1));
        coalesced.push(backend_update("mesh.audio", "@mesh/pipewire-audio", 2));
        coalesced.push(backend_update("mesh.audio", "@mesh/pulseaudio-audio", 3));

        let messages = coalesced.into_vec();
        assert_eq!(messages.len(), 2);
        let ShellMessage::BackendServiceUpdate { event, .. } = &messages[0] else {
            panic!("expected backend service update");
        };
        let ServiceEvent::Updated { payload, .. } = event else {
            panic!("expected service update event");
        };
        assert_eq!(
            payload.get("value").and_then(|value| value.as_i64()),
            Some(2)
        );
    }

    #[test]
    fn coalesced_shell_messages_keep_single_filesystem_change() {
        let mut coalesced = CoalescedShellMessages::default();
        coalesced.push(ShellMessage::FilesystemChanged {
            generation: 1,
            paths: None,
        });
        coalesced.push(ShellMessage::FilesystemChanged {
            generation: 1,
            paths: None,
        });

        let messages = coalesced.into_vec();
        assert_eq!(messages.len(), 1);
        assert!(matches!(
            messages[0],
            ShellMessage::FilesystemChanged {
                generation: 1,
                paths: None
            }
        ));
    }

    #[test]
    fn named_interface_event_is_a_backend_update_coalescing_barrier() {
        let mut coalesced = CoalescedShellMessages::default();
        coalesced.push(backend_update("mesh.audio", "@mesh/pipewire-audio", 1));
        coalesced.push(ShellMessage::BackendInterfaceEvent {
            interface: "mesh.audio".to_string(),
            provider_id: "@mesh/pipewire-audio".to_string(),
            identity: BackendIdentity::default(),
            name: "VolumeChanged".to_string(),
            payload: serde_json::json!({ "value": 1 }),
            generation: 0,
        });
        coalesced.push(backend_update("mesh.audio", "@mesh/pipewire-audio", 2));

        let messages = coalesced.into_vec();
        assert_eq!(messages.len(), 3);
        assert!(matches!(
            messages[0],
            ShellMessage::BackendServiceUpdate { .. }
        ));
        assert!(matches!(
            messages[1],
            ShellMessage::BackendInterfaceEvent { .. }
        ));
        assert!(matches!(
            messages[2],
            ShellMessage::BackendServiceUpdate { .. }
        ));
    }

    #[test]
    fn backend_updates_still_coalesce_independently_before_a_barrier() {
        let mut coalesced = CoalescedShellMessages::default();
        for value in 0..1_000 {
            coalesced.push(backend_update("mesh.audio", "@mesh/pipewire-audio", value));
        }

        let messages = coalesced.into_vec();
        assert_eq!(messages.len(), 1, "999 redundant deliveries are removed");
        let ShellMessage::BackendServiceUpdate { event, .. } = &messages[0] else {
            panic!("expected backend update");
        };
        let ServiceEvent::Updated { payload, .. } = event else {
            panic!("expected state update");
        };
        assert_eq!(payload["value"], serde_json::json!(999));
    }

    #[test]
    fn completed_backend_records_are_reaped_without_aborting_live_tasks() {
        let runtime = Runtime::new().unwrap();
        let mut shell = Shell::new();
        let finished = runtime.spawn(async {});
        let finished_bridge = runtime.spawn(async {});
        let finished_timer = runtime.spawn(async {});
        runtime.block_on(async {
            while !finished.is_finished() || !finished_bridge.is_finished() || !finished_timer.is_finished() {
                tokio::task::yield_now().await;
            }
        });
        shell.retiring_backend_runtimes.push(BackendRuntimeTasks::new(finished, finished_bridge));
        shell.backend_restart_tasks.push(finished_timer);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let live = BackendRuntimeTasks::new(
            runtime.spawn(async {}),
            runtime.spawn(async { std::future::pending::<()>().await }),
        );
        shell.retiring_backend_runtimes.push(live.clone());
        shell.backend_restart_tasks.push(runtime.spawn(async { let _ = wait.await; }));
        shell.reap_completed_backend_tasks();
        assert_eq!(shell.retiring_backend_runtimes.len(), 1);
        assert_eq!(shell.backend_restart_tasks.len(), 1);
        assert!(!live.is_finished());
        release.send(()).unwrap();
        live.abort();
        runtime.block_on(async {
            while !live.is_finished() || !shell.backend_restart_tasks[0].is_finished() {
                tokio::task::yield_now().await;
            }
        });
        shell.reap_completed_backend_tasks();
        assert!(shell.retiring_backend_runtimes.is_empty());
        assert!(shell.backend_restart_tasks.is_empty());
    }

    #[test]
    fn shutdown_quiescing_rejects_new_messages_and_requests() {
        let mut shell = Shell::new();
        assert_eq!(shell.shutdown_phase(), ShellShutdownPhase::Running);
        assert!(shell.begin_shutdown());
        assert_eq!(shell.shutdown_phase(), ShellShutdownPhase::Quiescing);
        assert!(!shell.begin_shutdown());

        let mut pending = VecDeque::new();
        let (response, mut received) = tokio::sync::oneshot::channel();
        shell
            .handle_shell_message(
                &mut pending,
                ShellMessage::IpcFocus {
                    surface_id: "bar".into(),
                    response,
                },
            )
            .unwrap();
        assert_eq!(
            received.try_recv().unwrap(),
            crate::shell::types::IpcFocusResponse::ShuttingDown
        );
        assert!(pending.is_empty());
        shell
            .handle_shell_message(
                &mut pending,
                ShellMessage::Ipc(CoreRequest::ToggleDebugOverlay),
            )
            .unwrap();
        assert!(pending.is_empty());
        shell
            .apply_request(CoreRequest::ToggleDebugOverlay)
            .unwrap();
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn input_schedules_heap_reclaim_and_further_input_postpones_it() {
        let runtime = Runtime::new().unwrap();
        let mut shell = Shell::new();
        shell.heap_reclaim_at = None;
        shell.schedule_heap_reclaim_after_input();
        let first = shell.heap_reclaim_at.expect("input schedules reclaim");
        std::thread::sleep(Duration::from_millis(2));
        shell.schedule_heap_reclaim_after_input();
        assert!(shell.heap_reclaim_at.unwrap() > first);

        shell.heap_reclaim_at = Some(std::time::Instant::now());
        shell.reclaim_heap_when_idle(&runtime, Duration::from_secs(1));
        assert_eq!(shell.heap_reclaim_at, None, "reclaim runs once per quiet period");
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn commands_that_open_panels_without_input_schedule_heap_reclaim() {
        use mesh_core_frontend_runtime::component::testing::{
            declare_action, test_frontend_component,
        };

        let mut component = test_frontend_component(
            r#"<template><box /></template>
            <script lang="luau">function open() return false end</script>"#,
        );
        declare_action(&mut component, "open", "open");
        let mut shell = Shell::new();
        let root = shell
            .register_mounted_component(Box::new(component))
            .effect_origin()
            .runtime_id;
        let mut pending = VecDeque::new();
        shell.heap_reclaim_at = None;
        shell
            .handle_shell_message(
                &mut pending,
                ShellMessage::Ipc(CoreRequest::ToggleSurface {
                    surface_id: "@test/panel".into(),
                }),
            )
            .unwrap();
        assert!(shell.heap_reclaim_at.is_some(), "IPC request");

        // `open` declines focus, so no visibility change schedules it instead.
        shell.heap_reclaim_at = None;
        shell.apply_ipc_action(&root, "open").unwrap();
        assert!(shell.heap_reclaim_at.is_some(), "IPC action or global shortcut");
    }

    #[test]
    fn shutdown_request_does_not_wait_for_idle_maintenance() {
        let mut sleeps = Vec::new();
        for run in 0..3 {
            let mut shell = Shell::new();
            let maintenance = std::time::Instant::now() + Duration::from_secs(2);
            shell.next_frontend_reload_check = maintenance;
            shell.next_theme_reload_check = maintenance;
            shell.next_shell_settings_reload_check = maintenance;
            shell.next_watch_reconcile = maintenance;
            let eventfd = rustix::event::eventfd(0, EventfdFlags::NONBLOCK).unwrap();
            let mut pending = VecDeque::new();

            let started = std::time::Instant::now();
            shell
                .handle_shell_message(&mut pending, ShellMessage::Ipc(CoreRequest::Shutdown))
                .unwrap();
            shell.enqueue_effects(pending);
            shell.process_effects();
            let sleep = shell.next_runtime_sleep(false);
            wait_for_eventfd(sleep, eventfd.as_fd());
            eprintln!(
                "shutdown idle wait run={run}: {:?}, deadline={sleep:?}",
                started.elapsed()
            );

            assert!(shell.core.shutting_down);
            sleeps.push(sleep);
        }
        assert_eq!(sleeps, vec![Duration::ZERO; 3]);
    }

    #[test]
    fn shutdown_runtime_advances_all_phases_and_is_idempotent() {
        let mut shell = Shell::new();
        let runtime = Runtime::new().unwrap();

        shell.shutdown_runtime(&runtime).unwrap();
        assert_eq!(shell.shutdown_phase(), ShellShutdownPhase::Stopped);
        assert!(shell.shutdown_complete);
        shell.shutdown_runtime(&runtime).unwrap();
        assert_eq!(shell.shutdown_phase(), ShellShutdownPhase::Stopped);
    }
}

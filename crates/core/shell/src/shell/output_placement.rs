//! Places root surfaces on outputs (spec 01 §3.3, "Outputs").
//!
//! Each loop turn compares a cheap key (output revision, `shell.outputs`,
//! and each root's placement facts); only a change resolves placement again.
//! A root's own instance takes the first resolved output; every further
//! output gets a separate component instance, `<root id>@<connector>`.

use super::*;
use mesh_core_frontend_runtime::FrontendSurfaceComponent;
use mesh_core_frontend_shell_adapter::SurfaceOutputHint;
use mesh_core_surface_policy::outputs::{
    ExclusiveSurface, OutputGeometry, OutputMode, OutputOverride, OutputPlacement,
    OutputPlacementClass, SafeAreaInsets, compute_safe_area_insets, primary_output,
    resolve_output_placement,
};
use mesh_core_surface_policy::SurfacePolicyEdge;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};

const OUTPUT_MISSING_ISSUE: &str = "surface_output_missing";

#[derive(Default)]
pub(in crate::shell) struct OutputPlacementState {
    key: Option<u64>,
    outputs_revision: Option<u64>,
    outputs: Vec<OutputGeometry>,
    /// Per-output safe-area insets reserved by visible exclusive-zone layer
    /// surfaces on each connected output.
    safe_areas: BTreeMap<String, SafeAreaInsets>,
    /// `safe_areas` changed since `mesh.settings` last published them.
    safe_areas_unpublished: bool,
    /// Per-output space taken by surfaces the shell does not own. Only a
    /// component test states any; a compositor does not report it.
    foreign_reserve: BTreeMap<String, SafeAreaInsets>,
    /// Roots whose `surface.output` names a connector that is not connected,
    /// with that connector, so the diagnostic is raised and cleared once.
    missing: BTreeMap<String, String>,
}

impl OutputPlacementState {
    #[cfg(any(test, feature = "harness"))]
    pub(in crate::shell) fn set_foreign_reserve(&mut self, output: &str, insets: SafeAreaInsets) {
        self.foreign_reserve.insert(output.to_string(), insets);
    }

    pub(in crate::shell) fn outputs(&self) -> &[OutputGeometry] {
        &self.outputs
    }

    pub(in crate::shell) fn output_size(&self, name: &str) -> Option<(u32, u32)> {
        self.outputs
            .iter()
            .find(|output| output.name == name)
            .map(|output| (output.width, output.height))
    }

    pub(in crate::shell) fn safe_area(&self, name: &str) -> SafeAreaInsets {
        self.safe_areas.get(name).copied().unwrap_or_default()
    }

    pub(in crate::shell) fn work_area_for_name(&self, name: &str) -> Option<(u32, u32)> {
        let output = self.outputs.iter().find(|output| output.name == name)?;
        Some(output.work_area(self.safe_area(name)))
    }
}

/// The surface id of a root's instance on another output.
pub(in crate::shell) fn output_instance_surface_id(root: &str, output: &str) -> String {
    format!("{root}@{output}")
}

fn placement_class(hint: &SurfaceOutputHint<'_>) -> OutputPlacementClass {
    use mesh_core_wayland::{Edge, Layer, SurfaceRole};
    match hint.role {
        SurfaceRole::Window => OutputPlacementClass::Unplaced,
        SurfaceRole::Lock => OutputPlacementClass::Lock,
        SurfaceRole::Layer if hint.layer == Layer::Background => OutputPlacementClass::Background,
        SurfaceRole::Layer if hint.visible_on_start => OutputPlacementClass::Edge(match hint.edge {
            Edge::Top => SurfacePolicyEdge::Top,
            Edge::Bottom => SurfacePolicyEdge::Bottom,
            Edge::Left => SurfacePolicyEdge::Left,
            Edge::Right => SurfacePolicyEdge::Right,
            Edge::TopLeft => SurfacePolicyEdge::TopLeft,
            Edge::TopRight => SurfacePolicyEdge::TopRight,
            Edge::BottomLeft => SurfacePolicyEdge::BottomLeft,
            Edge::BottomRight => SurfacePolicyEdge::BottomRight,
        }),
        SurfaceRole::Layer => OutputPlacementClass::Floating,
    }
}

fn output_mode(mode: mesh_core_config::OutputMode) -> OutputMode {
    match mode {
        mesh_core_config::OutputMode::Split => OutputMode::Split,
        mesh_core_config::OutputMode::Primary => OutputMode::Primary,
        mesh_core_config::OutputMode::Every => OutputMode::Every,
    }
}

impl Shell {
    fn output_placement_key(&self, outputs_revision: u64) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        outputs_revision.hash(&mut hasher);
        self.settings.outputs.primary.hash(&mut hasher);
        self.settings.outputs.mode.as_str().hash(&mut hasher);
        self.presentation_engine.input_output().hash(&mut hasher);
        self.session_lock.phase().is_held().hash(&mut hasher);
        if let Some(handoff) = &self.profile_handoff {
            handoff.retiring().hash(&mut hasher);
        }
        for runtime in &self.components {
            runtime.surface_id.hash(&mut hasher);
            runtime.output_root.hash(&mut hasher);
            self.surface_visible(&runtime.surface_id).hash(&mut hasher);
            runtime.component.surface_output_hint().hash(&mut hasher);
            self.surfaces
                .get(&runtime.surface_id)
                .map(|surface| (surface.role, surface.edge, surface.exclusive_zone))
                .hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Re-resolve output placement when outputs, `shell.outputs` or a root's
    /// placement changed since the last turn; otherwise return at once.
    pub(in crate::shell) fn reconcile_output_placement(&mut self) -> VecDeque<SourcedRequest> {
        let outputs_revision = self.presentation_engine.outputs_revision();
        let key = self.output_placement_key(outputs_revision);
        if self.output_placement.key == Some(key) {
            return VecDeque::new();
        }
        let mut requests = VecDeque::new();
        let mut outputs_changed = false;
        if self.output_placement.outputs_revision != Some(outputs_revision) {
            let outputs = self.presentation_engine.outputs();
            outputs_changed = outputs != self.output_placement.outputs;
            self.output_placement.outputs = outputs;
            self.output_placement.outputs_revision = Some(outputs_revision);
        }
        requests.extend(self.apply_output_placement());
        self.reconcile_output_safe_areas_inner();
        requests.extend(self.publish_output_state(outputs_changed));
        // Mounting and retiring instances changes the key; record the settled
        // one so the next turn is quiet.
        self.output_placement.key = Some(self.output_placement_key(outputs_revision));
        requests
    }

    /// Recompute per-output safe-area insets from visible exclusive-zone layer
    /// surfaces, push updates to affected components, and republish
    /// `mesh.settings` when any output's insets changed.
    pub(in crate::shell) fn reconcile_output_safe_areas(&mut self) -> VecDeque<SourcedRequest> {
        self.reconcile_output_safe_areas_inner();
        self.publish_output_state(false)
    }

    /// Publish `mesh.settings`, which carries the connected outputs with their
    /// safe areas. During a profile handoff the insets pass through the
    /// outgoing panels leaving and each new one arriving; the end of the
    /// handoff changes the placement key, which publishes the settled ones.
    fn publish_output_state(&mut self, outputs_changed: bool) -> VecDeque<SourcedRequest> {
        let safe_areas_settled =
            self.output_placement.safe_areas_unpublished && self.profile_handoff.is_none();
        if !outputs_changed && !safe_areas_settled {
            return VecDeque::new();
        }
        self.output_placement.safe_areas_unpublished = false;
        match self.sync_settings_service_state() {
            Ok(requests) => requests,
            Err(error) => {
                tracing::warn!(%error, "publishing connected outputs failed");
                VecDeque::new()
            }
        }
    }

    fn compute_output_safe_areas(&self) -> BTreeMap<String, SafeAreaInsets> {
        let retiring = self
            .profile_handoff
            .as_ref()
            .map(|handoff| handoff.retiring().iter().cloned().collect::<HashSet<_>>())
            .unwrap_or_default();
        let foreign = self
            .output_placement
            .foreign_reserve
            .iter()
            .flat_map(|(output, insets)| {
                [
                    (SurfacePolicyEdge::Top, insets.top),
                    (SurfacePolicyEdge::Right, insets.right),
                    (SurfacePolicyEdge::Bottom, insets.bottom),
                    (SurfacePolicyEdge::Left, insets.left),
                ]
                .map(|(edge, zone)| ExclusiveSurface {
                    output,
                    edge,
                    exclusive_zone: i32::try_from(zone).unwrap_or(i32::MAX),
                    visible: true,
                })
            });
        let exclusive_surfaces: Vec<ExclusiveSurface<'_>> = self
            .components
            .iter()
            .filter_map(|runtime| {
                if retiring.contains(runtime.surface_id.as_str())
                    || runtime.parent.popup_config.is_some()
                    || runtime.parent.popup_parent_surface.is_some()
                {
                    return None;
                }
                let output = runtime.output.as_deref()?;
                let surface = self.surfaces.get(&runtime.surface_id)?;
                if surface.role != mesh_core_wayland::SurfaceRole::Layer {
                    return None;
                }
                let edge = match surface.edge? {
                    mesh_core_wayland::Edge::Top => SurfacePolicyEdge::Top,
                    mesh_core_wayland::Edge::Bottom => SurfacePolicyEdge::Bottom,
                    mesh_core_wayland::Edge::Left => SurfacePolicyEdge::Left,
                    mesh_core_wayland::Edge::Right => SurfacePolicyEdge::Right,
                    mesh_core_wayland::Edge::TopLeft => SurfacePolicyEdge::TopLeft,
                    mesh_core_wayland::Edge::TopRight => SurfacePolicyEdge::TopRight,
                    mesh_core_wayland::Edge::BottomLeft => SurfacePolicyEdge::BottomLeft,
                    mesh_core_wayland::Edge::BottomRight => SurfacePolicyEdge::BottomRight,
                };
                Some(ExclusiveSurface {
                    output,
                    edge,
                    exclusive_zone: surface.exclusive_zone,
                    visible: self.surface_visible(&runtime.surface_id),
                })
            })
            .chain(foreign)
            .collect();
        self.output_placement
            .outputs
            .iter()
            .map(|output| {
                (
                    output.name.clone(),
                    compute_safe_area_insets(output, &exclusive_surfaces),
                )
            })
            .collect()
    }

    fn reconcile_output_safe_areas_inner(&mut self) {
        let next = self.compute_output_safe_areas();
        self.output_placement.safe_areas_unpublished |= next != self.output_placement.safe_areas;
        self.output_placement.safe_areas = next;
        for runtime in &mut self.components {
            if runtime.pinned_theme.is_some() {
                continue;
            }
            let (safe_area, work_area) = match runtime.output.as_deref() {
                Some(output) => (
                    self.output_placement.safe_area(output),
                    self.output_placement.work_area_for_name(output),
                ),
                None => (SafeAreaInsets::default(), None),
            };
            runtime.component.set_surface_safe_area(safe_area, work_area);
        }
    }

    fn apply_output_placement(&mut self) -> VecDeque<SourcedRequest> {
        let outputs = self.output_placement.outputs.clone();
        let configured_primary = self.settings.outputs.primary.clone();
        let mode = output_mode(self.settings.outputs.mode);
        let primary = primary_output(&outputs, configured_primary.as_deref())
            .map(|index| outputs[index].name.clone());
        let input_output = self.presentation_engine.input_output();
        let lock_held = self.session_lock.phase().is_held();
        let retiring = self
            .profile_handoff
            .as_ref()
            .map(|handoff| handoff.retiring().iter().cloned().collect::<HashSet<_>>())
            .unwrap_or_default();

        let visible = self
            .core
            .surfaces
            .iter()
            .filter(|(_, state)| state.visible)
            .map(|(id, _)| id.to_string())
            .collect::<HashSet<_>>();
        // Extra instance id -> (root id, output).
        let mut wanted = BTreeMap::<String, (String, String)>::new();
        let mut missing = BTreeMap::<String, String>::new();
        let mut moved = Vec::new();
        for runtime in &mut self.components {
            if runtime.output_root.is_some() || retiring.contains(runtime.surface_id.as_str()) {
                continue;
            }
            let Some(hint) = runtime.component.surface_output_hint() else {
                continue;
            };
            let runtime_visible = visible.contains(runtime.surface_id.as_str());
            let placement = if hint.role == mesh_core_wayland::SurfaceRole::Lock {
                if lock_held {
                    resolve_output_placement(
                        &outputs,
                        configured_primary.as_deref(),
                        None,
                        mode,
                        OutputPlacementClass::Lock,
                        &OutputOverride::Follow,
                    )
                } else {
                    // While unlocked, keep the root instance on the primary
                    // output without mounting idle per-output lock UIs.
                    OutputPlacement {
                        outputs: primary.iter().cloned().collect(),
                        missing_output: None,
                    }
                }
            } else {
                let class = placement_class(&hint);
                // An on-demand root follows the user while hidden; once shown
                // (an exit transition still counts) it stays where it opened.
                let active = match (class, runtime_visible) {
                    (OutputPlacementClass::Floating, true) => runtime.output.as_deref(),
                    _ => input_output.as_deref(),
                };
                resolve_output_placement(
                    &outputs,
                    configured_primary.as_deref(),
                    active,
                    mode,
                    class,
                    &OutputOverride::parse(hint.output),
                )
                .keeping_home(runtime.output.as_deref())
            };
            if let Some(connector) = &placement.missing_output {
                missing.insert(runtime.surface_id.to_string(), connector.clone());
            }
            let home = placement.home().map(str::to_string);
            if runtime.output != home {
                tracing::info!(
                    surface_id = %runtime.surface_id,
                    from = runtime.output.as_deref().unwrap_or("-"),
                    to = home.as_deref().unwrap_or("-"),
                    "surface output placement"
                );
                runtime.component.set_surface_output(home.as_deref());
                runtime.output = home;
                moved.push(runtime.surface_id.to_string());
            }
            for output in placement.extra_outputs() {
                wanted.insert(
                    output_instance_surface_id(&runtime.surface_id, output),
                    (runtime.surface_id.to_string(), output.clone()),
                );
            }
        }
        for surface_id in moved {
            if let Some(index) = self.component_index_for_surface(&surface_id) {
                // A layer is bound to its output at creation. Its old output may
                // withhold frame callbacks indefinitely (e.g. behind fullscreen).
                // Release it before another instance claims the same connector.
                if self.components[index]
                    .parent
                    .last_surface_config
                    .as_ref()
                    .is_some_and(|cfg| {
                        cfg.role == mesh_core_wayland::SurfaceRole::Layer
                            && cfg.output != self.components[index].output
                    })
                {
                    self.destroy_all_child_surfaces(index);
                    self.presentation_engine.destroy_surface(&surface_id);
                    let target = &mut self.components[index].parent;
                    target.last_surface_config = None;
                    target.known_surface_size = None;
                    target.last_region_state = None;
                    target.force_full_present = true;
                }
                self.components[index].component.request_paint();
            }
        }
        self.report_missing_outputs(missing);

        let mut requests = VecDeque::new();
        for index in (0..self.components.len()).rev() {
            let runtime = &self.components[index];
            if runtime.output_root.is_some()
                && !retiring.contains(runtime.surface_id.as_str())
                && !wanted.contains_key(runtime.surface_id.as_str())
            {
                requests.extend(self.retire_component(index, "output placement"));
            }
        }
        let existing = self
            .components
            .iter()
            .map(|runtime| runtime.surface_id.to_string())
            .collect::<HashSet<_>>();
        for (surface_id, (root, output)) in wanted {
            if !existing.contains(&surface_id) {
                requests.extend(self.mount_output_instance(&root, &surface_id, &output));
            }
        }
        requests
    }

    fn report_missing_outputs(&mut self, missing: BTreeMap<String, String>) {
        let module_of = |shell: &Self, root: &str| {
            shell
                .components
                .iter()
                .find(|runtime| runtime.surface_id == root)
                .map(|runtime| runtime.component.id().to_string())
        };
        let resolved = self
            .output_placement
            .missing
            .keys()
            .filter(|root| !missing.contains_key(*root))
            .cloned()
            .collect::<Vec<_>>();
        for root in resolved {
            if let Some(module_id) = module_of(self, &root) {
                self.diagnostics
                    .resolve_instance_issue(&module_id, &root, OUTPUT_MISSING_ISSUE);
            }
        }
        for (root, connector) in &missing {
            if self.output_placement.missing.get(root) == Some(connector) {
                continue;
            }
            let Some(module_id) = module_of(self, root) else {
                continue;
            };
            self.diagnostics.record_instance_issue_with_source(
                module_id,
                root.clone(),
                OUTPUT_MISSING_ISSUE,
                mesh_core_diagnostics::DiagnosticCategory::Validation,
                mesh_core_diagnostics::IssueSeverity::Warning,
                format!(
                    "surface.output names '{connector}', which is not connected; the surface follows shell.outputs.mode"
                ),
                None,
                None,
            );
        }
        self.output_placement.missing = missing;
    }

    /// Mount a separate instance of `root` for `output`. It reads the root's
    /// settings namespace and starts with the root's visibility.
    fn mount_output_instance(
        &mut self,
        root: &str,
        surface_id: &str,
        output: &str,
    ) -> VecDeque<SourcedRequest> {
        let Some(root_index) = self.component_index_for_surface(root) else {
            return VecDeque::new();
        };
        let module_id = self.components[root_index].component.id().to_string();
        let catalog = self.frontend_catalog.snapshot().catalog;
        let Some(entry) = catalog.module(&module_id).cloned() else {
            tracing::warn!(root, output, "no mountable entry for an output instance");
            return VecDeque::new();
        };
        let interface_catalog = Arc::new(self.interfaces.resolved_catalog());
        let mut component = FrontendSurfaceComponent::new(
            entry.compiled.clone(),
            entry.module_dir.clone(),
            self.frontend_catalog.clone(),
            interface_catalog,
            self.settings_store.clone(),
        )
        .with_effective_capabilities(self.effective_capabilities.clone())
        .with_instance_id(root)
        .with_output_instance_surface_id(surface_id)
        .with_locale_snapshot(self.locale.snapshot());
        component.set_surface_output(Some(output));
        component.set_surface_safe_area(
            self.output_placement.safe_area(output),
            self.output_placement.work_area_for_name(output),
        );
        let diagnostics = self
            .diagnostics
            .register_instance(module_id.clone(), surface_id.to_string());
        let origin = EffectOrigin {
            module_id: module_id.clone(),
            runtime_id: surface_id.to_string(),
        };
        let mounted = component
            .mount(ComponentContext {
                component_id: module_id.clone(),
                surface_id: surface_id.to_string(),
                diagnostics,
            })
            .and_then(|mut requests| {
                component.locale_changed(&self.locale)?;
                requests.extend(self.seed_frontend_services(&mut component)?);
                Ok(requests)
            });
        let component_requests = match mounted {
            Ok(requests) => requests,
            Err(error) => {
                tracing::warn!(root, output, %error, "output instance failed to mount");
                self.diagnostics.unregister(&module_id, surface_id);
                return VecDeque::new();
            }
        };
        if let Some(check) = component.take_deferred_mount_check() {
            self.pending_mount_checks.push(check);
        }
        let runtime = self.register_mounted_component(Box::new(component));
        runtime.output = Some(output.to_string());
        runtime.output_root = Some(root.to_string());
        tracing::info!(surface_id, output, "mounted output instance");
        let mut requests = origin.attribute(component_requests).collect::<VecDeque<_>>();
        let is_lock = runtime.component.surface_role() == mesh_core_wayland::SurfaceRole::Lock;
        let root_visible = self.surface_visible(root);
        if !is_lock && self.surface_visible(surface_id) != root_visible {
            match self.set_surface_visibility(surface_id.to_string(), root_visible) {
                Ok(next) => requests.extend(next),
                Err(error) => tracing::warn!(surface_id, %error, "output instance visibility"),
            }
        }
        requests
    }

    fn surface_visible(&self, surface_id: &str) -> bool {
        self.core
            .surfaces
            .get(surface_id)
            .is_some_and(|state| state.visible)
    }

    /// The per-output instances of a root surface.
    pub(in crate::shell) fn output_instances_of(&self, root: &str) -> Vec<SurfaceId> {
        self.components
            .iter()
            .filter(|runtime| runtime.output_root.as_deref() == Some(root))
            .map(|runtime| runtime.surface_id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_wayland::{Edge, Layer, SurfaceRole};

    fn hint(role: SurfaceRole, layer: Layer, visible_on_start: bool) -> SurfaceOutputHint<'static> {
        SurfaceOutputHint {
            role,
            layer,
            edge: Edge::Right,
            visible_on_start,
            output: "follow",
        }
    }

    #[test]
    fn roots_are_classified_from_static_placement() {
        assert_eq!(
            placement_class(&hint(SurfaceRole::Layer, Layer::Background, false)),
            OutputPlacementClass::Background
        );
        assert_eq!(
            placement_class(&hint(SurfaceRole::Layer, Layer::Top, true)),
            OutputPlacementClass::Edge(SurfacePolicyEdge::Right)
        );
        assert_eq!(
            placement_class(&hint(SurfaceRole::Layer, Layer::Overlay, false)),
            OutputPlacementClass::Floating
        );
        assert_eq!(
            placement_class(&hint(SurfaceRole::Window, Layer::Top, true)),
            OutputPlacementClass::Unplaced
        );
        assert_eq!(
            placement_class(&hint(SurfaceRole::Lock, Layer::Overlay, false)),
            OutputPlacementClass::Lock
        );
    }
}

mod child_surface;
mod damage;
mod internals;
mod transfer;

#[cfg(test)]
mod tests;

pub(super) use child_surface::ChildSurfaceCache;
use child_surface::*;
use damage::*;
use mesh_core_elements::Prop;

use super::runtime_tree::RetainedTreeDirtySummary;
use super::*;
use crate::component::runtime::{
    ResolvedProps, merge_reloaded_props, resolve_props, script_has_service_read,
};
use mesh_core_elements::style::SurfaceExclusiveZone;
use mesh_core_frontend_shell_adapter::{
    ServiceInterfaceEventSubscription, ServiceObservationSummary,
};

impl FrontendSurfaceComponent {
    /// Refresh the immutable motion snapshot at a settings/frame boundary.
    /// Existing non-essential work is resolved immediately when reduced motion
    /// becomes active so no stale animation or momentum invalidation survives
    /// the preference change.
    pub(super) fn refresh_motion_policy(&mut self, now: Instant) {
        let next = mesh_core_animation::MotionPolicy::new(self.settings.shell().motion.reduced);
        if next == self.motion_policy {
            return;
        }

        if next.reduced_motion {
            for (key, animation) in self.scroll_animations.drain() {
                self.scroll_offsets.insert(key, animation.target);
            }
            self.scroll_inertia.clear();
        } else if self.tooltip_visible {
            // A tooltip that was already visible should begin its authored
            // enter animation from the preference-change boundary.
            self.tooltip_appeared_at = Some(now);
        }

        self.motion_policy = next;
        self.reset_style_animations();
        self.layout_animator.snap_all();
        self.surface_envelope_reserve = None;
        self.surface_origin_shift = (0.0, 0.0);
        self.layout_animation_origin_offset = (0.0, 0.0);
        self.invalidate_style_path(ComponentDirtyFlags::STYLE_RELAYOUT);
    }

    /// Forget every running or finished transition and keyframe animation, so
    /// the next paint starts keyframes from their first frame.
    fn reset_style_animations(&mut self) {
        self.transitions.clear();
        self.keyframe_animations.clear();
        self.keyframe_rules.clear();
        self.keyframe_animation_slots.clear();
        self.keyframe_animation_lifecycles.clear();
        self.has_active_keyframe_animation = false;
        self.animation_hold = None;
    }

    /// Drop retained render/layout state so the next paint rebuilds the tree.
    fn reset_render_caches(&mut self, retain_rules: bool) {
        self.clear_component_memo();
        self.last_tree = None;
        self.last_frame_snapshot = None;
        self.last_frontend_frame = None;
        self.interaction_frame.reset();
        self.restyle_summary_key = None;
        self.cached_restyle_state_dependencies = StyleStateDependencies::default();
        self.cached_layout_state_dependencies = StyleStateDependencies::default();
        self.cached_restyle_rules_animate = false;
        if !retain_rules {
            self.cached_restyle_rules = None;
            self.cached_style_rule_index = None;
        }
        self.reported_animation_diagnostics.clear();
        self.intrinsic_layout_cache = IntrinsicLayoutCache::default();
        self.layout_state = PerSurfaceLayoutState::default();
        self.layout_animator.reset();
        self.surface_envelope_reserve = None;
        self.surface_origin_shift = (0.0, 0.0);
        self.layout_animation_origin_offset = (0.0, 0.0);
        self.retained_tree = RetainedWidgetTree::default();
        self.retained_display_list = RetainedDisplayList::default();
        self.pending_service_template_nodes = None;
        self.pending_service_binding_readers.clear();
        self.child_display_lists.get_mut().clear();
        #[cfg(test)]
        {
            self.focused_proof_snapshot = None;
        }
        self.last_visual_commands = None;
    }

    fn runtime_observes_service_event(
        runtime: &EmbeddedFrontendRuntime,
        event: &ServiceEvent,
    ) -> bool {
        match event {
            ServiceEvent::Updated { service, .. } => {
                let service_name = crate::service::service_name_from_interface_cow(service);
                runtime
                    .script_ctx
                    .has_tracked_fields_for_service(&service_name)
                    || runtime
                        .script_ctx
                        .has_interface_event_subscription_for_service(&service_name)
            }
            ServiceEvent::InterfaceEvent { service, name, .. } => {
                let service_name = crate::service::service_name_from_interface_cow(service);
                runtime
                    .script_ctx
                    .is_subscribed_to_interface_event(&service_name, name)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MeasuredSurfaceGeometry {
    content_size: (u32, u32),
    margins: [i32; 4],
    exclusive_zone: i32,
    fills_output: bool,
    spans_width: bool,
    spans_height: bool,
}

/// Largest reserve one side of a top-level surface gets for painted effects.
/// A larger overshoot is clipped rather than allocating an outsized buffer.
const MAX_SURFACE_PAINT_OVERFLOW: u32 = 256;

fn union_layout_rects(
    a: mesh_core_elements::LayoutRect,
    b: mesh_core_elements::LayoutRect,
) -> mesh_core_elements::LayoutRect {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    mesh_core_elements::LayoutRect {
        x: left,
        y: top,
        width: (right - left).max(0.0),
        height: (bottom - top).max(0.0),
    }
}

fn collect_layer_layout_envelope(
    node: &WidgetNode,
    animator: &mesh_core_animation::layout::LayoutAnimator,
    union: &mut Option<mesh_core_elements::LayoutRect>,
) {
    if node.is_promoted_popover() {
        return;
    }
    if let Some(rect) = animator.envelope(node.id) {
        *union = Some(match *union {
            Some(existing) => union_layout_rects(existing, rect),
            None => rect,
        });
    }
    if node.computed_style.overflow_x.clips_contents()
        && node.computed_style.overflow_y.clips_contents()
    {
        return;
    }
    for child in &node.children {
        collect_layer_layout_envelope(child, animator, union);
    }
}

fn rect_contains(outer: mesh_core_elements::LayoutRect, inner: mesh_core_elements::LayoutRect) -> bool {
    const EPS: f32 = 0.5;
    inner.x >= outer.x - EPS
        && inner.y >= outer.y - EPS
        && inner.x + inner.width <= outer.x + outer.width + EPS
        && inner.y + inner.height <= outer.y + outer.height + EPS
}

impl FrontendSurfaceComponent {
    /// Paint-only overshoot of the surface root, folding in a frozen
    /// per-envelope reserve while a layer surface's layout animation is in
    /// flight so the surface reconfigures at most once on start and once on
    /// completion while keeping `exclusive_zone` final.
    fn surface_root_paint_overflow_with_envelope(
        &mut self,
        tree: &WidgetNode,
        desktop: bool,
    ) -> PaintOverflow {
        let root = if tree.tag == "surface" {
            match tree.children.first() {
                Some(root) => root,
                None => {
                    self.surface_envelope_reserve = None;
                    return PaintOverflow::default();
                }
            }
        } else {
            tree
        };
        if self.surface_layout.role != mesh_core_wayland::SurfaceRole::Layer || self.popup_promoted
        {
            self.surface_envelope_reserve = None;
            return surface_root_paint_overflow(tree, desktop);
        }
        let mut raw_envelope = None;
        collect_layer_layout_envelope(root, &self.layout_animator, &mut raw_envelope);
        let Some(raw_envelope) = raw_envelope else {
            self.surface_envelope_reserve = None;
            return surface_root_paint_overflow(tree, desktop);
        };
        let root_size = (root.layout.width, root.layout.height);
        if let Some((recorded, cached_size, frozen)) = self.surface_envelope_reserve
            && cached_size == root_size
            && rect_contains(recorded, raw_envelope)
        {
            return frozen;
        }
        let recorded = match self.surface_envelope_reserve {
            Some((previous, _, _)) => union_layout_rects(previous, raw_envelope),
            None => raw_envelope,
        };
        let base = surface_root_paint_overflow(tree, desktop);
        let (ox, oy) = self.layout_animation_origin_offset;
        let envelope = mesh_core_elements::LayoutRect {
            x: recorded.x + ox,
            y: recorded.y + oy,
            width: recorded.width,
            height: recorded.height,
        };
        let (origin_x, origin_y) = (
            self.surface_content_origin.0 as f32,
            self.surface_content_origin.1 as f32,
        );
        let slack = |extent: f32| extent.max(0.0).ceil() as u32;
        let extra_w = slack(envelope.width - root.layout.width);
        let extra_h = slack(envelope.height - root.layout.height);
        // Compute slack relative to the post-reconfigure content origin rather
        // than the transient centered y inside the old buffer, and ensure the
        // free side of the anchored edge always covers the full size delta.
        let mut left = slack(origin_x - envelope.x);
        let mut top = slack(origin_y - envelope.y);
        let mut right = slack(envelope.x + envelope.width - origin_x - root.layout.width);
        let mut bottom = slack(envelope.y + envelope.height - origin_y - root.layout.height);
        match self.surface_layout.edge {
            Edge::Top => {
                bottom = bottom.max(extra_h);
                if !self.surface_spans_width {
                    let half = extra_w.div_ceil(2);
                    left = left.max(half);
                    right = right.max(half);
                }
            }
            Edge::Bottom => {
                top = top.max(extra_h);
                if !self.surface_spans_width {
                    let half = extra_w.div_ceil(2);
                    left = left.max(half);
                    right = right.max(half);
                }
            }
            Edge::Left => {
                right = right.max(extra_w);
                if self.surface_layout.center && !self.surface_spans_height {
                    let half = extra_h.div_ceil(2);
                    top = top.max(half);
                    bottom = bottom.max(half);
                }
            }
            Edge::Right => {
                left = left.max(extra_w);
                if self.surface_layout.center && !self.surface_spans_height {
                    let half = extra_h.div_ceil(2);
                    top = top.max(half);
                    bottom = bottom.max(half);
                }
            }
            Edge::TopLeft => {
                right = right.max(extra_w);
                bottom = bottom.max(extra_h);
            }
            Edge::TopRight => {
                left = left.max(extra_w);
                bottom = bottom.max(extra_h);
            }
            Edge::BottomLeft => {
                right = right.max(extra_w);
                top = top.max(extra_h);
            }
            Edge::BottomRight => {
                left = left.max(extra_w);
                top = top.max(extra_h);
            }
        }
        let overflow = PaintOverflow {
            left: base.left.saturating_add(left),
            top: base.top.saturating_add(top),
            right: base.right.saturating_add(right),
            bottom: base.bottom.saturating_add(bottom),
        };
        self.surface_envelope_reserve = Some((recorded, root_size, overflow));
        overflow
    }

    fn observe_surface_size_preserving_layout_animation(
        &mut self,
        width: u32,
        height: u32,
    ) -> bool {
        let target = (width.max(1), height.max(1));
        let had_real_size = self
            .last_surface_size
            .is_some_and(|(w, h)| w > 1 || h > 1);
        let self_measured_for_animation = (self.surface_layout.role
            == mesh_core_wayland::SurfaceRole::Layer
            || self.popup_promoted)
            && had_real_size
            && self.last_measured_size == Some(target);
        let was_resized = self.surface_resized;
        let changed = self.observe_surface_size(width, height);
        if changed && self_measured_for_animation {
            self.surface_resized = was_resized;
        }
        changed
    }

    fn observe_surface_content_origin_preserving_layout_animation(&mut self, origin: (u32, u32)) {
        let previous = self.surface_content_origin;
        if previous == origin {
            return;
        }
        let preserve = self.surface_layout.role == mesh_core_wayland::SurfaceRole::Layer
            && !self.popup_promoted
            && (self.layout_animator.is_animating() || self.surface_envelope_reserve.is_some());
        let was_resized = self.surface_resized;
        self.observe_surface_content_origin(origin);
        if preserve {
            self.surface_resized = was_resized;
            let dx = origin.0 as f32 - previous.0 as f32;
            let dy = origin.1 as f32 - previous.1 as f32;
            self.surface_origin_shift.0 += dx;
            self.surface_origin_shift.1 += dy;
            self.layout_animation_origin_offset.0 += dx;
            self.layout_animation_origin_offset.1 += dy;
        } else {
            self.surface_origin_shift = (0.0, 0.0);
            self.layout_animation_origin_offset = (0.0, 0.0);
        }
    }
}

/// Paint-only overshoot of the surface root beyond its laid-out box: the
/// root's own `box-shadow`/`filter` on every side and, for a desktop layer,
/// its whole subtree below the content.
fn surface_root_paint_overflow(tree: &WidgetNode, desktop: bool) -> PaintOverflow {
    let root = if tree.tag == "surface" {
        match tree.children.first() {
            Some(root) => root,
            None => return PaintOverflow::default(),
        }
    } else {
        tree
    };
    let side = |overshoot: f32| (overshoot.max(0.0).ceil() as u32).min(MAX_SURFACE_PAINT_OVERFLOW);
    let (left, top, right, bottom) = mesh_core_render::display_list::widget_effect_overshoot(root);
    let mut overflow = PaintOverflow {
        left: side(left),
        top: side(top),
        right: side(right),
        bottom: side(bottom),
    };
    if desktop {
        let roots = if tree.tag == "surface" {
            tree.children.as_slice()
        } else {
            std::slice::from_ref(tree)
        };
        let below = roots
            .iter()
            .filter_map(mesh_core_render::display_list::widget_subtree_visual_bounds)
            .map(|bounds| bounds.y + bounds.height - root.layout.y - root.layout.height)
            .fold(0.0_f32, f32::max);
        overflow.bottom = overflow.bottom.max(side(below));
    }
    overflow
}

fn measured_surface_geometry(
    tree: &WidgetNode,
    fallback: (u32, u32),
    edge: Edge,
) -> MeasuredSurfaceGeometry {
    let root = tree
        .tag
        .eq("surface")
        .then(|| tree.children.first())
        .flatten()
        .unwrap_or(tree);
    let measured = measure_content_size(tree, fallback.0, fallback.1);
    // A root with a definite size keeps requesting it after a compositor
    // configured less and the root shrank to fit (`max-width: 100%`).
    // Requesting the shrunk size instead would never ask for the full size
    // back once a larger output allows it.
    let content_size = (
        measured.0.max(definite_px(root.computed_style.width)),
        measured.1.max(definite_px(root.computed_style.height)),
    );
    // A top/bottom root of `height: 100%` asks for the whole output: a
    // wallpaper or full-output backdrop.
    let fills_output = matches!(edge, Edge::Top | Edge::Bottom)
        && matches!(root.computed_style.height, mesh_core_elements::Dimension::Percent(p) if p >= 100.0);
    // `width: 100%` (or the block default) spans the anchored edge; a fit or
    // fixed width is the root's own size (01 §surface sizing).
    let spans_width = matches!(edge, Edge::Top | Edge::Bottom)
        && match root.computed_style.width {
            mesh_core_elements::Dimension::Auto => true,
            mesh_core_elements::Dimension::Percent(p) => p >= 100.0,
            _ => false,
        };
    let margins = [
        css_edge_to_i32(root.computed_style.margin.top),
        css_edge_to_i32(root.computed_style.margin.right),
        css_edge_to_i32(root.computed_style.margin.bottom),
        css_edge_to_i32(root.computed_style.margin.left),
    ];
    let anchored_outer_extent = match edge {
        Edge::Top => css_extent_with_margin(content_size.1, margins[0]),
        Edge::Bottom => css_extent_with_margin(content_size.1, margins[2]),
        Edge::Left => css_extent_with_margin(content_size.0, margins[3]),
        Edge::Right => css_extent_with_margin(content_size.0, margins[1]),
        // A corner cannot reserve a strip on either of its incident edges.
        Edge::TopLeft | Edge::TopRight | Edge::BottomLeft | Edge::BottomRight => 0,
    };
    let exclusive_zone = match root.computed_style.surface_exclusive_zone {
        SurfaceExclusiveZone::Auto => anchored_outer_extent,
        SurfaceExclusiveZone::None => 0,
        SurfaceExclusiveZone::Ignore => -1,
    };
    // A docked side rail of `height: auto` or `100%` spans its anchored edge,
    // the vertical counterpart of a spanning bar. Only a docked rail is
    // anchored to both vertical edges; a floating one keeps its measurement.
    let spans_height = matches!(edge, Edge::Left | Edge::Right)
        && exclusive_zone > 0
        && match root.computed_style.height {
            mesh_core_elements::Dimension::Auto => true,
            mesh_core_elements::Dimension::Percent(p) => p >= 100.0,
            _ => false,
        };

    MeasuredSurfaceGeometry {
        content_size,
        margins,
        exclusive_zone,
        fills_output,
        spans_width,
        spans_height,
    }
}

fn definite_px(dimension: mesh_core_elements::Dimension) -> u32 {
    match dimension {
        mesh_core_elements::Dimension::Px(value) if value.is_finite() && value > 0.0 => {
            value.ceil() as u32
        }
        _ => 0,
    }
}

fn css_extent_with_margin(extent: u32, margin: i32) -> i32 {
    let extent = extent.min(i32::MAX as u32) as i64;
    (extent + i64::from(margin)).clamp(0, i64::from(i32::MAX)) as i32
}

fn css_edge_to_i32(value: f32) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value.round().clamp(i32::MIN as f32, i32::MAX as f32) as i32
}

/// Bounds the icons one hidden surface resolves ahead of its first show.
const MAX_PREPARED_ICON_REQUESTS: usize = 256;

impl FrontendSurfaceComponent {
    pub(super) fn large_luau_import(&self) -> Option<String> {
        // Limit speculative compilation to one substantial import per surface.
        self.compiled
            .local_components
            .iter()
            .filter_map(|(key, component)| {
                let script = component.script.as_ref()?;
                let size = script.source.len();
                (script.lang == mesh_core_component::ScriptLang::Luau
                    && (32 * 1024..=256 * 1024).contains(&size))
                .then_some((size, key))
            })
            .max()
            .map(|(_, key)| key.clone())
    }

    /// Literal `<icon name="..." size="...">` requests in this module's own
    /// templates, the keys its painter will resolve when the surface first
    /// paints. Dynamic names and sizes taken from layout are left out.
    pub(super) fn literal_icon_requests(&self) -> Vec<(String, u32)> {
        fn collect(nodes: &[TemplateNode], requests: &mut Vec<(String, u32)>) {
            for node in nodes {
                match node {
                    TemplateNode::Element(element) => {
                        if element.tag_kind == mesh_core_component::template::SourceTag::Icon {
                            let literal = |name: &str| {
                                element.attributes.iter().find_map(|attribute| {
                                    match (&attribute.value, attribute.name == name) {
                                        (AttributeValue::Static(value), true) => Some(value.as_str()),
                                        _ => None,
                                    }
                                })
                            };
                            if let (Some(name), Some(size)) = (
                                literal("name"),
                                literal("size").and_then(|size| size.trim().parse::<u32>().ok()),
                            ) && !name.is_empty()
                                && !requests.iter().any(|(known, known_size)| {
                                    known == name && *known_size == size
                                })
                            {
                                requests.push((name.to_string(), size));
                            }
                        }
                        collect(&element.children, requests);
                    }
                    TemplateNode::If(node) => {
                        collect(&node.then_children, requests);
                        collect(&node.else_children, requests);
                    }
                    TemplateNode::For(node) => collect(&node.children, requests),
                    TemplateNode::Slot(node) => collect(&node.children, requests),
                    TemplateNode::Component(node) => collect(&node.children, requests),
                    TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
                }
            }
        }
        let mut requests = Vec::new();
        for component in std::iter::once(&self.compiled.component)
            .chain(self.compiled.local_components.values())
        {
            if let Some(template) = &component.template {
                collect(&template.root, &mut requests);
            }
        }
        requests.truncate(MAX_PREPARED_ICON_REQUESTS);
        requests
    }

    pub(super) fn prepare_luau_import(compiled: &CompiledFrontendModule, key: &str) {
        let component = &compiled.local_components[key];
        if let Some(script) = &component.script {
            ScriptContext::prepare_component_bytecode(
                &script.source,
                script.line,
                &mesh_core_frontend::collect_template_expressions(component),
                &mesh_core_frontend::collect_template_loop_variables(component),
            );
        }
    }
}

impl ShellComponent for FrontendSurfaceComponent {
    fn set_paint_context(&mut self, context: mesh_core_render::PaintContext) {
        self.paint_context = context;
    }
    fn id(&self) -> &str {
        &self.compiled.manifest.package.id
    }

    fn surface_id(&self) -> &str {
        &self.surface_id
    }

    fn frontend_frame(&self) -> Option<FrontendFrame> {
        self.last_frontend_frame.clone()
    }

    fn initial_visibility(&self) -> Option<bool> {
        Some(self.surface_layout.visible_on_start)
    }

    fn take_deferred_mount_check(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        let check = self.take_deferred_declared_icon_check()?;
        Some(Box::new(move || check.run()))
    }

    fn mount(&mut self, ctx: ComponentContext) -> Result<Vec<CoreRequest>, ComponentError> {
        if !self.runtimes.lock().unwrap().is_empty() {
            self.unmount_runtimes()?;
        }
        self.diagnostics = Some(ctx.diagnostics);
        if !self.defer_declared_icon_diagnostics {
            self.record_declared_missing_icon_diagnostics();
        }
        if let Err(error) = self.init_root_runtime() {
            let message = self.record_frontend_runtime_issue(
                "initialization",
                self.root_instance_key(),
                &error,
            );
            *self.runtime_failure.borrow_mut() = Some(message);
        }
        self.reactive_effects_pending = true;
        self.invalidate_script_state();
        let requests = vec![CoreRequest::PublishDiagnostics {
            message: format!(
                "mounted frontend component '{}' from {}",
                self.id(),
                self.compiled.source_path.display()
            ),
        }];
        Ok(self.record_frontend_host_effects(requests))
    }

    fn isolate_runtime_failure(&mut self, phase: &str, message: &str) -> bool {
        self.pending_paint_requests.clear();
        let message = self.record_frontend_runtime_issue(phase, self.root_instance_key(), message);
        *self.runtime_failure.borrow_mut() = Some(message);
        // A failed callback may have left state or a retained tree half
        // updated. Force the next frame through the bounded placeholder path
        // rather than presenting that partial effect batch.
        self.invalidate_script_state();
        true
    }

    fn clear_runtime_failure(&mut self) {
        if self.runtime_failure.borrow_mut().take().is_some() {
            self.invalidate_script_state();
        }
    }

    fn unmount(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        self.pending_paint_requests.clear();
        self.unmount_runtimes()?;
        Ok(self.record_frontend_host_effects(Vec::new()))
    }

    fn handle_surface_alias(
        &mut self,
        alias: &str,
        action: &str,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let handles_alias = self
            .runtimes
            .lock()
            .unwrap()
            .get_mut(self.root_instance_key())
            .is_some_and(|runtime| runtime.has_script && runtime.script_ctx.has_handler("onSurfaceAlias"));
        if !handles_alias {
            return Ok(None);
        }
        let event = serde_json::json!({
            "alias": alias,
            "action": action,
            "visible": self.visible,
            "id": self.surface_id(),
        });
        self.run_script_call(None, "onSurfaceAlias", |ctx| {
            ctx.call_handler("onSurfaceAlias", &[event]).map(|()| Vec::new())
        })
        .map(Some)
    }

    fn handle_core_event(&mut self, event: &CoreEvent) -> Result<Vec<CoreRequest>, ComponentError> {
        if let CoreEvent::SurfaceVisibilityChanged {
            surface_id,
            visible,
        } = event
        {
            // Any surface hiding may have been a popover triggered from
            // this surface — drop its registration so a stale Tab doesn't
            // try to re-enter it.
            if !visible && surface_id != self.surface_id() {
                self.triggered_popovers
                    .retain(|_, target| target != surface_id);
            }
            // Sync portal bookkeeping when an OTHER surface's visibility
            // changes. This handles two cases:
            //   1. Shell hides a popover via Tab transfer — the trigger
            //      surface's Lua may still think the popover is open, so
            //      a click would emit a redundant Hide.
            //   2. Surface shown via a non-portal path (mesh.popover.activate)
            //      bypassing tick()'s bookkeeping — the next tick would
            //      otherwise re-emit a stale HideSurface from the previous
            //      paint's pending_surface_states.
            // Update last_surface_states whenever this component owns a
            // portal binding for the surface (not just when the key was
            // already present), and clear any stale pending state so the
            // next tick's diff is honest.
            if surface_id != self.surface_id() {
                let portal_tracks = self
                    .portal_hidden_bindings
                    .borrow()
                    .contains_key(surface_id);
                if portal_tracks || self.last_surface_states.contains_key(surface_id) {
                    self.last_surface_states
                        .insert(surface_id.clone(), *visible);
                    self.pending_surface_states.borrow_mut().remove(surface_id);
                    let binding = self
                        .portal_hidden_bindings
                        .borrow()
                        .get(surface_id)
                        .cloned();
                    if let Some((owner_instance_key, binding)) = binding {
                        // Target the runtime that actually owns the bound
                        // variable. For a portal declared inside a nested child
                        // component this is the child's instance key, not the
                        // surface root's `self.id()`.
                        let component_id = owner_instance_key;
                        let mut state_dirty = false;
                        let state_error = if let Some(runtime) =
                            self.runtimes.lock().unwrap().get_mut(&component_id)
                        {
                            match runtime
                                .script_ctx
                                .set_member_state(&binding, serde_json::json!(!*visible))
                            {
                                Ok(()) => {
                                    state_dirty = true;
                                    None
                                }
                                Err(source) => Some(source),
                            }
                        } else {
                            None
                        };
                        if let Some(error) = state_error {
                            let _ = self.record_frontend_runtime_issue(
                                "surface visibility update",
                                &component_id,
                                error,
                            );
                        }
                        if state_dirty {
                            self.invalidate_script_state();
                        }
                    }
                }
            }
            if surface_id == self.surface_id() {
                let was_visible = self.visible;
                self.visible = *visible;
                if *visible {
                    self.presentation_id = self.presentation_id.wrapping_add(1);
                    self.presentation_visible = true;
                    self.republish_surface_descriptor();
                }
                if !visible {
                    self.set_key_hints_visible(Some(false));
                    self.surface_exiting = false;
                    self.open_motions.surface_hidden();
                    self.reset_style_animations();
                    self.clear_selection();
                    self.reset_interaction_owners();
                    self.input_preedits.clear();
                    self.focused_key = None;
                    self.focus_visible_key = None;
                    self.focused_id = None;
                    self.focus_visible_id = None;
                    self.pending_auto_focus = false;
                    self.unshown_auto_focus = None;
                    self.deferred_script_focus = None;
                    self.deferred_script_reveal = None;
                    self.focus_reveal_after_frame = None;
                    self.pending_embedded_popover_focus = None;
                    self.embedded_popover_return_focus = None;
                    self.pending_embedded_popover_focus_restore = None;
                    self.return_focus = None;
                    self.close_on_focus_leave = false;
                    self.keyboard_mode_override = None;
                    self.gesture_capture = None;
                    self.touch_targets.clear();
                    self.active_touches.clear();
                    self.touch_gestures.clear();
                    self.last_tap = None;
                } else if !was_visible {
                    self.surface_exiting = false;
                    // Hiding replaces the paint buffer with a 1x1 placeholder
                    // and clears `known_surface_size` (see runtime/render), so
                    // the first shown frame repaints every pixel. The retained
                    // tree stays valid while hidden: script and service changes
                    // keep accumulating their own invalidation, so showing only
                    // restyles away the exit pose and lays out at the new size.
                    self.surface_pixels_invalid = true;
                    self.invalidate(ComponentDirtyFlags::INTERACTION_RESTYLE);
                    if self.surface_layout.keyboard_mode != KeyboardMode::None {
                        self.pending_auto_focus = true;
                    }
                }
                self.invalidate_surface_config();
            }
        }
        Ok(self.record_frontend_host_effects(Vec::new()))
    }

    fn handle_service_event(
        &mut self,
        event: &ServiceEvent,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.handle_service_event_with_generation(event, 0)
    }

    fn handle_service_event_with_generation(
        &mut self,
        event: &ServiceEvent,
        generation: u64,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let ServiceEvent::Updated { payload, .. } = event else {
            self.service_revision.set(self.service_revision.get().wrapping_add(1));
            let requests = self.handle_interface_event(event)?;
            return Ok(self.record_frontend_host_effects(requests));
        };
        self.handle_shared_service_update(event, generation, &mesh_core_frontend_shell_adapter::SharedServicePayload::new(payload))
    }

    fn handle_shared_service_update(
        &mut self,
        event: &ServiceEvent,
        generation: u64,
        shared: &mesh_core_frontend_shell_adapter::SharedServicePayload,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let ServiceEvent::Updated { service, source_module, .. } = event else {
            return self.handle_service_event_with_generation(event, generation);
        };
        self.service_revision.set(self.service_revision.get().wrapping_add(1));
        let payload = &shared.value;
        update_last_service_trace(
            &mut self.last_service_update,
            service,
            source_module,
            tracing::enabled!(tracing::Level::DEBUG),
        );
        let caps = cached_service_capabilities(&mut self.cached_service_capabilities, service);
        let service_name = &caps.service_name;
        let payload_fingerprint = shared.fingerprint;
        let previous_payload = update_cached_service_payload_with_generation(
            &mut self.cached_service_payloads,
            service_name,
            payload,
            payload_fingerprint,
            source_module,
            generation,
        );
        let mut needs_rebuild = false;
        // Whether every runtime this update dirties has a complete record of
        // the template expressions reading the changed fields.
        let mut template_reads_known = true;
        let mut service_binding_readers: HashMap<String, HashSet<String>> = HashMap::new();
        let changed_fields = previous_payload
            .as_ref()
            .map(|previous| json_field_diff(service_name, previous, payload));
        let mut runtimes = {
            let mut runtimes = self.runtimes.lock().unwrap();
            std::mem::take(&mut *runtimes)
        };
        for (instance_key, runtime) in runtimes.iter_mut() {
            let observes_event = Self::runtime_observes_service_event(runtime, event);
            let has_read = runtime.script_ctx.can_read_service_interface(service);
            if !has_read && !observes_event {
                self.sync_runtime_generation(
                    instance_key,
                    runtime.script_ctx.state().mutation_generation(),
                );
                continue;
            }
            if !has_read {
                self.sync_runtime_generation(
                    instance_key,
                    runtime.script_ctx.state().mutation_generation(),
                );
                continue;
            }
            let applied = runtime.script_ctx.apply_shared_service_payload_with_generation(
                service_name,
                payload,
                payload_fingerprint,
                Some(source_module),
                generation,
            );
            if !applied {
                self.sync_runtime_generation(
                    instance_key,
                    runtime.script_ctx.state().mutation_generation(),
                );
                continue;
            }
            let template_readers = changed_fields.as_ref().and_then(|fields| {
                runtime
                    .script_ctx
                    .template_expressions_reading_service_fields(fields)
            });
            let runtime_template_reads_known = template_readers.is_some();
            if let Some(readers) = template_readers
                && !readers.is_empty()
            {
                service_binding_readers
                    .entry(instance_key.to_string())
                    .or_default()
                    .extend(readers);
            }
            // Capability is module-wide, so every component instance of a
            // module that declares `service.x.read` is handed the payload —
            // including the five settings pages that never mention it. Once a
            // runtime has evaluated its template, its recorded read sets say
            // whether it can see this update at all: through the service proxy
            // (`observes_event`), through the `<service>` state member, or
            // through the generic `last_service_update` trace. If none of them
            // reach it, install the value without dirtying the instance or
            // advancing the generation its render memoization keys on —
            // otherwise an unrelated 1 Hz poll re-instantiates every page's
            // subtree on every tick.
            let observed = observes_event
                || runtime.script_ctx.observes_state_member(service_name)
                || runtime
                    .script_ctx
                    .observes_state_member("last_service_update");
            if apply_shared_service_update(
                runtime.script_ctx.state_mut(),
                observed,
                service_name,
                source_module,
                payload,
                payload_fingerprint,
            ) {
                // Template expressions are Luau closures over `_ENV`, so the
                // trace has to land there too — reaching `ScriptState` alone
                // renders `{last_service_update.name}` as an empty string.
                let _ = runtime.script_ctx.seed_context_global(
                    "last_service_update",
                    crate::service::service_update_metadata(service_name, source_module),
                );
            }
            let state_changed = runtime.script_ctx.state().is_dirty();
            if state_changed || {
                let state = runtime.script_ctx.state();
                let previous = state.get_ref(service_name)
                    .map(std::borrow::Cow::Borrowed)
                    .or_else(|| state.get(service_name).map(std::borrow::Cow::Owned));
                runtime.script_ctx.tracked_service_fields_changed(
                    service_name,
                    previous.as_deref(),
                    payload,
                )
            } {
                needs_rebuild = true;
                template_reads_known &= runtime_template_reads_known;
            }
            self.sync_runtime_generation(
                instance_key,
                runtime.script_ctx.state().mutation_generation(),
            );
        }
        *self.runtimes.lock().unwrap() = runtimes;
        if needs_rebuild {
            let service_binding_readers_empty = service_binding_readers.is_empty();
            for (instance_key, readers) in service_binding_readers {
                self.pending_service_binding_readers
                    .entry(instance_key)
                    .or_default()
                    .extend(readers);
            }
            self.reactive_effects_pending = true;
            let mut narrow_nodes = HashSet::new();
            for (service, field) in changed_fields.iter().flatten() {
                narrow_nodes.extend(
                    self.node_service_field_deps
                        .nodes_reading_field(service, field),
                );
            }
            if narrow_nodes.is_empty() && template_reads_known && service_binding_readers_empty {
                // No evaluated expression reads a changed field, so only an
                // effect write can reach the tree. Settle effects now: when
                // they write nothing a template reads, the surface stays clean
                // and the render loop never schedules a frame for this update.
                self.invalidate_unread_service_update();
                self.run_pending_effects();
            } else if narrow_nodes.is_empty() {
                // Effects usually derive template variables from services, so
                // direct template field reads are not an exhaustive dependency
                // index. Evaluate those scripts and compare the resulting tree
                // through the normal narrow-script path. Its structural
                // validation retains the full-update fallback.
                self.invalidate_script_state_narrow();
            } else {
                self.invalidate_service_template_nodes(narrow_nodes);
            }
        }
        let requests = self.drain_effect_side_channels();
        Ok(self.record_frontend_host_effects(requests))
    }

    fn deliver_service_call_result(
        &mut self,
        instance_id: &str,
        call_id: u64,
        status: &str,
        result: &serde_json::Value,
    ) -> bool {
        self.deliver_service_call_result_to_instance(instance_id, call_id, status, result)
    }

    fn cache_service_payload(&mut self, event: &ServiceEvent) {
        self.cache_service_payload_with_generation(event, 0);
    }

    fn cache_service_payload_with_generation(&mut self, event: &ServiceEvent, generation: u64) {
        if let ServiceEvent::Updated { payload, .. } = event {
            self.cache_shared_service_update(event, generation, &mesh_core_frontend_shell_adapter::SharedServicePayload::new(payload));
        }
    }

    fn cache_shared_service_update(
        &mut self,
        event: &ServiceEvent,
        generation: u64,
        shared: &mesh_core_frontend_shell_adapter::SharedServicePayload,
    ) {
        let ServiceEvent::Updated { service, source_module, .. } = event else {
            return;
        };
        let payload = &shared.value;
        let service_name = crate::service::service_name_from_interface_cow(service);
        if !self.declared_service_names.contains(service_name.as_ref()) {
            return;
        }
        self.service_revision
            .set(self.service_revision.get().wrapping_add(1));
        let fingerprint = shared.fingerprint;
        update_cached_service_payload_with_generation(
            &mut self.cached_service_payloads,
            service_name.as_ref(),
            payload,
            fingerprint,
            source_module,
            generation,
        );
        if self.last_tree.is_some() {
            return;
        }
        // The cache seeds runtimes created later, but the root runtime exists
        // from mount. Before the first build it has read nothing, so seed it
        // the same way and let the first build see the value.
        let mut seeded = false;
        for runtime in self.runtimes.lock().unwrap().values_mut() {
            if !runtime.script_ctx.can_read_service_interface(service) {
                continue;
            }
            seeded |= runtime.script_ctx.apply_shared_service_payload_with_generation(
                service_name.as_ref(),
                payload,
                fingerprint,
                Some(source_module),
                generation,
            );
            apply_shared_service_update(
                runtime.script_ctx.state_mut(),
                true,
                service_name.as_ref(),
                source_module,
                payload,
                fingerprint,
            );
        }
        if seeded {
            self.reactive_effects_pending = true;
        }
    }

    fn surface_unmapped(&mut self, interrupted: bool) -> Result<Vec<CoreRequest>, ComponentError> {
        if self.visible || !self.presentation_visible {
            return Ok(Vec::new());
        }
        self.presentation_visible = false;
        if interrupted {
            self.presentation_id = self.presentation_id.wrapping_add(1);
        }
        self.republish_surface_descriptor();
        self.settle_effects_offscreen()
    }

    fn settle_effects_offscreen(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        self.run_pending_effects();
        let requests = self.drain_effect_side_channels();
        Ok(self.record_frontend_host_effects(requests))
    }

    fn take_paint_requests(&mut self) -> Vec<CoreRequest> {
        let mut requests = std::mem::take(&mut self.pending_paint_requests);
        requests.extend(self.take_assigned_write());
        requests
    }

    fn observes_service_event(&self, event: &ServiceEvent) -> bool {
        let Ok(runtimes) = self.runtimes.lock() else {
            return true;
        };
        runtimes
            .values()
            .any(|runtime| Self::runtime_observes_service_event(runtime, event))
    }

    fn service_observation_token(&self) -> Option<u64> {
        let revision = mesh_core_scripting::service_observation_revision();
        if let Some((cached, token)) = self.observation_token_cache.get()
            && cached == revision
            && !self.runtimes.is_poisoned()
        {
            return Some(token);
        }
        let runtimes = self.runtimes.lock().ok()?;
        let mut token = runtimes.values().fold(0u64, |token, runtime| {
            token
                .wrapping_add(runtime.script_ctx.service_observation_fingerprint())
                .wrapping_add(runtime.script_ctx.service_read_origin_fingerprint())
        });
        for service in &self.declared_service_names {
            token = token.wrapping_add(mesh_core_scripting::observation_item_hash(2, service, ""));
        }
        self.observation_token_cache.set(Some((revision, token)));
        Some(token)
    }

    fn service_observation_summary(&self) -> Option<ServiceObservationSummary> {
        let Ok(runtimes) = self.runtimes.lock() else {
            return None;
        };
        let mut update_services = std::collections::HashSet::new();
        let mut interface_events = std::collections::HashSet::new();
        let mut foreground_services = std::collections::BTreeSet::new();
        let mut background_services = std::collections::BTreeSet::new();
        for runtime in runtimes.values() {
            let (foreground, background) = runtime.script_ctx.service_read_origins();
            foreground_services.extend(foreground);
            background_services.extend(background);
            for (service, fields) in runtime.script_ctx.tracked_service_fields() {
                if !fields.is_empty() {
                    update_services.insert(service);
                }
            }
            for (service, events) in runtime.script_ctx.subscribed_interface_events() {
                if !events.is_empty() {
                    update_services.insert(service.clone());
                    for event in events {
                        interface_events.insert(ServiceInterfaceEventSubscription {
                            service: service.clone(),
                            event,
                        });
                    }
                }
            }
        }
        let mut update_services = update_services.into_iter().collect::<Vec<_>>();
        update_services.sort();
        let mut cached_update_services = self
            .declared_service_names
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        cached_update_services.sort();
        let mut interface_events = interface_events.into_iter().collect::<Vec<_>>();
        interface_events.sort_by(|a, b| {
            a.service
                .cmp(&b.service)
                .then_with(|| a.event.cmp(&b.event))
        });
        // A service one runtime reads in its template and another in an
        // effect is a background read for the component.
        let foreground_services = foreground_services
            .difference(&background_services)
            .cloned()
            .collect();
        Some(ServiceObservationSummary {
            update_services,
            cached_update_services,
            interface_events,
            foreground_services,
            background_services: background_services.into_iter().collect(),
        })
    }

    fn wants_tick(&self) -> bool {
        let tooltip_delay_pending = self.hover_start.is_some() && !self.tooltip_visible;
        // The terminal sample still needs a tick if the deadline passed between wakes.
        let tooltip_fade_pending = self.tooltip_visible && self.tooltip_appeared_at.is_some();
        tooltip_delay_pending
            || tooltip_fade_pending
            || self.next_script_task_deadline().is_some()
            || self.disclosures.next_deadline().is_some()
            || self
                .touch_gestures
                .values()
                .any(|touch| touch.eligible && touch.long_press_enabled && !touch.long_press_fired)
            || !self.pending_surface_states.borrow().is_empty()
            || self.animation_hold.is_some()
            || self.deferred_script_focus.is_some()
            || self.focus_reveal_due()
    }

    fn next_tick_deadline(&self) -> Option<std::time::Instant> {
        if !self.pending_surface_states.borrow().is_empty() {
            return Some(mesh_core_scripting::clock::now());
        }

        let long_press = self
            .touch_gestures
            .values()
            .filter(|touch| touch.eligible && touch.long_press_enabled && !touch.long_press_fired)
            .map(|touch| touch.started_at + input::LONG_PRESS_DELAY)
            .min();
        let tooltip = if self.tooltip_visible {
            self.tooltip_appeared_at.map(|appeared| {
                const TOOLTIP_FADE_FRAME_INTERVAL: Duration = Duration::from_millis(16);
                let next_frame = mesh_core_scripting::clock::now() + TOOLTIP_FADE_FRAME_INTERVAL;
                next_frame.min(appeared + self.tooltip_fade_duration())
            })
        } else {
            self.hover_start
                .map(|start| start + Duration::from_millis(self.tooltip_settings.delay_ms))
        };

        // The earliest of all of them: a clock's next minute must not hide a
        // tooltip that is due in 300 ms.
        [
            self.next_script_task_deadline(),
            self.disclosures.next_deadline(),
            self.animation_hold.map(|(until, _)| until),
            self.deferred_script_focus_deadline(),
            self.focus_reveal_due()
                .then(mesh_core_scripting::clock::now),
            long_press,
            tooltip,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn tick(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        let now = mesh_core_scripting::clock::now();
        self.wake_due_animation_hold(now);
        let mut requests = self.run_due_script_tasks(now)?;
        requests.extend(self.settle_deferred_script_focus(now)?);
        self.settle_focus_reveal(now);

        if self
            .disclosures
            .next_deadline()
            .is_some_and(|deadline| deadline <= now)
            && let Some(tree) = self.last_tree.take()
        {
            let held = self.begin_held_tree_dispatch();
            let result = self.run_due_disclosures(&tree, now);
            self.last_tree = Some(tree);
            self.end_held_tree_dispatch(held);
            requests.extend(result?);
        }

        let due_long_presses = self.due_long_presses(now);
        if !due_long_presses.is_empty()
            && let Some(tree) = self.last_tree.take()
        {
            let held = self.begin_held_tree_dispatch();
            let result = self.dispatch_due_long_presses(&tree, due_long_presses);
            self.last_tree = Some(tree);
            self.end_held_tree_dispatch(held);
            requests.extend(result?);
        }
        requests.extend(self.apply_element_actions()?);

        if self.hover_start.is_some() {
            self.refresh_tooltip_settings();
        }

        let tooltip_delay = Duration::from_millis(self.tooltip_settings.delay_ms);
        let tooltip_fade_duration = self.tooltip_fade_duration();

        // Trigger a repaint once the tooltip delay has elapsed so the tooltip appears.
        if let Some(start) = self.hover_start {
            if start.elapsed() >= tooltip_delay && !self.tooltip_visible {
                self.tooltip_visible = true;
                self.tooltip_appeared_at = Some(mesh_core_scripting::clock::now());
                if !self.dirty && !self.style_only_dirty {
                    self.invalidate_paint();
                }
            }
        }
        if let Some(appeared) = self.tooltip_appeared_at
            && self.tooltip_visible
        {
            let elapsed = appeared.elapsed();
            let sample = match &self.tooltip_animation {
                Some(animation) if !self.motion_policy.reduced_motion => animation.sample(elapsed),
                _ => tooltip::TooltipAnimationSample::FINISHED,
            };
            if let Some(popup) = self.tooltip_popup.as_mut() {
                popup.opacity = sample.opacity;
                popup.scale = sample.scale;
            } else {
                self.invalidate_paint();
            }
            if elapsed >= tooltip_fade_duration {
                self.tooltip_appeared_at = None;
            }
        }

        // Emit Show/HideSurface requests for surface portals whose desired visibility changed.
        let pending = std::mem::take(&mut *self.pending_surface_states.borrow_mut());
        self.last_surface_states.reserve(pending.len());
        for (surface_id, visible) in pending {
            let was_visible = self.last_surface_states.get(&surface_id).copied();
            if was_visible != Some(visible) {
                self.last_surface_states.insert(surface_id.clone(), visible);
                if visible {
                    requests.push(CoreRequest::ShowSurface { surface_id });
                } else {
                    requests.push(CoreRequest::HideSurface { surface_id });
                }
            }
        }
        Ok(self.record_frontend_host_effects(requests))
    }

    fn wants_render(&self) -> bool {
        self.wants_parent_render()
            || (self.tooltip_visible
                && self.tooltip_popup.as_ref().is_some_and(|popup| {
                    !self
                        .tooltip_popup_handled
                        .borrow()
                        .as_ref()
                        .is_some_and(|handled| handled.same_pixels(popup))
                }))
    }

    fn wants_parent_render(&self) -> bool {
        self.dirty
            || self.style_only_dirty
            || ((!self.transitions.is_empty() || self.has_active_keyframe_animation)
                && !self.animation_held(mesh_core_scripting::clock::now()))
            || !self.scroll_animations.is_empty()
            || !self.scroll_inertia.is_empty()
            || !self.layout_animator.is_idle()
            || self.open_motions.moving()
            || !self.closing_child_keys.is_empty()
            || !self.entering_child_keys.is_empty()
    }

    fn animation_child_render_targets(&self, child_node_keys: &[&str]) -> Option<Vec<String>> {
        if !self.animation_only_dirty
            || self.surface_entering
            || self.surface_exiting
            || self.open_motions.surface_moving()
            || self.tooltip_visible
        {
            return None;
        }
        let snapshot = self.last_frame_snapshot.as_ref()?;
        let mut nodes: HashSet<_> = self.transitions.node_ids().collect();
        nodes.extend(
            self.keyframe_animation_slots
                .iter()
                .filter_map(|(slot, _)| {
                    (self.keyframe_animation_lifecycles.get(slot)
                        != Some(&mesh_core_animation::AnimationLifecycle::Completed))
                    .then_some(slot.0)
                }),
        );
        nodes.extend(
            self.entering_child_keys
                .iter()
                .chain(&self.closing_child_keys)
                .map(|key| runtime_node_id_for_key(key)),
        );
        nodes.extend(
            self.open_motions
                .moving_child_keys()
                .map(runtime_node_id_for_key),
        );
        if nodes.is_empty() {
            return None;
        }
        let paths: Vec<_> = child_node_keys
            .iter()
            .filter_map(|key| {
                snapshot
                    .node_path(runtime_node_id_for_key(key))
                    .map(|path| (*key, path))
            })
            .collect();
        let mut targets = Vec::new();
        for id in nodes {
            let path = snapshot.node_path(id)?;
            // Only realized popovers are out of flow and absent from parent
            // painting. Unknown paths and parent animations keep the broad gate.
            let (key, _) = paths
                .iter()
                .filter(|(_, child_path)| path.starts_with(child_path))
                .max_by_key(|(_, child_path)| child_path.len())?;
            if !targets.iter().any(|target| target == key) {
                targets.push((*key).to_owned());
            }
        }
        Some(targets)
    }

    fn discard_child_surface_paint(&mut self, node_key: &str) {
        if node_key == tooltip::TOOLTIP_CHILD_KEY {
            self.tooltip_popup_handled.replace(self.tooltip_popup.clone());
        }
    }

    fn set_session_idle(&mut self, idle: bool) {
        if std::mem::replace(&mut self.session_idle, idle) == idle {
            return;
        }
        if idle {
            if self.has_active_keyframe_animation {
                self.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
            }
        } else if std::mem::take(&mut self.idle_paused_animation) {
            self.invalidate_style_path(ComponentDirtyFlags::STYLE_RELAYOUT);
        }
    }

    fn request_paint(&mut self) {
        // Resource completions change pixels without changing node fingerprints,
        // even when another node gives the child list nonempty partial damage.
        self.child_display_lists.get_mut().clear();
        self.surface_pixels_invalid = true;
        self.invalidate_paint();
    }

    fn request_resource_paint(&mut self, child_key: Option<&str>) {
        match child_key {
            None => self.surface_pixels_invalid = true,
            Some(tooltip::TOOLTIP_CHILD_KEY) => {
                self.tooltip_popup_handled.replace(None);
            }
            Some(key) => {
                if let Some(node) = self.last_tree.as_ref().and_then(|tree| find_node_by_key(tree, key)) {
                    self.child_display_lists.get_mut().entries.remove(&node.id);
                }
            }
        }
        self.invalidate_paint();
    }

    fn buffer_overlaid(&mut self) {
        self.buffer_overlaid = true;
    }

    fn set_initial_style_container_size(&mut self, size: (u32, u32)) {
        if self.initial_style_container_size != Some(size) {
            self.initial_style_container_size = Some(size);
            if (self.unmeasured_root_axes.0 && self.last_definite_root_size.0.is_none())
                || (self.unmeasured_root_axes.1 && self.last_definite_root_size.1.is_none())
            {
                self.invalidate_style_path(ComponentDirtyFlags::STYLE_RELAYOUT);
            }
        }
    }

    fn surface_size_changed(&mut self, width: u32, height: u32) -> bool {
        self.observe_surface_size_preserving_layout_animation(width, height)
    }

    fn surface_window_states_changed(&mut self, states: WindowStates) -> bool {
        // `windowed` is MESH's own decision rather than one of the states the
        // compositor sends, so it is carried over instead of being derived from
        // `states` — a configure must not silently demote the surface.
        self.observe_window_states(WindowSurfaceState {
            windowed: self.window_states.windowed,
            fullscreen: states.fullscreen,
            maximized: states.maximized,
            activated: states.activated,
            tiled: states.tiled,
        })
    }

    fn surface_role_changed(&mut self, role: mesh_core_wayland::SurfaceRole) -> bool {
        if !mesh_core_surface_config::surface_role_change_allowed(
            self.surface_layout.role,
            role,
            self.surface_layout.promotable,
        ) {
            tracing::warn!(
                surface_id = %self.surface_id,
                ?role,
                "cannot change surface role: surface does not declare mesh.surface.promotable"
            );
            return false;
        }
        self.pending_surface_role_change = None;
        self.snap_transitions_once = true;
        let windowed = role == mesh_core_wayland::SurfaceRole::Window;
        self.surface_layout.role = role;
        self.republish_surface_descriptor();
        self.surface_policy = self
            .surface_policy_generation
            .update(self.surface_layout.policy_snapshot(0))
            .current;
        // Leaving window role drops the compositor states with it: a layer
        // surface is never fullscreen, maximized, activated, or tiled, and
        // keeping the last window's flags would strand the component in its
        // filling style. The fresh toplevel's real states arrive with its first
        // configure.
        let restyled = self.observe_window_states(WindowSurfaceState {
            windowed,
            ..WindowSurfaceState::default()
        });
        // `observe_window_states` invalidates style/layout/paint but not the
        // surface config, and the config is the whole point here: without this
        // flag `render` skips `render_layout`, the shell-surface record keeps the
        // old role, and the presentation layer is never asked to swap the
        // compositor object.
        self.invalidate(ComponentDirtyFlags::SURFACE_CONFIG);
        restyled
    }

    fn surface_role(&self) -> mesh_core_wayland::SurfaceRole {
        self.surface_layout.role
    }

    fn is_auth_prompt(&self) -> bool {
        self.surface_layout.auth_prompt
    }

    fn surface_output_hint(
        &self,
    ) -> Option<mesh_core_frontend_shell_adapter::SurfaceOutputHint<'_>> {
        Some(mesh_core_frontend_shell_adapter::SurfaceOutputHint {
            role: self.surface_layout.role,
            layer: self.surface_layout.layer,
            edge: self.surface_layout.edge,
            visible_on_start: self.surface_layout.visible_on_start,
            output: self.surface_layout.output.as_str(),
        })
    }

    fn surface_keyboard_mode(&self) -> KeyboardMode {
        self.keyboard_mode_override
            .unwrap_or(self.surface_layout.keyboard_mode)
    }

    fn surface_promotable(&self) -> bool {
        self.surface_layout.promotable
    }

    fn set_surface_output(&mut self, output: Option<&str>) {
        if self.placed_output.as_deref() == output {
            return;
        }
        self.placed_output = output.map(str::to_string);
        self.republish_surface_descriptor();
    }

    fn set_surface_safe_area(
        &mut self,
        insets: mesh_core_surface_policy::SafeAreaInsets,
        work_area: Option<(u32, u32)>,
    ) {
        if self.safe_area == insets && self.work_area == work_area {
            return;
        }
        self.safe_area = insets;
        self.work_area = work_area;
        self.republish_surface_descriptor();
    }

    fn prepare_hidden_scripts(&self) -> bool {
        let Some(key) = self.large_luau_import() else {
            return false;
        };
        let compiled = self.compiled.clone();
        rayon::spawn(move || Self::prepare_luau_import(&compiled, &key));
        true
    }

    fn prepare_hidden_icons(&self) -> bool {
        let requests = self.literal_icon_requests();
        if requests.is_empty() {
            return false;
        }
        let lookup = mesh_core_icon::ModuleIconLookup::new(self.id());
        rayon::spawn(move || {
            for (name, size) in requests {
                lookup.resolve_on_worker(&name, size);
            }
        });
        true
    }

    fn surface_policy_revision(&self) -> u64 {
        self.surface_policy.revision
    }

    fn render(&mut self, surface: &mut dyn ShellSurface) -> Result<(), ComponentError> {
        if self.should_update_surface_config_on_render() {
            self.render_layout(surface);

            if self.visible {
                surface.show();
            } else {
                surface.hide();
            }

            let template_nodes = self
                .compiled
                .component
                .template
                .as_ref()
                .map(|template| template.root.len())
                .unwrap_or(0);
            let role = root_accessibility_role(&self.compiled.manifest)
                .unwrap_or_else(|| "unknown".into());

            tracing::debug!(
                "rendered frontend '{}' visible={} nodes={} role={}{}",
                self.id(),
                self.visible,
                template_nodes,
                role,
                self.last_service_update
                    .as_deref()
                    .map(|summary| format!(" service={summary}"))
                    .unwrap_or_default()
            );
        }

        Ok(())
    }

    fn paint(
        &mut self,
        theme: &Theme,
        extent: SurfaceExtent,
        canvas: &mut SurfaceCanvas,
        scale: f32,
    ) -> Result<(), ComponentError> {
        self.paint_settled(theme, extent, canvas, scale)
    }

    fn theme_changed(&mut self) -> Result<(), ComponentError> {
        tracing::debug!("theme_changed for component '{}'", self.id());
        self.active_theme_stale.set(true);
        #[cfg(test)]
        let retain_rules = std::env::var_os("MESH_PROFILE_RESET_THEME_RULES").is_none();
        #[cfg(not(test))]
        let retain_rules = true;
        let tree = self.last_tree.take().filter(|tree| {
            self.visible
                && tree.tag == "surface"
                && !self.dirty_types.requires_tree_rebuild()
                && self.pending_component_prop_refreshes.is_empty()
                && !self.component_subtrees_patched
        });
        self.reset_render_caches(retain_rules);
        self.last_tree = tree;
        // A theme swap is a global palette replacement, not a local CSS
        // transition. Drop transition state so stale light/dark colors cannot
        // paint over the newly active theme.
        self.transitions.clear();
        // Preserve keyframe timelines, but rebuild token-resolved rules.
        self.keyframe_rules.clear();
        self.keyframe_sources.clear();
        self.reactive_effects_pending = true;
        self.surface_pixels_invalid = true;
        if self.last_tree.is_some() {
            // A retained tree is also an animation source. A palette swap
            // must never start transitions from its old colors.
            self.snap_transitions_once = true;
            self.interaction_snapshot_valid = false;
            self.invalidate_style_path(ComponentDirtyFlags::STYLE_RELAYOUT);
        } else {
            self.invalidate_script_state();
        }
        Ok(())
    }

    fn locale_changed(&mut self, locale: &LocaleEngine) -> Result<(), ComponentError> {
        tracing::debug!("locale_changed for component '{}'", self.id());
        self.locale = locale.snapshot();
        self.i18n_translators.get_mut().clear();
        // Component memo entries contain localized attributes and text. Their
        // locale key is useful for normal reuse, but clearing them here also
        // covers a catalog snapshot replacement that keeps the same locale.
        self.clear_component_memo();
        let payload = crate::locale::locale_service_payload(&locale.snapshot(), None, None);
        let mut generations = Vec::new();
        for (instance_key, runtime) in self.runtimes.lock().unwrap().iter_mut() {
            let module_id = runtime.script_ctx.module_id.clone();
            let translator = self.shared_i18n_translator(&module_id);
            runtime.script_ctx.set_shared_i18n_translator(translator);
            runtime.script_ctx.apply_service_payload("locale", &payload);
            if script_has_service_read(&runtime.script_ctx, "mesh.locale", "locale") {
                apply_service_update_with_name(
                    runtime.script_ctx.state_mut(),
                    true,
                    "locale",
                    "@mesh/shell",
                    &payload,
                );
            }
            generations.push((
                instance_key.clone(),
                runtime.script_ctx.state().mutation_generation(),
            ));
        }
        for (instance_key, generation) in generations {
            self.sync_runtime_generation(&instance_key, generation);
        }
        self.reset_render_caches(false);
        self.reactive_effects_pending = true;
        self.surface_pixels_invalid = true;
        self.invalidate_script_state();
        Ok(())
    }

    fn source_path(&self) -> Option<&Path> {
        Some(self.compiled.source_path.as_path())
    }

    fn watched_source_paths(&self) -> Vec<PathBuf> {
        let mut paths = self.compiled.watched_paths.clone();
        let validation_graph = self.frontend_validation_graph.clone();
        for path in self
            .frontend_catalog
            .watched_source_paths_for_host(self.id(), validation_graph.as_deref())
        {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths
    }

    fn apply_settings(
        &mut self,
        settings: &Arc<mesh_core_config::SettingsStore>,
    ) -> Result<bool, ComponentError> {
        let store_changed = !Arc::ptr_eq(&self.settings, settings);
        if store_changed {
            self.child_settings_cache.get_mut().clear();
        }
        self.settings = settings.clone();
        if store_changed {
            // Profile overlays produce a new effective store while retaining
            // the shared durable revision. Refresh by snapshot identity too,
            // otherwise a same-revision profile switch can retain stale
            // tooltip policy.
            self.refresh_tooltip_settings_for_store_change();
        } else {
            self.refresh_tooltip_settings();
        }
        // `motion` is part of the root's context set, seeded at tree build.
        let motion_before = self.motion_policy;
        self.refresh_motion_policy(mesh_core_scripting::clock::now());
        if motion_before != self.motion_policy {
            self.reset_render_caches(true);
            self.surface_pixels_invalid = true;
        }
        let settings_state = resolve_frontend_module_settings_with_props(
            &self.settings_namespace,
            self.settings.namespace(&self.settings_namespace),
            &self.compiled.manifest,
            self.compiled.component.props.as_ref(),
        );
        // Only what this save introduced: re-reporting the rest on every write
        // would bury the one line the user is trying to fix.
        mesh_core_config::log_settings_diagnostics(
            "settings reload",
            &mesh_core_config::new_settings_diagnostics(
                &self.settings_diagnostics,
                &settings_state.diagnostics,
            ),
        );
        self.settings_diagnostics = settings_state.diagnostics;
        let mut next_layout = settings_state.layout;
        // Geometry is a paint-time product of the component root, not a
        // settings value. Keep the last realized values while a placement
        // setting reload waits for the next CSS measurement; otherwise a
        // placement-only save briefly resets the layer surface to zero.
        next_layout.exclusive_zone = self.surface_layout.exclusive_zone;
        next_layout.margin_top = self.surface_layout.margin_top;
        next_layout.margin_right = self.surface_layout.margin_right;
        next_layout.margin_bottom = self.surface_layout.margin_bottom;
        next_layout.margin_left = self.surface_layout.margin_left;
        if !mesh_core_surface_config::surface_role_change_allowed(
            self.surface_layout.role,
            next_layout.role,
            self.surface_layout.promotable,
        ) {
            tracing::warn!(
                surface_id = %self.surface_id,
                current_role = ?self.surface_layout.role,
                requested_role = ?next_layout.role,
                "ignoring settings surface role change: surface does not declare mesh.surface.promotable"
            );
            next_layout.role = self.surface_layout.role;
        }
        if next_layout.role != self.surface_layout.role {
            self.pending_surface_role_change = Some(next_layout.role);
            // Keep the component's realized policy aligned with the current
            // compositor surface until the shell supervisor completes the
            // role transition.
            next_layout.role = self.surface_layout.role;
        } else {
            self.pending_surface_role_change = None;
        }
        let policy_update = self
            .surface_policy_generation
            .update(next_layout.policy_snapshot(0));
        let policy_changed = !policy_update.diff.is_noop();
        self.surface_policy = policy_update.current;
        let next_settings_json = settings_state.effective;
        let settings_changed = self.settings_json != next_settings_json;

        // The edge is part of the root's context set, which `@context` rules
        // across the whole tree match against.
        let edge_changed = self.surface_layout.edge != next_layout.edge;
        self.surface_layout = next_layout;
        self.settings_json = next_settings_json.clone();
        if edge_changed {
            self.republish_surface_descriptor();
            self.reset_render_caches(true);
            self.surface_pixels_invalid = true;
            self.invalidate_script_state();
        }

        if settings_changed {
            if let Some(runtime) = self
                .runtimes
                .lock()
                .unwrap()
                .get_mut(self.root_instance_key())
            {
                let ResolvedProps {
                    effective: next_host_props,
                    layers,
                } = resolve_props(
                    &self.compiled.component,
                    &HashMap::new(),
                    &next_settings_json,
                    self.root_instance_key(),
                );
                let merged_props = merge_reloaded_props(
                    runtime.script_ctx.state().get_ref("props"),
                    &runtime.host_props,
                    &next_host_props,
                    &mut runtime.script_owned_props,
                );
                if let Err(error) = runtime
                    .script_ctx
                    .set_member_state_if_changed("props", merged_props)
                {
                    tracing::warn!(
                        "failed to refresh component props after settings reload: {error}"
                    );
                } else {
                    if let Err(error) = runtime.script_ctx.set_prop_layers(layers) {
                        tracing::warn!(
                            "failed to refresh prop layers after settings reload: {error}"
                        );
                    }
                    runtime.host_props = next_host_props;
                    Self::normalize_script_props(&self.diagnostics, runtime);
                    self.reactive_effects_pending = true;
                }
            }
            if let Some(generation) = self
                .runtimes
                .lock()
                .unwrap()
                .get(self.root_instance_key())
                .map(|runtime| runtime.script_ctx.state().mutation_generation())
            {
                self.sync_runtime_generation(self.root_instance_key(), generation);
            }
        }

        if policy_changed || settings_changed {
            self.invalidate_surface_config();
        }
        Ok(policy_changed || settings_changed)
    }

    fn pending_surface_role_change(&self) -> Option<mesh_core_wayland::SurfaceRole> {
        self.pending_surface_role_change
    }

    fn reload_source(&mut self) -> Result<bool, ComponentError> {
        // Source written together with its manifest would be checked against
        // the manifest this component was mounted with; the graph reload
        // mounts a replacement with the new one.
        let manifest_mtime = super::manifest_mtime(&self.module_dir);
        if manifest_mtime != self.mounted_manifest.0 {
            if super::manifest_identity(&self.module_dir) != self.mounted_manifest.1 {
                return Ok(false);
            }
            self.mounted_manifest.0 = manifest_mtime;
        }
        let manifest = self.compiled.manifest.clone();
        let component_id = self.id().to_string();
        let previous_compiled = self.compiled.clone();
        let previous_frontend_catalog = self.frontend_catalog.clone();
        let previous_selective_service_build_supported = self.selective_service_build_supported;
        let previous_element_metric_usage = self.element_metric_usage;
        let (previous_catalog_state, published_catalog_state) = self
            .frontend_catalog_handle
            .reload_module(&component_id, &manifest, &self.module_dir)
            .map_err(|err| ComponentError::Failed {
                component_id: component_id.clone(),
                message: format!("frontend recompile failed: {err}"),
            })?;
        let recompiled = published_catalog_state
            .catalog
            .module(&component_id)
            .map(|entry| entry.compiled.clone())
            .ok_or_else(|| ComponentError::Failed {
                component_id: component_id.clone(),
                message: "frontend recompile omitted the primary catalog entry".into(),
            })?;

        let (previous_runtimes, unmount_error) = self.prepare_runtimes_for_reload();
        if let Some(error) = unmount_error {
            self.frontend_catalog_handle
                .restore_if_current(published_catalog_state.version, previous_catalog_state);
            self.restore_runtimes_after_reload(previous_runtimes);
            return Err(error);
        }

        self.compiled = recompiled;
        self.keyframe_sources.clear();
        self.selective_service_build_supported = self.compiled.supports_selective_service_build();
        self.element_metric_usage = element_metric_usage(&self.compiled);
        // Let the candidate runtime resolve embedded roots from the candidate
        // catalog, but keep the published catalog generation private until the
        // fresh environment has initialized successfully.
        self.frontend_catalog = published_catalog_state.catalog.clone();
        let previous_validation_graph = std::mem::replace(
            &mut self.frontend_validation_graph,
            published_catalog_state.validation_graph.clone(),
        );
        let replacement =
            self.create_runtime(self.root_instance_key(), &self.compiled, &HashMap::new());
        let replacement = match replacement {
            Ok(runtime) => runtime,
            Err(error) => {
                self.compiled = previous_compiled;
                self.keyframe_sources.clear();
                self.frontend_catalog = previous_frontend_catalog;
                self.frontend_validation_graph = previous_validation_graph;
                self.selective_service_build_supported = previous_selective_service_build_supported;
                self.element_metric_usage = previous_element_metric_usage;
                self.frontend_catalog_handle
                    .restore_if_current(published_catalog_state.version, previous_catalog_state);
                self.restore_runtimes_after_reload(previous_runtimes);
                return Err(error);
            }
        };

        self.clear_runtime_generation_index();
        self.frontend_catalog_changed();
        let generation = replacement.script_ctx.state().mutation_generation();
        self.runtimes.lock().unwrap().insert(
            self.instance_keys
                .borrow_mut()
                .intern(self.root_instance_key()),
            replacement,
        );
        self.register_runtime_generation(self.root_instance_key(), generation);
        self.runtime_failure.borrow_mut().take();
        self.resolve_root_runtime_issues();
        self.reactive_effects_pending = true;
        self.invalidate_script_state();
        // Prepared local-component rules own cloned selectors and declarations
        // from the previous compilation. Keeping them would rebuild the fresh
        // template against stale CSS after a hot reload.
        self.prepared_component_styles.get_mut().clear();
        // Source reload may change structure, styles, scripts, local imports,
        // or render-object identities. Drop every retained render/layout cache
        // so the next paint starts from the newly compiled module rather than
        // diffing against the stale tree from the previous source version.
        self.reset_render_caches(false);
        Ok(true)
    }

    fn frontend_catalog_changed(&mut self) -> bool {
        let state = self.frontend_catalog_handle.snapshot();
        if state.version == self.frontend_catalog_version {
            return false;
        }
        // A root whose module left the catalog belongs to a retiring profile:
        // it keeps painting its own runtime and tree until the hand-off
        // removes it. Unmounting it here would rebuild the template with no
        // script, leaving every bound attribute empty for the exit fade.
        if self.frontend_catalog.module(self.id()).is_some()
            && state.catalog.module(self.id()).is_none()
        {
            self.frontend_catalog_version = state.version;
            return false;
        }

        // Another surface can reload this module through the shared catalog.
        // The initiating surface already owns this compilation and must not
        // initialize twice. Sibling roots use the source-reload lifecycle so
        // storage is flushed before their replacements read it.
        let replacement = state
            .catalog
            .module(self.id())
            .filter(|entry| !std::ptr::eq(&*entry.compiled, &*self.compiled))
            .map(|entry| entry.compiled.clone());
        let root_changed = replacement.is_some();
        let replacement = if let Some(compiled) = replacement {
            let (previous_runtimes, unmount_error) = self.prepare_runtimes_for_reload();
            if let Some(error) = unmount_error {
                self.restore_runtimes_after_reload(previous_runtimes);
                self.record_frontend_runtime_issue(
                    "catalog replacement initialization",
                    self.root_instance_key(),
                    error,
                );
                return false;
            }
            let previous_compiled = std::mem::replace(&mut self.compiled, compiled);
            let previous_catalog =
                std::mem::replace(&mut self.frontend_catalog, state.catalog.clone());
            let previous_validation_graph = std::mem::replace(
                &mut self.frontend_validation_graph,
                state.validation_graph.clone(),
            );
            match self.create_runtime(self.root_instance_key(), &self.compiled, &HashMap::new()) {
                Ok(runtime) => {
                    self.keyframe_sources.clear();
                    self.selective_service_build_supported =
                        self.compiled.supports_selective_service_build();
                    self.element_metric_usage = element_metric_usage(&self.compiled);
                    Some(runtime)
                }
                Err(error) => {
                    self.compiled = previous_compiled;
                    self.frontend_catalog = previous_catalog;
                    self.frontend_validation_graph = previous_validation_graph;
                    self.restore_runtimes_after_reload(previous_runtimes);
                    self.record_frontend_runtime_issue(
                        "catalog replacement initialization",
                        self.root_instance_key(),
                        error,
                    );
                    return false;
                }
            }
        } else {
            None
        };

        self.frontend_catalog = state.catalog;
        self.frontend_validation_graph = state.validation_graph;
        self.frontend_catalog_version = state.version;
        if !root_changed && !state.affected_modules.contains(self.id()) {
            // The tree remains valid, but the catalog revision in the frame
            // must advance with the shared handle even when this surface does
            // not need a repaint.
            self.publish_frontend_frame();
            return false;
        }
        self.last_frontend_frame = None;
        self.failed_runtime_creations.get_mut().clear();

        let runtimes = std::mem::take(&mut *self.runtimes.lock().unwrap());
        let mut retained = HashMap::with_capacity(runtimes.len());
        for (instance_key, mut runtime) in runtimes {
            if state
                .changed_modules
                .contains(&runtime.script_ctx.module_id)
            {
                if let Err(error) =
                    Self::dispatch_runtime_hook(&self.diagnostics, &mut runtime, "unmount")
                {
                    tracing::warn!(
                        component_id = %runtime.module_id,
                        error = %error,
                        "frontend catalog replacement unmount failed"
                    );
                }
                runtime.script_ctx.drain_published_events();
                runtime.script_ctx.drain_shell_effects();
                runtime.script_ctx.drain_element_actions();
            } else {
                retained.insert(instance_key, runtime);
            }
        }
        if let Some(runtime) = replacement {
            let key = self
                .instance_keys
                .borrow_mut()
                .intern(self.root_instance_key());
            retained.insert(key, runtime);
            self.runtime_failure.borrow_mut().take();
            self.resolve_root_runtime_issues();
        }
        *self.runtimes.lock().unwrap() = retained;
        self.rebuild_runtime_generation_index();
        self.prepared_component_styles
            .get_mut()
            .retain(|module_id, _| !state.changed_modules.contains(module_id));
        self.declared_service_names =
            declared_service_names(&self.compiled, &self.frontend_catalog);

        // Instance-derived composition bookkeeping is rebuilt with the tree.
        // Keeping any of it would leave dead slot/import identities reachable
        // after a contribution or dependency changes.
        self.composition_occurrences.get_mut().clear();
        self.bound_children.get_mut().clear();
        self.component_callbacks.get_mut().clear();
        self.component_slots.get_mut().clear();
        self.component_prop_recipes.get_mut().clear();
        self.pending_component_prop_refreshes.clear();
        self.component_subtrees_patched = false;
        self.portal_hidden_bindings.get_mut().clear();
        self.pending_surface_states.get_mut().clear();
        self.ref_node_keys.get_mut().clear();
        self.deferred_script_reveal = None;
        self.reactive_effects_pending = true;
        self.reset_render_caches(false);
        self.invalidate_script_state();
        true
    }

    fn drag_source(
        &self,
        point: mesh_core_frontend_shell_adapter::TransferPoint<'_>,
    ) -> Option<mesh_core_wayland::DragSource> {
        self.outgoing_transfer(point)
    }

    fn drag_started(&mut self) {
        self.release_pointer_capture(Some(mesh_core_wayland::PRIMARY_POINTER_BUTTON));
        self.pointer_down_id = None;
        self.pointer_down_bounds = None;
        self.pointer_down_target = None;
        self.active_slider_id = None;
        self.invalidate_interaction_restyle();
    }

    fn drop_target(
        &self,
        point: mesh_core_frontend_shell_adapter::TransferPoint<'_>,
    ) -> Option<mesh_core_wayland::DropTarget> {
        self.resolve_drop_target(point).map(|(target, _)| target)
    }

    fn handle_drop(
        &mut self,
        point: mesh_core_frontend_shell_adapter::TransferPoint<'_>,
        target: &mesh_core_wayland::DropTarget,
        data: mesh_core_wayland::Transfer,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        self.deliver_drop(point, target, data)
    }

    fn handle_input(
        &mut self,
        theme: &Theme,
        width: u32,
        height: u32,
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let requests = self.handle_component_input(theme, width, height, input)?;
        Ok(self.record_frontend_host_effects(requests))
    }

    fn handle_child_surface_input(
        &mut self,
        node_key: &str,
        _theme: &Theme,
        _width: u32,
        _height: u32,
        content_offset: (f32, f32),
        input: ComponentInput,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        self.last_user_input = Some(mesh_core_scripting::clock::now());
        let Some(tree) = self.last_tree.as_ref() else {
            return Ok(Vec::new());
        };
        let Some(node) = find_node_by_key(tree, node_key) else {
            return Ok(Vec::new());
        };
        // Parent and popup share one hover path. A popup leave that arrives
        // after the parent surface reported the pointer (a deferred hover
        // bridge, or protocol events reordered around a grab) must not clear it.
        if matches!(input, ComponentInput::PointerLeave)
            && !self.hovered_event_path.iter().any(|key| key == node_key)
        {
            return Ok(Vec::new());
        }
        let origin = promoted_child_origin(node);
        let offset = (origin.0 - content_offset.0, origin.1 - content_offset.1);
        // Only the root carries the parent-surface exclusion marker. Its
        // children share the retained storage and keep their original geometry.
        let mut root = node.clone();
        root.attributes.remove(Prop::Hidden);
        let input = translate_child_surface_input(input, offset.0, offset.1);
        self.dispatch_child_surface_input(&root, offset, input)
            .map(|requests| self.record_frontend_host_effects(requests))
    }

    fn hovered_target_is_interactive(&self) -> bool {
        if let Some(interactive) = self.child_hover_interactive {
            return interactive;
        }
        let Some(tree) = self.last_tree.as_ref() else {
            return false;
        };
        self.pointer_event_target_key(tree, self.hovered_pos.0, self.hovered_pos.1)
            .is_some()
    }

    fn hovered_cursor(&self) -> Option<&'static str> {
        if self.child_hover_interactive.is_some() {
            return None;
        }
        let tree = self.last_tree.as_ref()?;
        mesh_core_interaction::pointer_cursor_at(tree, self.hovered_pos.0, self.hovered_pos.1)
            .map(mesh_core_elements::style::Cursor::css_name)
    }

    fn text_input_state(&self) -> Option<mesh_core_frontend_shell_adapter::TextInputState> {
        FrontendSurfaceComponent::text_input_state(self)
    }

    fn last_widget_tree(&self) -> Option<&WidgetNode> {
        self.last_tree.as_ref()
    }

    fn semantic_frame(&self) -> Option<&mesh_core_elements::FrameSnapshot> {
        self.last_frame_snapshot.as_ref()
    }

    fn apply_element_action(
        &mut self,
        node_key: &str,
        action: &str,
        args: serde_json::Value,
    ) -> Option<Result<Vec<CoreRequest>, ComponentError>> {
        self.apply_keyed_element_action(node_key, action, args)
    }

    fn module_actions(&self) -> Vec<String> {
        self.compiled.manifest.actions.keys().cloned().collect()
    }

    fn invoke_module_action(
        &mut self,
        action: &str,
    ) -> Option<Result<ModuleActionOutcome, ComponentError>> {
        let declared = self.compiled.manifest.actions.get(action)?.clone();
        // `run_script_call` records a handler error and swallows it, so the
        // closure reports success itself.
        let mut accepts_focus = None;
        let result = self.run_script_call(None, &declared.handler, |script_ctx| {
            accepts_focus =
                Some(script_ctx.call_action_handler(&declared.handler, &declared.args)?);
            Ok(Vec::new())
        });
        Some(result.map(|requests| match accepts_focus {
            Some(accepts_focus) => ModuleActionOutcome::Ran {
                requests: self.record_frontend_host_effects(requests),
                focus: declared.focus && accepts_focus,
            },
            None => ModuleActionOutcome::Failed,
        }))
    }

    fn child_surface_debug_tree(
        &self,
        node_key: &str,
        content_offset: (f32, f32),
    ) -> Option<WidgetNode> {
        let tree = self.last_tree.as_ref()?;
        let node = find_node_by_key(tree, node_key)?;
        let bounds = promoted_child_origin(node);
        let mut child_tree = node.clone();
        child_tree.attributes.remove(Prop::Hidden);
        // Must match `paint_child_surface`'s offset exactly: that call bakes
        // `-bounds + content_offset` in as the painter's starting offset
        // rather than into `.layout`, but for a pure translation the two are
        // equivalent, so baking it into `.layout` here keeps this a plain
        // `WidgetNode` the debug overlay can walk with no special-casing.
        offset_widget_tree_layout(
            &mut child_tree,
            -bounds.0 + content_offset.0,
            -bounds.1 + content_offset.1,
        );
        Some(child_tree)
    }

    fn child_surface_requests(&self) -> Vec<ChildSurfaceRequest> {
        let work = mesh_core_elements::frame_work::Scope::new(self.profiling_enabled);
        let Some(tree) = self.last_tree.as_ref() else {
            return Vec::new();
        };

        let mut cache = self.child_surface_cache.borrow_mut();
        if !cache.matches(tree, self.frame_revision) {
            cache.update(
                tree,
                self.last_frame_snapshot.as_ref(),
                &HashSet::new(),
                true,
                self.frame_revision,
                &|id| self.layout_animator.envelope(id),
            );
        }
        let mut requests: Vec<_> = self
            .tooltip_popup
            .iter()
            .map(|popup| popup.request())
            .collect();
        requests.extend(cache.requests().iter().cloned());
        for diagnostic in cache.diagnostics() {
            self.record_child_surface_diagnostic(diagnostic);
        }
        if self.profiling_enabled {
            let visits = work.snapshot()["child_surface_requests"];
            if visits > 0 {
                tracing::debug!(target: "mesh_profiling", surface = self.id(),
                    pass = "child_surface_requests", node_visits = visits, "frame node visits");
            }
        }
        requests
    }

    fn paint_child_surface(
        &self,
        node_key: &str,
        canvas: &mut SurfaceCanvas,
        scale: f32,
        content_offset: (u32, u32),
        exiting: bool,
    ) -> Result<bool, ComponentError> {
        let trace_phase = |phase: &str, started: Option<std::time::Instant>| {
            if let Some(started) = started {
                tracing::debug!(target: "mesh_profiling", surface = self.id(), node_key,
                    child_stage = phase, duration_us = started.elapsed().as_micros() as u64,
                    "child paint attribution");
            }
        };
        let mut phase_started = self.profiling_enabled.then(std::time::Instant::now);
        if node_key == tooltip::TOOLTIP_CHILD_KEY {
            return Ok(self.paint_tooltip_popup(canvas, scale, content_offset));
        }
        let Some(tree) = self.last_tree.as_ref() else {
            return Ok(false);
        };
        let Some(node) = find_node_by_key(tree, node_key) else {
            return Ok(false);
        };
        let bounds = promoted_child_origin(node);

        // The exiting class (when applicable) is baked into `node`'s
        // `computed_style` already: `finalize_tree` scopes it to this node's
        // subtree via `closing_child_keys` before style resolution runs, so
        // the popover's own CSS transition resolves and advances through the
        // normal per-node transition engine like any other animated style.
        // The retained node is hidden in the parent display list, but the
        // promoted target owns the node's pixels and must paint its subtree.
        let mut child_root = node.clone();
        child_root.attributes.remove(Prop::Hidden);
        let scale_policy = mesh_core_render::FractionalScale::new(scale);
        let logical_width = scale_policy.logical_extent(canvas.width());
        let logical_height = scale_policy.logical_extent(canvas.height());
        // Promoted roots are hidden in the parent display list, so its
        // subtree stamps may be absent or stop advancing. The retained widget
        // tree still tracks their animation, style and content changes.
        let retained_generation = self.retained_tree.generation();
        let mut child_display_lists = self.child_display_lists.borrow_mut();
        let entry = child_display_lists.get_or_insert(node.id);
        let hinted = self.key_hints_visible() && !exiting;
        // The overlay can extend past the display-list damage (including
        // into the popup padding). Erase the entire old cap on hide.
        entry.hint_damage = entry.hinted || hinted;
        entry.hinted = hinted;
        let display_list = &mut entry.display_list;
        display_list.set_backdrop_blur_policy(self.paint_context.backdrop_policy);
        display_list.set_refraction_source(self.paint_context.backdrop.source_beneath);
        display_list.set_compositor_glass(self.paint_context.backdrop.compositor_glass);
        trace_phase("root_snapshot", phase_started);
        phase_started = self.profiling_enabled.then(std::time::Instant::now);
        display_list.update_at_for_retained_generation_with_dirty_nodes(
            &child_root,
            retained_generation,
            self.retained_tree.render_dirty(),
            self.retained_tree.render_dirty_node_ids(),
            -bounds.0 + content_offset.0 as f32,
            -bounds.1 + content_offset.1 as f32,
            logical_width,
            logical_height,
            false,
            true,
        );

        trace_phase("display_list", phase_started);
        phase_started = self.profiling_enabled.then(std::time::Instant::now);
        let mut damage_rects = display_list.damage_rects().to_vec();
        if entry.hint_damage {
            damage_rects.clear();
        }
        // A raster can be requested solely because the physical buffer was
        // replaced (for example after a scale change) while the logical
        // display list remains unchanged. Rebuild the whole fresh buffer in
        // that case; the damage accessor below returns `None` so presentation
        // uses the matching full-surface fallback.
        if damage_rects.is_empty() {
            damage_rects.push(DamageRect {
                x: 0,
                y: 0,
                width: logical_width.max(1),
                height: logical_height.max(1),
            });
        }
        display_list.expand_damage_for_blur_regions(&mut damage_rects);
        let complete_scene = canvas.is_scene();
        if let SurfaceCanvas::Scene(scene) = canvas {
            scene.begin(display_list.frame_paint_plan());
            damage_rects = vec![DamageRect {
                x: 0,
                y: 0,
                width: logical_width,
                height: logical_height,
            }];
        }
        let selected = display_list.select_paint_commands_for_rects(
            &damage_rects,
            if complete_scene {
                DisplayListRepaintPolicy::FullSurface
            } else {
                DisplayListRepaintPolicy::MinimalDamage
            },
        );
        trace_phase("command_selection", phase_started);
        phase_started = self.profiling_enabled.then(std::time::Instant::now);
        let mut session = canvas.session();
        trace_phase("canvas_session", phase_started);
        phase_started = self.profiling_enabled.then(std::time::Instant::now);
        for damage in damage_rects {
            let physical_damage =
                scale_damage_rect_to_buffer(damage, scale, session.width(), session.height());
            session.clear_rect(
                physical_damage,
                mesh_core_elements::style::Color::TRANSPARENT,
            );
            let metrics = mesh_core_render::paint_selected_display_list_for_module_with_profiling_metrics_and_attribution_in_session_with_context(
                &selected,
                &mut session,
                scale,
                Some((
                    physical_damage.x,
                    physical_damage.y,
                    physical_damage.width,
                    physical_damage.height,
                )),
                None,
                None,
                Some(self.compiled.manifest.package.id.as_str()),
                self.profiling_enabled,
                Some(&self.paint_context),
            );
            if self.profiling_enabled {
                for class in mesh_core_render::PaintCommandClass::ALL {
                    let sample = metrics.command_attribution.get(class);
                    if sample.command_count > 0 {
                        tracing::debug!(target: "mesh_profiling", surface = self.id(), node_key,
                            child_command_class = class.label(), duration_us = sample.elapsed_micros,
                            command_count = sample.command_count, "child paint attribution");
                    }
                }
                tracing::debug!(target: "mesh_profiling", surface = self.id(), node_key,
                    child_text_shaping_us = metrics.text.shaping_micros,
                    child_icon_raster_us = metrics.icon_image_raster_micros,
                    "child paint attribution");
            }
        }
        if hinted {
            self.paint_key_hints(
                &mut session,
                scale,
                &child_root,
                (-bounds.0 + content_offset.0 as f32, -bounds.1 + content_offset.1 as f32),
            );
        }
        trace_phase("command_replay", phase_started);
        phase_started = self.profiling_enabled.then(std::time::Instant::now);
        drop(session);
        trace_phase("canvas_finalize", phase_started);
        Ok(true)
    }

    fn child_surface_present_damage(&self, node_key: &str) -> Option<Vec<DamageRect>> {
        if node_key == tooltip::TOOLTIP_CHILD_KEY {
            return None;
        }
        let node = find_node_by_key(self.last_tree.as_ref()?, node_key)?;
        let child_display_lists = self.child_display_lists.borrow();
        let entry = child_display_lists.entries.get(&node.id)?;
        let display_list = &entry.display_list;
        if entry.hint_damage || display_list.damage_rects().is_empty() {
            return None;
        }
        let mut damage = display_list.damage_rects().to_vec();
        display_list.expand_damage_for_blur_regions(&mut damage);
        Some(damage)
    }

    fn child_surface_blur_regions(&self, node_key: &str) -> Vec<DamageRect> {
        if self.closing_child_keys.contains(node_key) {
            return Vec::new();
        }
        if node_key == tooltip::TOOLTIP_CHILD_KEY {
            return self
                .tooltip_popup
                .as_ref()
                .map(tooltip::TooltipPopup::blur_regions)
                .unwrap_or_default();
        }
        let Some(tree) = self.last_tree.as_ref() else {
            return Vec::new();
        };
        let Some(node) = find_node_by_key(tree, node_key) else {
            return Vec::new();
        };
        let child_display_lists = self.child_display_lists.borrow();
        let Some(display_list) = child_display_lists.get(node.id) else {
            return Vec::new();
        };
        // Stable full-tree regions: deriving these from `paint_commands` would
        // drop the blurred nodes on scoped retained repaints, leaving an empty
        // set that the compositor reads as "blur the whole surface".
        display_list.blur_regions().to_vec()
    }

    fn child_hide_transition_ms(&self, node_key: &str) -> u64 {
        if self.motion_policy.reduced_motion {
            return 0;
        }
        let Some(tree) = self.last_tree.as_ref() else {
            return 0;
        };
        let Some(node) = find_node_by_key(tree, node_key) else {
            return 0;
        };
        opacity_transition_ms(&node.computed_style)
            .max(self.popover_closes_into_trigger_ms(node_key))
    }

    fn closing_child_animating(&self, node_key: &str) -> bool {
        fn transitioning(node: &WidgetNode, transitions: &TransitionAnimator) -> bool {
            transitions.contains_key(node.id)
                || node
                    .children
                    .iter()
                    .any(|child| transitioning(child, transitions))
        }
        // Keyframe and layout animations are not tracked per subtree, so any
        // running one keeps the popover mapped.
        if self.has_active_keyframe_animation
            || self.layout_animator.is_animating()
            || self.open_motions.child_moving(node_key)
        {
            return true;
        }
        !self.transitions.is_empty()
            && self
                .last_tree
                .as_ref()
                .and_then(|tree| find_node_by_key(tree, node_key))
                .is_some_and(|node| transitioning(node, &self.transitions))
    }

    fn fills_output(&self) -> bool {
        self.surface_fills_output
    }

    fn content_input_size(&self) -> Option<(u32, u32)> {
        // `last_surface_size` is the logical content size (from the component's own
        // `requested_layout_size`), NOT the tooltip-inflated surface size the shell's
        // SurfaceIntent reports. Confining pointer input to this rect keeps clicks over
        // the tooltip padding falling through to the windows beneath.
        self.last_surface_size
    }

    fn pointer_input_rect(&self) -> Option<DamageRect> {
        let bounds = mesh_core_interaction::pointer_input_bounds(self.last_tree.as_ref()?)?;
        let left = bounds.x.max(0.0).floor();
        let top = bounds.y.max(0.0).floor();
        let right = (bounds.x + bounds.width).max(left).ceil();
        let bottom = (bounds.y + bounds.height).max(top).ceil();
        Some(DamageRect {
            x: left as u32,
            y: top as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        })
    }

    fn paint_overflow(&self) -> PaintOverflow {
        self.paint_overflow
    }

    fn declared_or_measured_size(&self) -> (u32, u32) {
        // The shell falls back to this while the compositor's size is not
        // known. A spanning rail lays out into the configured height, so its
        // last measurement is that height; the zero `requested_layout_size`
        // reports for it would paint a 1px buffer the compositor stretches.
        self.measured_size.unwrap_or((0, 0))
    }

    fn needs_content_measure(&self) -> bool {
        self.measured_size.is_none()
    }

    fn invalidate_surface_config(&mut self) {
        FrontendSurfaceComponent::invalidate_surface_config(self);
    }

    fn node_bounds_by_key(&self, key: &str) -> Option<(f32, f32, f32, f32)> {
        let tree = self.last_tree.as_ref()?;
        find_node_bounds_by_key(tree, key, 0.0, 0.0)
    }

    fn popover_margin_left(&self) -> i32 {
        self.surface_layout.margin_left
    }

    fn apply_position(&mut self, margin_top: i32, margin_left: i32) {
        self.surface_layout.edge = Edge::Left;
        self.surface_layout.margin_top = margin_top;
        self.surface_layout.margin_left = margin_left;
        self.surface_policy = self
            .surface_policy_generation
            .update(self.surface_layout.policy_snapshot(0))
            .current;
        self.invalidate_surface_config();
    }

    fn hide_transition_ms(&self) -> u64 {
        if self.motion_policy.reduced_motion {
            return 0;
        }
        // The show/hide transition is a CSS `transition` on the surface root
        // (replacing the old manifest `display_transition`). Read the resolved
        // opacity transition time from the last painted root style; the
        // shell delays unmapping the surface by this long so the exit animation
        // (typically `opacity -> 0` under `.mesh-surface-exiting`) can play.
        // `last_tree`'s root is the synthetic `surface` wrapper; the component's
        // own template root (which carries the `transition`) is its first child.
        let Some(root) = self
            .last_tree
            .as_ref()
            .and_then(|tree| tree.children.first())
        else {
            return 0;
        };
        opacity_transition_ms(&root.computed_style).max(self.surface_closes_into_trigger_ms())
    }

    fn activated_bounds(&self) -> Option<mesh_core_elements::LayoutRect> {
        self.open_motions.activated()
    }

    fn activated_motion_key(&self) -> Option<&str> {
        self.open_motions.activated_key.as_deref()
    }

    fn set_trigger_motion_key(&mut self, key: Option<&str>) {
        self.open_motions.trigger_key = key.map(str::to_owned);
    }

    fn set_open_trigger(&mut self, trigger: Option<mesh_core_elements::LayoutRect>) {
        self.set_surface_open_trigger(trigger);
    }

    fn open_child_from_trigger(
        &mut self,
        node_key: &str,
        trigger: mesh_core_elements::LayoutRect,
    ) {
        self.open_popover_from_trigger(node_key, trigger);
    }

    fn set_surface_exiting(&mut self, exiting: bool) {
        // Ending an exit keeps its transitions: a surface shown again while it
        // leaves turns back from the pose on screen. One that finished leaving
        // drops them when the shell reports it hidden.
        if !exiting && !self.surface_exiting {
            self.reset_style_animations();
            self.surface_entering = true;
        }
        if exiting {
            self.close_surface_into_trigger();
        } else {
            self.open_surface_from_trigger();
        }
        if self.surface_exiting == exiting {
            if !exiting {
                self.invalidate_interaction_restyle();
            }
            return;
        }
        self.surface_exiting = exiting;
        self.exit_frame_painted = false;
        self.invalidate_interaction_restyle();
    }

    fn set_profile_exiting(&mut self) {
        if !self.profile_exiting {
            self.profile_exiting = true;
            self.invalidate_interaction_restyle();
        }
    }

    fn exit_settled(&self) -> bool {
        self.surface_exiting
            && self.exit_frame_painted
            && self.transitions.is_empty()
            && !self.has_active_keyframe_animation
            && !self.open_motions.surface_moving()
    }

    fn set_closing_child_keys(&mut self, keys: std::collections::HashSet<String>) {
        if self.closing_child_keys == keys {
            return;
        }
        self.closing_child_keys = keys;
        self.retarget_popover_motions();
        self.invalidate_interaction_restyle();
    }

    fn child_surface_dismissed(
        &mut self,
        node_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(tree) = self.last_tree.take() else {
            return Ok(Vec::new());
        };
        let held = self.begin_held_tree_dispatch();
        let result = self.disclosure_child_dismissed(&tree, node_key);
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        result.map(|requests| self.record_frontend_host_effects(requests))
    }

    fn pointer_pressed_on_other_surface(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        if !self.disclosures.has_entries() && self.light_dismissals.is_empty() {
            return Ok(Vec::new());
        }
        let Some(tree) = self.last_tree.take() else {
            return Ok(Vec::new());
        };
        let held = self.begin_held_tree_dispatch();
        let result = self.disclosure_pressed_elsewhere(&tree).and_then(|mut requests| {
            requests.extend(self.light_dismiss_pressed_elsewhere(&tree)?);
            Ok(requests)
        });
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        result.map(|requests| self.record_frontend_host_effects(requests))
    }

    fn awaits_outside_interaction(&self) -> bool {
        !self.light_dismissals.is_empty()
    }

    fn interacted_outside_shell(
        &mut self,
        focus_left: bool,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let Some(tree) = self.last_tree.take() else {
            return Ok(Vec::new());
        };
        let held = self.begin_held_tree_dispatch();
        let result = self.light_dismiss_outside_shell(&tree, focus_left);
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        result.map(|requests| self.record_frontend_host_effects(requests))
    }

    fn set_child_popup_placement(
        &mut self,
        node_key: &str,
        placement: Option<mesh_core_elements::PlacedPopup>,
    ) -> bool {
        let previous = self.popup_placements.get(node_key).copied().flatten();
        if previous == placement {
            return false;
        }
        self.popup_placements.insert(node_key.to_owned(), placement);
        // A closed popup shows nothing; the frame that opens it again clears
        // the old placement from its node.
        if placement.is_none() {
            return false;
        }
        self.invalidate_interaction_restyle();
        self.last_tree
            .as_ref()
            .and_then(|tree| find_node_by_key(tree, node_key))
            .is_some_and(|node| {
                let mut placed = node.clone();
                placed.set_placed_popup(placement);
                let painted = |node| {
                    mesh_core_elements::paint_node_transform(
                        mesh_core_elements::AffineTransform::default(),
                        node,
                    )
                };
                painted(&placed) != painted(node)
            })
    }

    fn set_closing_child_keys_from_slice(&mut self, keys: &[&str]) {
        if self.closing_child_keys.len() == keys.len()
            && keys
                .iter()
                .all(|key| self.closing_child_keys.contains(*key))
        {
            return;
        }
        self.closing_child_keys = keys.iter().map(|key| (*key).to_owned()).collect();
        self.retarget_popover_motions();
        self.invalidate_interaction_restyle();
    }

    fn set_entering_child_keys(&mut self, keys: std::collections::HashSet<String>) {
        if self.entering_child_keys == keys {
            return;
        }
        self.entering_child_keys = keys;
        self.invalidate_interaction_restyle();
    }

    fn set_entering_child_keys_from_slice(&mut self, keys: &[&str]) {
        if self.entering_child_keys.len() == keys.len()
            && keys
                .iter()
                .all(|key| self.entering_child_keys.contains(*key))
        {
            return;
        }
        self.entering_child_keys = keys.iter().map(|key| (*key).to_owned()).collect();
        self.invalidate_interaction_restyle();
    }

    fn allows_shrink_to_fit(&self) -> bool {
        // All surfaces are CSS content-measured, so shrink-to-fit always applies.
        true
    }

    fn inspect_script(&self, instance: Option<&str>) -> Option<serde_json::Value> {
        let runtimes = self.runtimes.try_lock().ok()?;
        let key = instance.unwrap_or_else(|| self.root_instance_key());
        let runtime = runtimes.get(key)?;
        let ctx = &runtime.script_ctx;
        let budget = ctx.budget_counters();
        let (mut template, mut background) = ctx.service_read_origins();
        template.truncate(32);
        background.truncate(32);
        Some(serde_json::json!({
            "component": runtime.module_id,
            "state_generation": ctx.state().mutation_generation(),
            "template_services": template, "background_services": background,
            "cpu_us": budget.cpu_us, "instructions": budget.instructions_executed,
            "heap_bytes": budget.attributed_heap_bytes, "heap_limit": budget.heap_limit,
            "queued_items": budget.queued_items, "queued_bytes": budget.queued_output_bytes,
        }))
    }

    fn set_profiling_enabled(&mut self, enabled: bool) {
        if enabled != self.profiling_enabled {
            for runtime in self.runtimes.lock().unwrap().values() {
                runtime.script_ctx.set_cpu_profiling(enabled);
            }
        }
        self.profiling_enabled = enabled;
        if !enabled {
            self.profiling_records.get_mut().clear();
        }
    }

    fn take_profiling_records(&mut self) -> Vec<ComponentProfilingRecord> {
        std::mem::take(self.profiling_records.get_mut())
    }

    fn take_invalidation_snapshot(
        &mut self,
    ) -> Option<mesh_core_debug::ProfilingInvalidationSnapshot> {
        self.invalidation_snapshot.take()
    }

    fn take_present_damage(&mut self) -> Vec<DamageRect> {
        std::mem::take(&mut self.last_present_damage_rects)
    }

    fn wants_immediate_rerender(&self) -> bool {
        // Only dirt the pass just raised and left unresolved asks for a second
        // pass before present. A live transition, keyframe, smooth scroll, or
        // momentum keeps `wants_render` true and re-arms the next frame; taking
        // that as a corrective pass paints every animated frame twice.
        if !(self.dirty || self.style_only_dirty) || self.next_frame_only_dirty {
            return false;
        }
        let configure_only = !self.dirty
            && !self.dirty_types.is_empty()
            && self
                .dirty_types
                .difference(ComponentDirtyFlags::SURFACE_CONFIG)
                .is_empty();
        !configure_only
    }

    fn receive_focus_transfer(
        &mut self,
        target: &TabFocusTarget,
        return_focus: Option<(String, String)>,
        close_on_focus_leave: bool,
    ) {
        if let Some(traversal) = self.last_tree.as_ref().map(collect_focus_traversal) {
            self.apply_focus_transfer_from_traversal(
                &traversal,
                target,
                return_focus,
                close_on_focus_leave,
            );
        } else {
            // No tree yet — defer via pending_auto_focus and keep return target.
            self.pending_auto_focus = true;
            self.return_focus = return_focus;
            self.close_on_focus_leave = close_on_focus_leave;
        }
    }

    fn release_focus_for_transfer(&mut self) {
        self.clear_focus_for_transfer();
    }

    fn receive_keyboard_entry(&mut self) {
        let target = match self.focused_key.clone() {
            Some(key) => TabFocusTarget::AtKey(key),
            None => TabFocusTarget::First,
        };
        let return_focus = self.return_focus.take();
        let close_on_focus_leave = self.close_on_focus_leave;
        self.receive_focus_transfer(&target, return_focus, close_on_focus_leave);
    }

    fn set_secret_length(
        &mut self,
        characters: usize,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let requests = self.show_secret_length(characters)?;
        Ok(requests.map(|requests| self.record_frontend_host_effects(requests)))
    }

    fn register_popover_trigger(&mut self, trigger_key: String, popover_surface: String) {
        self.triggered_popovers.insert(trigger_key, popover_surface);
    }

    fn unregister_popover_trigger(&mut self, popover_surface: &str) {
        self.triggered_popovers
            .retain(|_, surface| surface != popover_surface);
    }

    fn set_keyboard_mode_override(&mut self, mode: Option<KeyboardMode>) {
        self.keyboard_mode_override = mode;
        let mut policy_layout = self.surface_layout.clone();
        if let Some(mode) = mode {
            policy_layout.keyboard_mode = mode;
        }
        self.surface_policy = self
            .surface_policy_generation
            .update(policy_layout.policy_snapshot(0))
            .current;
        self.invalidate_surface_config();
    }

    fn set_popup_promoted(&mut self, promoted: bool) {
        self.popup_promoted = promoted;
    }

    fn set_child_surface_promoted(&mut self, node_key: &str, promoted: bool) -> bool {
        if node_key == "root" || node_key.is_empty() {
            return false;
        }
        let changed = if promoted {
            self.promoted_window_keys.insert(node_key.to_string())
        } else {
            self.promoted_window_keys.remove(node_key)
        };
        if changed {
            // The node remains owned by this tree, but its layout and paint
            // ownership move across the parent/window seam.
            self.invalidate(
                ComponentDirtyFlags::TREE_REBUILD
                    | ComponentDirtyFlags::STYLE
                    | ComponentDirtyFlags::LAYOUT
                    | ComponentDirtyFlags::PAINT
                    | ComponentDirtyFlags::METRICS,
            );
        }
        changed
    }

    fn display_list_first_paint_command(&self) -> Option<&DisplayPaintCommand> {
        self.retained_display_list.first_paint_command()
    }
    fn display_list_paint_commands(&self) -> &[DisplayPaintCommand] {
        self.retained_display_list.paint_commands()
    }

    fn display_list_blur_regions(&self) -> &[DamageRect] {
        // Compositor blur cannot fade with the exit transition; kept, it would
        // show as an empty frosted panel after the content has faded out.
        if self.surface_exiting {
            return &[];
        }
        self.retained_display_list.blur_regions()
    }

    fn tooltip_blur_regions(&self) -> &[DamageRect] {
        if self.surface_exiting {
            return &[];
        }
        &self.tooltip_blur_regions
    }

    fn display_list_generation(&self) -> u64 {
        self.retained_display_list.generation()
    }

    fn child_surface_paint_generation(&self, node_key: &str) -> Option<u64> {
        if node_key == tooltip::TOOLTIP_CHILD_KEY {
            return self
                .tooltip_popup
                .as_ref()
                .map(tooltip::TooltipPopup::paint_generation);
        }
        find_node_by_key(self.last_tree.as_ref()?, node_key)?;
        Some(self.retained_tree.generation().wrapping_add(self.key_hints.generation))
    }

    fn recording_shortcut(&self) -> bool {
        self.last_tree.as_ref().is_some_and(|tree| self.shortcut_recorder(tree).is_some())
    }

    fn set_key_hints(&mut self, enabled: Option<bool>) {
        self.set_key_hints_visible(enabled);
    }

    fn debug_keybinds(&self) -> Vec<mesh_core_debug::DebugKeybindEntry> {
        self.debug_surface_keybinds()
    }
}

/// Whether every dirty node that the last element-metric publication
/// included still has the attributes its snapshot was built from.
fn published_element_attributes_unchanged(
    tree: &WidgetNode,
    dirty: &HashSet<NodeId>,
    published: &HashMap<NodeId, u64>,
) -> bool {
    fn unchanged(
        node: &WidgetNode,
        dirty: &HashSet<NodeId>,
        published: &HashMap<NodeId, u64>,
        remaining: &mut usize,
    ) -> bool {
        if *remaining == 0 {
            return true;
        }
        if dirty.contains(&node.id)
            && let Some(hash) = published.get(&node.id)
        {
            *remaining -= 1;
            if *hash != super::runtime_tree::element_metric_attributes_hash(node) {
                return false;
            }
        }
        node.children
            .iter()
            .all(|child| unchanged(child, dirty, published, remaining))
    }
    let mut remaining = dirty
        .iter()
        .filter(|id| published.contains_key(id))
        .count();
    !dirty.is_empty() && unchanged(tree, dirty, published, &mut remaining) && remaining == 0
}

/// Element metrics report the final layout, so a node whose painted box alone
/// moved (a layout animation frame) publishes the same snapshot.
fn retained_dirty_affects_element_metrics(dirty: RetainedTreeDirtySummary) -> bool {
    dirty.inserted > 0
        || dirty.removed > 0
        || dirty.layout > dirty.painted_box_only
        || dirty.attributes > 0
        || dirty.children > 0
}


impl FrontendSurfaceComponent {
    /// Paints, then paints again when the pass changed a windowed list's
    /// range, so the surface is presented with the rows it will show rather
    /// than one frame later. Damage accumulates across the passes. GPU
    /// canvases keep the single pass.
    fn paint_settled(
        &mut self,
        theme: &Theme,
        extent: SurfaceExtent,
        canvas: &mut SurfaceCanvas,
        scale: f32,
    ) -> Result<(), ComponentError> {
        self.virtual_window_changed = false;
        self.paint_pass(theme, extent, canvas, scale)?;
        for _ in 0..MAX_SETTLE_PASSES {
            if !self.virtual_window_changed || canvas.as_raster_mut().is_none() {
                break;
            }
            self.virtual_window_changed = false;
            self.paint_pass(theme, extent, canvas, scale)?;
        }
        Ok(())
    }

    fn paint_pass(
        &mut self,
        theme: &Theme,
        extent: SurfaceExtent,
        canvas: &mut SurfaceCanvas,
        scale: f32,
    ) -> Result<(), ComponentError> {
        let _span = tracing::debug_span!("paint", surface = %self.id()).entered();
        let frame_work = mesh_core_elements::frame_work::Scope::new(self.profiling_enabled);
        self.paint_scale = scale;
        self.script_unit_scale = theme.ui_scale();
        self.prepare_interaction_frame();
        // Capture and clear dirty flags up front. paint is the work-doer; if
        // anything during paint (measured_size change, active animation) needs
        // another frame, it sets a flag again and wants_render picks it up.
        let (requested_width, requested_height) = self.requested_layout_size();
        // The fallback for an unmeasured surface is the *content* extent, never
        // the padded one. When these were one argument, a surface that had not
        // measured itself yet fell back to the padded surface and laid its first
        // frame out — and recorded `last_surface_size` — against the tooltip
        // reserve, e.g. 1920x201 for a 1920x56 bar.
        let bound = extent.compositor_bound();
        self.compositor_bound_extent = bound;
        let content_width = if requested_width == 0 || (bound && extent.content_width_known()) {
            extent.content_width().max(1)
        } else {
            requested_width.max(1)
        };
        let content_height = if requested_height == 0 || (bound && extent.content_height_known()) {
            extent.content_height().max(1)
        } else {
            requested_height.max(1)
        };
        // An axis with neither a measurement of its own nor a size from the
        // shell has no layout box yet. The numbers above still stand in for it
        // (the buffer and the damage rects need real pixels), but the surface
        // root lays it out as `auto` so this paint measures what the content
        // wants instead of what the placeholder allows — a 56px bar in a 1px
        // stand-in surface measures 1px, and `render_layout` would then send
        // that 1px on to the compositor as the bar's height, for good.
        self.unmeasured_root_axes = (
            requested_width == 0 && !extent.content_width_known(),
            requested_height == 0 && !extent.content_height_known(),
        );
        if !self.unmeasured_root_axes.0 {
            self.last_definite_root_size.0 = Some(content_width);
        }
        if !self.unmeasured_root_axes.1 {
            self.last_definite_root_size.1 = Some(content_height);
        }
        // Observe the content size BEFORE snapshotting dirty flags: a size
        // change raises CONTAINER|LAYOUT|PAINT|METRICS, and this very paint is the
        // one that rebuilds at the new size — snapshotting first would leave
        // those flags pending and burn one extra full frame per resize.
        self.observe_surface_size_preserving_layout_animation(content_width, content_height);
        self.observe_surface_content_origin_preserving_layout_animation(extent.content_origin());
        self.resolve_container_dirty(theme, content_width, content_height);
        // Settle effects BEFORE the dirty flags are snapshotted, so an effect
        // that does invalidate lands in this frame rather than costing an
        // extra one, and so the path decision below can see whether the effects
        // changed anything a template reads.
        let paint_ran_effects = self.reactive_effects_pending;
        self.run_pending_effects();
        self.wake_due_animation_hold(mesh_core_scripting::clock::now());
        let animation_only_frame = std::mem::take(&mut self.animation_only_dirty);
        if self.surface_entering && !self.popup_promoted {
            // A top-level surface reopens straight into its resting styles.
            // Animating from an entering pose would let global width/height
            // transitions squash the first settled frame of drawers like the
            // debug inspector, so it has no entering frame to paint.
            self.surface_entering = false;
            self.snap_transitions_once = true;
        }
        let snap_transitions = std::mem::take(&mut self.snap_transitions_once);
        // Seeding focus from the retained tree lets this paint's restyle
        // include it, rather than raising a second pass after the build.
        if self.pending_auto_focus
            && self.focused_key.is_none()
            && let Some(tree) = self.last_tree.clone()
            && next_focus_target(&tree, None, false).is_some()
        {
            self.apply_pending_auto_focus(&tree);
        }
        // `wants_render` also holds for live animations and child-surface
        // lifecycles, so a frame can arrive with nothing dirty. The retained
        // tree is current as it stands: such a frame repaints, it does not
        // rebuild every node.
        let clean_frame = !self.dirty && !self.style_only_dirty && self.dirty_types.is_empty();
        let (requires_tree_rebuild, can_use_retained_path, dirty_types, _) =
            self.take_dirty_for_paint();
        self.record_component_frame_dirty(dirty_types);
        let dirty_types = if clean_frame {
            ComponentDirtyFlags::PAINT
        } else {
            dirty_types
        };
        let paint_width = extent.padded_width().max(content_width).max(1);
        let paint_height = extent.padded_height().max(content_height).max(1);
        self.publish_virtual_viewport_hint(paint_width.max(paint_height) as f32);
        // The paint buffer's physical size tracks `paint_width`/`paint_height`
        // (content plus the tooltip overlay reserve, times scale), not the
        // content-only dimensions `observe_surface_size` watches above. A
        // tooltip appearing/disappearing changes the buffer size without
        // changing content size, so the caller (`Shell::render_components`)
        // reallocates a fresh, zeroed `PixelBuffer` that `observe_surface_size`
        // never notices. Without forcing a full repaint here, only the dirty
        // diff gets drawn into the new buffer and everything else stays
        // transparent.
        if self.last_painted_buffer_size != Some((canvas.width(), canvas.height())) {
            self.surface_pixels_invalid = true;
        }
        self.last_painted_buffer_size = Some((canvas.width(), canvas.height()));
        // Pointer-enter handlers can update script state while the same input
        // event changes the hovered pseudo-state. The narrow script builder
        // intentionally reuses native subtrees, including their computed
        // styles; using it for this combined invalidation would leave those
        // subtrees with their pre-hover appearance even though annotation has
        // correctly marked them hovered. A simultaneous theme swap likewise
        // invalidates styles on clean branches of a narrow script update.
        let script_needs_full_build = dirty_types.contains(ComponentDirtyFlags::SCRIPT_NARROW)
            && (dirty_types.contains(ComponentDirtyFlags::STATE) || self.active_theme_stale.get());
        let use_retained_style_path = !requires_tree_rebuild
            && (can_use_retained_path || clean_frame)
            && self.last_tree.is_some()
            && !self.reactive_effects_pending
            && !script_needs_full_build;
        // Mirrors `finalize_tree`'s paint-only restyle: the retained styles are
        // reused as they are, so no transition can start this frame.
        let styles_unchanged = use_retained_style_path
            && !dirty_types.is_empty()
            && dirty_types
                .difference(ComponentDirtyFlags::LAYOUT | ComponentDirtyFlags::STYLES_KEPT)
                .is_empty();
        let run_style_animation_pass = self.should_run_style_animation_pass(styles_unchanged);
        let previous_animation_snapshot =
            (run_style_animation_pass && use_retained_style_path && !snap_transitions)
                .then(|| self.last_frame_snapshot.clone())
                .flatten();
        let previous_visual_styles = if previous_animation_snapshot.is_none()
            && run_style_animation_pass
            && !snap_transitions
            && self.last_tree.is_some()
        {
            self.take_previous_visual_styles()
        } else {
            HashMap::new()
        };
        let surface_css_props = self.surface_css_props();
        self.pending_animation_pass =
            run_style_animation_pass.then(|| super::animation::PendingAnimationPass {
                previous_snapshot: previous_animation_snapshot,
                previous_visual_styles,
            });
        let patched_node_count = self.patched_binding_nodes.len() as u64;
        let bindings_patched = patched_node_count > 0;
        let subtrees_replaced = self.component_subtrees_patched;
        let mut tree_was_rebuilt = false;
        let mut tree = if dirty_types.contains(ComponentDirtyFlags::SCRIPT_NARROW)
            && !script_needs_full_build
        {
            tree_was_rebuilt = true;
            self.narrow_script_update(theme, content_width, content_height, &surface_css_props)
        } else if use_retained_style_path {
            match self.restyle_retained_tree(
                theme,
                content_width,
                content_height,
                dirty_types,
                animation_only_frame,
                &surface_css_props,
            ) {
                Some(t) => t,
                None => {
                    tree_was_rebuilt = true;
                    self.build_tree_with_surface_css_props(
                        theme,
                        content_width,
                        content_height,
                        &surface_css_props,
                    )
                }
            }
        } else {
            tree_was_rebuilt = true;
            self.build_tree_with_surface_css_props(
                theme,
                content_width,
                content_height,
                &surface_css_props,
            )
        };
        self.component_subtrees_patched = false;
        let structure_rebuilt = tree_was_rebuilt || subtrees_replaced;
        self.effects_changed_templates = false;
        self.apply_pending_auto_focus(&tree);
        self.apply_pending_embedded_popover_focus(&tree);
        self.deferred_script_focus_frame_painted();
        self.focus_reveal_frame_painted();
        let stable_interaction_inputs = !structure_rebuilt
            && bindings_patched
            && self
                .layout_state
                .changed_nodes
                .as_ref()
                .is_some_and(HashSet::is_empty)
            && self.text_patch_preserves_interaction_targets(&tree);
        if structure_rebuilt
            || (bindings_patched && !stable_interaction_inputs)
            || self.primitives_need_focus_refresh()
        {
            self.refresh_focus_scopes(&tree);
        }
        if !stable_interaction_inputs {
            self.prune_stale_interaction_targets(&tree);
        }
        let disclosure_change = std::mem::take(&mut self.disclosures.bindings_changed);
        if structure_rebuilt || disclosure_change {
            self.refresh_disclosures(&tree);
        }
        if !self.comboboxes.is_empty() {
            self.reconcile_combobox(&tree);
        }
        #[cfg(test)]
        {
            self.style_animation_passes += u64::from(run_style_animation_pass);
        }
        let mut animation_dirty_roots = self.animation_pass_dirty_roots.take().unwrap_or_default();
        self.record_interaction_frame_dirty(
            animation_dirty_roots.iter().copied(),
            mesh_core_interaction::InteractionDirtyFlags::ANIMATION,
        );
        if !animation_dirty_roots.is_empty() {
            // The previous frame's cached child text is valid only outside all
            // changes made this frame, including any preceding script/restyle.
            self.retained_update_dirty_nodes
                .extend(animation_dirty_roots.iter().copied());
            if let (Some(previous), Some(roots)) =
                (&self.last_frame_snapshot, &self.retained_update_dirty_roots)
            {
                if let Some(normalized) = previous.normalize_accessibility_dirty(
                    &mut tree,
                    &self.retained_update_dirty_nodes,
                    roots,
                ) {
                    self.retained_update_dirty_nodes.extend(normalized);
                } else {
                    self.retained_update_dirty_roots = None;
                }
            } else {
                mesh_core_elements::normalize_accessibility_with_validated_structure(&mut tree);
            }
        }
        if !animation_dirty_roots.is_empty() {
            let selection_dirty = self.annotate_selection_tree(&mut tree, theme, false);
            self.retained_update_dirty_nodes.extend(selection_dirty);
        }
        let retained_update_dirty_roots = self.retained_update_dirty_roots.take();
        #[cfg(test)]
        let retained_update_dirty_roots =
            retained_update_dirty_roots.filter(|_| !self.force_full_retained_update);
        // Animation-sampled nodes are already single dirty nodes above. The
        // sampling pass reports every node whose own sample changed. Layout's
        // change report already includes ancestors and siblings it moved.
        animation_dirty_roots.clear();
        self.animation_dirty_node_ids_scratch = animation_dirty_roots;
        self.advance_interaction_frame(
            mesh_core_interaction::InteractionFramePhase::AnimationSampled,
        );
        // Render fingerprints are synchronized inside the authoritative
        // retained-tree pass, so this stage now covers that consolidated work.
        let render_object_started = std::time::Instant::now();
        for &id in &self.retained_update_dirty_nodes {
            self.frame_dirty.mark(
                id,
                mesh_core_elements::ChangeClass::PAINT
                    | mesh_core_elements::ChangeClass::A11Y
                    | mesh_core_elements::ChangeClass::HIT,
            );
        }
        let mut painted_geometry = std::mem::take(&mut self.painted_geometry_nodes);
        let geometry_painted_this_frame = painted_geometry.clone();
        let retained_dirty = if let (Some(roots), Some(snapshot)) = (
            retained_update_dirty_roots.as_ref(),
            self.last_frame_snapshot.as_ref(),
        ) {
            // A node only a layout animation moved keeps its style,
            // attribute and state fingerprints; anything else written to it
            // this frame takes the complete diff.
            painted_geometry.retain(|id| {
                self.frame_dirty.get(*id) == mesh_core_elements::ChangeClass::PAINT
                    && !self.retained_update_dirty_nodes.contains(id)
                    && !roots.contains(id)
            });
            self.retained_tree.synchronize_changes(
                &tree,
                snapshot,
                &self.frame_dirty,
                roots,
                &painted_geometry,
            )
        } else if let Some(mut changed) = self.relaid_changed_nodes.take() {
            changed.extend(self.retained_update_dirty_nodes.iter().copied());
            changed.extend(painted_geometry.iter().copied());
            self.retained_tree.synchronize_relaid_tree(&tree, &changed)
        } else {
            self.retained_tree.synchronize_rebuilt_tree(&tree)
        };
        #[cfg(test)]
        if std::env::var_os("MESH_VERIFY_RETAINED").is_some() {
            self.retained_tree.assert_complete(&tree);
        }
        let retained_tree_generation = self.retained_tree.generation();
        let render_object_dirty = self.retained_tree.render_dirty();
        self.record_profiling_stage_with_elapsed(
            mesh_core_debug::ProfilingStage::RenderObjectSync,
            render_object_started.elapsed(),
            Some("rebuild"),
        );
        self.capture_finalized_frame(&tree);

        let tooltip = self.compute_tooltip_state(
            theme,
            &tree,
            retained_tree_generation,
            paint_width,
            paint_height,
        );

        let surface_damage = DamageRect {
            x: 0,
            y: 0,
            width: paint_width,
            height: paint_height,
        };
        // A desktop layer can reserve space below its layout for painted
        // overflow.
        let desktop = self.surface_layout.role == mesh_core_wayland::SurfaceRole::Layer
            && self.surface_layout.layer == mesh_core_wayland::Layer::Bottom
            && self.surface_layout.edge == Edge::Top
            && !self.popup_promoted;
        let display_list_started = std::time::Instant::now();
        let display_list_span = tracing::debug_span!("display_list_update").entered();
        self.retained_display_list
            .set_backdrop_blur_policy(self.paint_context.backdrop_policy);
        self.retained_display_list
            .set_refraction_source(self.paint_context.backdrop.source_beneath);
        self.retained_display_list
            .set_compositor_glass(self.paint_context.backdrop.compositor_glass);
        let motion_anchors = self.layout_motion_anchor_ids();
        let mut motion_damage = self.layout_motion_damage(&motion_anchors);
        if motion_damage.is_none() {
            self.surface_pixels_invalid = true;
        }
        let display_list_metrics = self.retained_display_list.update_for_retained_fingerprints(
            &tree,
            retained_tree_generation,
            render_object_dirty,
            self.retained_tree.render_dirty_node_ids(),
            &|id| self.retained_tree.render_fingerprint(id),
            surface_damage.width,
            surface_damage.height,
            self.surface_pixels_invalid,
            true,
        );
        if let Some(damage) = motion_damage.as_mut() {
            // The anchors' extents before and after the move cover both the
            // pixels the boxes left and the ones they reached.
            damage.extend(
                motion_anchors
                    .iter()
                    .filter_map(|id| self.retained_display_list.painted_subtree_bounds(*id)),
            );
        }
        drop(display_list_span);
        self.record_profiling_stage_with_elapsed(
            mesh_core_debug::ProfilingStage::RetainedDisplayListUpdate,
            display_list_started.elapsed(),
            Some("rebuild"),
        );
        let current_tooltip_damage =
            tooltip_damage_rect(tooltip.as_ref(), paint_width, paint_height);
        let mut tooltip_damage_rects = std::mem::take(&mut self.tooltip_damage_scratch);
        damage_rects_from_options_into(
            [current_tooltip_damage, self.last_tooltip_damage],
            surface_damage,
            &mut tooltip_damage_rects,
        );
        let current_visual_commands = (
            self.retained_display_list.paint_commands_snapshot(),
            surface_damage,
        );
        let mut dirty_node_visual_damage_rects =
            std::mem::take(&mut self.dirty_node_visual_damage_scratch);
        dirty_node_visual_damage_rects.clear();
        let mut visual_damage_rects = std::mem::take(&mut self.visual_damage_scratch);
        visual_damage_rects.clear();
        // Only these dirty kinds move painted pixels without a display-entry
        // change, so only they need the dirty nodes' previous and current
        // painted bounds; other frames skip both command scans.
        if render_object_dirty.reordered > 0
            || render_object_dirty.transform > 0
            || render_object_dirty.opacity > 0
            || render_object_dirty.material > 0
        {
            let dirty_ids = self.retained_tree.render_dirty_node_ids();
            let (mut previous, mut current) =
                std::mem::take(&mut self.visual_damage_lookup_scratch);
            previous.clear();
            current.clear();
            if let Some((commands, surface)) = &self.last_visual_commands {
                mesh_core_render::display_list::visual_damage_rects_into(
                    commands,
                    *surface,
                    |id| dirty_ids.contains(&id),
                    &mut previous,
                );
            }
            mesh_core_render::display_list::visual_damage_rects_into(
                &current_visual_commands.0,
                surface_damage,
                |id| dirty_ids.contains(&id),
                &mut current,
            );
            damage_rects_for_node_ids_into(
                &current,
                dirty_ids,
                &previous,
                surface_damage,
                &mut dirty_node_visual_damage_rects,
            );
            self.visual_damage_lookup_scratch = (previous, current);
            merge_damage_rects(
                &mut visual_damage_rects,
                dirty_node_visual_damage_rects.iter().copied(),
                surface_damage,
            );
        }
        merge_damage_rects(
            &mut visual_damage_rects,
            motion_damage.into_iter().flatten(),
            surface_damage,
        );
        let effective_damage_rects = std::mem::take(&mut self.effective_damage_scratch);
        let mut effective_damage = select_effective_damage_rects(
            display_list_metrics,
            self.retained_display_list.damage_rects(),
            surface_damage,
            requires_tree_rebuild,
            !canvas.is_scene()
                && !self.buffer_overlaid
                && !self.retained_display_list.scroll_shifts().is_empty(),
            &visual_damage_rects,
            &tooltip_damage_rects,
            effective_damage_rects,
        );
        // Blur regions are all-or-nothing: a backdrop-filter node re-reads the
        // pixels beneath it and a `filter: blur()` layer resolves as one image,
        // so damage touching either must repaint the whole region or the blur
        // would mix freshly painted and stale-frame pixels.
        if !effective_damage.full_surface
            && self
                .retained_display_list
                .expand_damage_for_blur_regions(&mut effective_damage.rects)
        {
            effective_damage.rect = bounding_damage_rect(&effective_damage.rects, surface_damage);
        }
        // Key caps sit on top of the surface's pixels, so showing, moving or
        // removing them repaints the whole surface.
        if (self.key_hints_visible() || self.key_hints.repaint) && !effective_damage.full_surface {
            effective_damage = EffectiveDamage {
                rects: vec![surface_damage],
                rect: Some(surface_damage),
                full_surface: true,
                policy: DisplayListRepaintPolicy::FullSurface,
            };
        }
        let complete_scene = canvas.is_scene();
        let has_parent_damage = !effective_damage.rects.is_empty();
        if has_parent_damage && let SurfaceCanvas::Scene(scene) = canvas {
            let mut plan = self.retained_display_list.frame_paint_plan().clone();
            plan.inputs.surface_size = Some((paint_width, paint_height));
            plan.damage.logical = effective_damage.rects.clone().into();
            plan.damage.surface = surface_damage;
            plan.damage.logical_bounds = effective_damage.rect.unwrap_or_default();
            plan.damage.full_surface = effective_damage.full_surface;
            scene.begin(&plan);
        }
        // Shared-tree animation can change only a promoted child. Keep the
        // parent's pixels and complete GPU scene when its damage is empty.
        let mut session = has_parent_damage.then(|| canvas.session());
        let present_override = if complete_scene {
            None
        } else {
            session.as_mut().and_then(|session| {
                self.shift_scrolled_viewports(
                    &mut effective_damage,
                    session,
                    scale,
                    current_tooltip_damage,
                )
            })
        };
        let _paint_damage = if effective_damage.full_surface {
            Some(surface_damage)
        } else {
            effective_damage.rect
        };
        {
            let measured_geometry = measured_surface_geometry(
                &tree,
                (content_width, content_height),
                self.surface_layout.edge,
            );
            let measured_size = measured_geometry.content_size;
            let overflow = if measured_geometry.fills_output || self.popup_promoted {
                self.surface_envelope_reserve = None;
                PaintOverflow::default()
            } else {
                self.surface_root_paint_overflow_with_envelope(&tree, desktop)
            };
            if self.paint_overflow != overflow {
                self.paint_overflow = overflow;
                self.invalidate_surface_config();
            }
            if self.measured_size != Some(measured_size) {
                self.measured_size = Some(measured_size);
                self.last_measured_size = Some(measured_size);
                // Only schedule a surface reconfigure when the measurement
                // actually disagrees with the size this paint laid out
                // against. `observe_surface_size` clears `measured_size`
                // whenever the available size changes, so without this guard
                // the None → Some re-measure after a self-inflicted resize
                // (content measured smaller, surface reconfigured to match)
                // would invalidate one extra frame per settle and oscillating
                // tests/surfaces would never converge. A spanned axis is the
                // compositor's, so its measurement cannot disagree.
                let (spans_width, spans_height) = self.compositor_sized_axes(
                    measured_geometry.spans_width,
                    measured_geometry.spans_height,
                );
                if (!spans_width && measured_size.0 != content_width)
                    || (!spans_height && measured_size.1 != content_height)
                {
                    self.invalidate_surface_config();
                }
            }
            if self.surface_fills_output != measured_geometry.fills_output
                || self.surface_spans_width != measured_geometry.spans_width
                || self.surface_spans_height != measured_geometry.spans_height
            {
                self.surface_fills_output = measured_geometry.fills_output;
                self.surface_spans_width = measured_geometry.spans_width;
                self.surface_spans_height = measured_geometry.spans_height;
                self.invalidate_surface_config();
            }
            if self.surface_layout.exclusive_zone != measured_geometry.exclusive_zone
                || [
                    self.surface_layout.margin_top,
                    self.surface_layout.margin_right,
                    self.surface_layout.margin_bottom,
                    self.surface_layout.margin_left,
                ] != measured_geometry.margins
            {
                self.surface_layout.exclusive_zone = measured_geometry.exclusive_zone;
                self.surface_layout.margin_top = measured_geometry.margins[0];
                self.surface_layout.margin_right = measured_geometry.margins[1];
                self.surface_layout.margin_bottom = measured_geometry.margins[2];
                self.surface_layout.margin_left = measured_geometry.margins[3];
                self.surface_policy = self
                    .surface_policy_generation
                    .update(self.surface_layout.policy_snapshot(0))
                    .current;
                self.invalidate_surface_config();
            }
        }
        // Element metrics depend on geometry plus ref/id/scroll attributes,
        // not paint-only style or interaction state. Avoid rebuilding and
        // fingerprinting the full JSON snapshot when the retained diff proves
        // those inputs are unchanged.
        // A frame with no geometry, scroll or structure change moves
        // nothing, so a published snapshot differs only where the node's own
        // attributes do. The retained ATTRIBUTES flag also covers the
        // accessibility projection, which a clock's digits change on every
        // ancestor; those keep their snapshots.
        let attributes_only = retained_dirty.inserted == 0
            && retained_dirty.removed == 0
            && retained_dirty.layout == retained_dirty.painted_box_only
            && retained_dirty.children == 0;
        let element_metrics_changed = retained_dirty_affects_element_metrics(retained_dirty)
            && !(attributes_only
                && published_element_attributes_unchanged(
                    &tree,
                    self.retained_tree.dirty_node_ids(),
                    &self.element_metric_nodes.borrow(),
                ));
        let element_metric_usage = self.surface_element_metric_usage();
        if element_metric_usage.any() && element_metrics_changed {
            self.publish_element_metrics(&tree, element_metric_usage);
        }

        // A list can first appear in a narrow rebuild (a popover opening), so
        // structural changes also look for windowed lists.
        let structure_changed = retained_dirty.inserted > 0 || retained_dirty.removed > 0;
        if (self.virtual_lists_seen.any || requires_tree_rebuild || structure_changed)
            && (requires_tree_rebuild
                || structure_changed
                || self.virtual_lists_seen.unmeasured
                || !dirty_types
                    .difference(ComponentDirtyFlags::PAINT)
                    .is_empty())
        {
            self.update_virtual_windows(&tree);
        }

        let effective_damage_area = effective_damage.damage_area(display_list_metrics.surface_area);
        let paint_bounding_rect = matches!(
            effective_damage.policy,
            DisplayListRepaintPolicy::BoundingRect
        ) && effective_damage.rects.len() > 1
            && effective_damage.rect.is_some_and(|damage| {
                effective_damage_area > 0
                    && damage.area() <= effective_damage_area.saturating_mul(3)
            });
        let selected_paint = if paint_bounding_rect {
            self.retained_display_list
                .select_paint_commands(effective_damage.rect, effective_damage.policy)
        } else {
            self.retained_display_list
                .select_paint_commands_for_rects(&effective_damage.rects, effective_damage.policy)
        };
        #[cfg(test)]
        if self.focused_proof_enabled {
            let focused_proof_snapshot = mesh_core_render::build_focused_proof_snapshot(
                &tree,
                render_object_dirty,
                display_list_metrics,
                &selected_paint,
            );
            for diagnostic in &focused_proof_snapshot.diagnostics {
                self.record_focused_proof_diagnostic(diagnostic);
            }
            self.focused_proof_snapshot = Some(focused_proof_snapshot);
        }
        let narrow_path = self.narrow_path_active;
        let affected_count = self.affected_node_count;
        self.narrow_path_active = false;
        self.affected_node_count = 0;
        self.invalidation_snapshot = Some(mesh_core_debug::ProfilingInvalidationSnapshot {
            node_visits: Default::default(),
            full_rebuild: requires_tree_rebuild,
            retained_path: use_retained_style_path,
            retained_generation: self.retained_tree.generation(),
            component: dirty_types.to_debug_counts(),
            retained: retained_dirty.to_debug_counts(),
            paint: retained_paint_snapshot(selected_paint.metrics(), &effective_damage),
            text: mesh_core_debug::TextCacheSnapshot::default(),
            narrow_path,
            affected_node_count: affected_count,
            patched_node_count,
        });
        tracing::trace!(
            "retained widget tree '{}' generation={} dirty={:?}",
            self.id(),
            self.retained_tree.generation(),
            retained_dirty
        );
        tracing::trace!(
            "component '{}' invalidation={:?} retained_path={}",
            self.id(),
            dirty_types,
            use_retained_style_path
        );
        tracing::trace!(
            "retained render fingerprints '{}' generation={} dirty={:?}",
            self.id(),
            retained_tree_generation,
            render_object_dirty
        );

        let paint_started = std::time::Instant::now();
        let full_selection;
        let full_damage;
        let (record_selection, record_damage) = if complete_scene && has_parent_damage {
            full_selection = self
                .retained_display_list
                .select_paint_commands(Some(surface_damage), DisplayListRepaintPolicy::FullSurface);
            full_damage = EffectiveDamage {
                rects: vec![surface_damage],
                rect: Some(surface_damage),
                full_surface: true,
                policy: DisplayListRepaintPolicy::FullSurface,
            };
            (&full_selection, &full_damage)
        } else {
            (&selected_paint, &effective_damage)
        };
        let paint_metrics = session
            .as_mut()
            .map(|session| {
                let metrics = self.paint_pixel_regions(
                    theme,
                    session,
                    scale,
                    record_selection,
                    record_damage,
                    paint_bounding_rect,
                    tooltip.as_ref(),
                    current_tooltip_damage,
                );
                if record_damage.full_surface && self.key_hints_visible() {
                    self.paint_key_hints(session, scale, &tree, (0.0, 0.0));
                }
                metrics
            })
            .unwrap_or_default();
        self.key_hints.repaint = false;
        self.advance_interaction_frame(mesh_core_interaction::InteractionFramePhase::PaintReady);
        self.retained_display_list.mark_painted();
        if effective_damage.full_surface {
            self.buffer_overlaid = false;
            self.last_present_damage_rects.clear();
            self.last_present_damage_rects.push(surface_damage);
        } else if let Some(present) = present_override {
            for rect in present {
                push_damage_rect(&mut self.last_present_damage_rects, rect, surface_damage);
            }
        } else if !effective_damage.rects.is_empty() {
            for &rect in &effective_damage.rects {
                push_damage_rect(&mut self.last_present_damage_rects, rect, surface_damage);
            }
        }
        // When effective_damage.rects is empty, leave last_present_damage_rects unchanged
        // (accumulates across immediate-rerender passes, matching old merge_optional_damage behaviour)
        self.last_visual_commands = Some(current_visual_commands);
        let traversal_micros = paint_metrics
            .traversal_micros
            .saturating_sub(paint_metrics.text.shaping_micros)
            .saturating_sub(paint_metrics.icon_image_raster_micros);
        self.record_profiling_stage_with_elapsed(
            mesh_core_debug::ProfilingStage::PaintTraversal,
            std::time::Duration::from_micros(traversal_micros),
            Some("rebuild"),
        );
        self.record_profiling_stage_with_elapsed(
            mesh_core_debug::ProfilingStage::TextShaping,
            std::time::Duration::from_micros(paint_metrics.text.shaping_micros),
            Some("rebuild"),
        );
        self.record_profiling_stage_with_elapsed(
            mesh_core_debug::ProfilingStage::IconImageRaster,
            std::time::Duration::from_micros(paint_metrics.icon_image_raster_micros),
            Some("rebuild"),
        );
        for class in mesh_core_render::PaintCommandClass::ALL {
            let metrics = paint_metrics.command_attribution.get(class);
            if metrics.command_count == 0 {
                continue;
            }
            self.record_profiling_stage_with_elapsed(
                mesh_core_debug::ProfilingStage::PaintTraversal,
                std::time::Duration::from_micros(metrics.elapsed_micros),
                Some(&format!("attribution:paint_command:{}", class.label())),
            );
        }
        if let Some(snapshot) = self.invalidation_snapshot.as_mut() {
            snapshot.text = text_cache_snapshot(paint_metrics.text);
            snapshot.paint.raster_cache_hits = paint_metrics.raster_cache_hits;
            snapshot.paint.raster_cache_misses = paint_metrics.raster_cache_misses;
            snapshot.paint.raster_cache_bypasses = paint_metrics.raster_cache_bypasses;
            snapshot.paint.raster_cache_opaque_hits = paint_metrics.raster_cache_opaque_hits;
            snapshot.paint.raster_cache_translucent_hits =
                paint_metrics.raster_cache_translucent_hits;
            snapshot.paint.backdrop_cache_hits = paint_metrics.backdrop_cache.hits;
            snapshot.paint.backdrop_cache_misses = paint_metrics.backdrop_cache.misses;
            snapshot.paint.backdrop_cache_evictions = paint_metrics.backdrop_cache.evictions;
            snapshot.paint.backdrop_cache_bytes = paint_metrics.backdrop_cache.bytes as u64;
            snapshot.paint.glyph_cache_hits = paint_metrics.glyph_cache_hits;
            snapshot.paint.glyph_cache_misses = paint_metrics.glyph_cache_misses;
            snapshot.paint.glyph_cache_entries = paint_metrics.glyph_cache_entries;
            snapshot.paint.glyph_cache_capacity = paint_metrics.glyph_cache_capacity;
            snapshot.paint.font_bytes_cache_hits = paint_metrics.font_bytes_cache_hits;
            snapshot.paint.font_bytes_cache_misses = paint_metrics.font_bytes_cache_misses;
            snapshot.paint.font_bytes_cache_entries = paint_metrics.font_bytes_cache_entries;
            snapshot.paint.font_bytes_cache_capacity = paint_metrics.font_bytes_cache_capacity;
            snapshot.paint.skia_glyph_cache_hits = paint_metrics.skia_glyph_cache_hits;
            snapshot.paint.skia_glyph_cache_misses = paint_metrics.skia_glyph_cache_misses;
            snapshot.paint.skia_glyph_cache_entries = paint_metrics.skia_glyph_cache_entries;
            snapshot.paint.skia_glyph_cache_capacity = paint_metrics.skia_glyph_cache_capacity;
        }
        if self.profiling_enabled && has_parent_damage {
            mesh_core_debug::allocation::with_tracking_suspended(|| {
                self.profiling_records
                    .borrow_mut()
                    .push(ComponentProfilingRecord {
                        stage: mesh_core_debug::ProfilingStage::Paint,
                        duration: paint_started.elapsed(),
                        module_id: Some(self.compiled.manifest.package.id.clone()),
                        trigger_kind: Some("rebuild".to_string()),
                    });
            });
        }
        self.tooltip_damage_scratch = tooltip_damage_rects;
        self.dirty_node_visual_damage_scratch = dirty_node_visual_damage_rects;
        self.visual_damage_scratch = visual_damage_rects;
        self.effective_damage_scratch = std::mem::take(&mut effective_damage.rects);
        let mut child_dirty = self.retained_tree.render_dirty_node_ids().clone();
        child_dirty.extend(self.frame_dirty.iter().filter_map(|(id, class)| {
            class
                .contains(mesh_core_elements::ChangeClass::STRUCTURE)
                .then_some(id)
        }));
        // A finished layout animation ends its popup's envelope; the request
        // must be rebuilt then to shrink the popup's padding back.
        child_dirty.extend(
            geometry_painted_this_frame
                .iter()
                .copied()
                .chain(std::mem::take(&mut self.ended_layout_tracks))
                .filter(|id| self.layout_animator.envelope(*id).is_none()),
        );
        let structural = self.retained_tree.last_dirty();
        self.child_surface_cache.borrow_mut().update(
            &tree,
            self.last_frame_snapshot.as_ref(),
            &child_dirty,
            structure_rebuilt
                || structural.inserted > 0
                || structural.removed > 0
                || structural.children > 0,
            self.frame_revision,
            &|id| self.layout_animator.envelope(id),
        );
        let visit_surface_id = self.profiling_enabled.then(|| self.id().to_owned());
        if let Some(snapshot) = self.invalidation_snapshot.as_mut() {
            snapshot.node_visits = frame_work.snapshot();
            for (pass, visits) in &snapshot.node_visits {
                tracing::debug!(target: "mesh_profiling", surface = visit_surface_id.as_deref().unwrap_or(""),
                    pass = pass.as_str(), node_visits = visits, "frame node visits");
            }
        }
        if structure_rebuilt {
            fn live_instances<'a>(node: &'a WidgetNode, ids: &mut HashSet<&'a str>) {
                if let Some(instance) = node.memo_instance() {
                    ids.insert(instance);
                }
                for child in &node.children {
                    live_instances(child, ids);
                }
            }
            let mut ids = HashSet::new();
            live_instances(&tree, &mut ids);
            self.retire_unrendered_keyed_instances(&ids);
            self.component_prop_recipes
                .borrow_mut()
                .retain(|id, _| ids.contains(id.as_ref()));
            self.template_binding_index = template_patch::TemplateBindingIndex::build(
                &tree,
                &self.component_prop_recipes.borrow(),
            );
        }
        if let Some(action) = self.deferred_script_reveal.take() {
            let key = crate::component::interaction_state::resolve_ref_target_key(
                self.ref_node_keys.get_mut(),
                &action.target,
            )
            .cloned();
            if let Some(key) = key {
                self.reveal_script_element(&tree, &key, &action.options);
            }
        }
        let resize_requests = self.dispatch_post_layout_resize_events(&tree)?;
        self.pending_paint_requests.extend(resize_requests);
        if let Some(previous) = self.last_tree.replace(tree) {
            crate::deferred_drop::defer_drop(previous);
        }
        if self
            .deferred_script_focus
            .as_ref()
            .is_some_and(|deferred| !deferred.awaiting_frame)
        {
            let focus_requests =
                self.settle_deferred_script_focus(mesh_core_scripting::clock::now())?;
            self.pending_paint_requests.extend(focus_requests);
        } else if !self.pending_element_actions.is_empty() {
            let action_requests = self.apply_element_actions()?;
            self.pending_paint_requests.extend(action_requests);
        }
        self.frame_dirty.clear();
        self.advance_interaction_frame(
            mesh_core_interaction::InteractionFramePhase::SemanticsReady,
        );
        self.last_tooltip_damage = current_tooltip_damage;
        self.surface_pixels_invalid = false;
        self.clear_runtime_dirty_states();
        if paint_ran_effects || structure_rebuilt || bindings_patched {
            let requests = self.drain_effect_side_channels();
            let requests = self.record_frontend_host_effects(requests);
            self.pending_paint_requests.extend(requests);
        }
        self.publish_frontend_frame();
        if self.reactive_binding_pending.replace(false) {
            self.reactive_effects_pending = true;
            self.invalidate_script_state_narrow();
        }
        if self.surface_entering {
            // A promoted popup's second frame transitions from the entering
            // pose into place, restyling the marker away.
            self.surface_entering = false;
            self.invalidate_interaction_restyle();
        }
        if self.surface_exiting {
            self.exit_frame_painted = true;
        }

        Ok(())
    }
}

/// How long the opacity transitions of `style` can run, delays included.
fn opacity_transition_ms(style: &mesh_core_elements::ComputedStyle) -> u64 {
    style
        .transitions
        .iter()
        .filter(|transition| transition.properties.all || transition.properties.opacity)
        .filter(|transition| transition.duration_ms > 0)
        .map(|transition| u64::from(transition.duration_ms) + u64::from(transition.delay_ms))
        .max()
        .unwrap_or(0)
}

/// Extra paints allowed to settle windowed lists before presenting.
const MAX_SETTLE_PASSES: usize = 2;

impl FrontendSurfaceComponent {
    /// The node whose painted extent bounds each recorded layout move: the
    /// moving subtree or its parent, or the outermost scroll owner, whose
    /// descendants report content-space bounds.
    fn layout_motion_anchor_ids(&mut self) -> Vec<mesh_core_elements::NodeId> {
        std::mem::take(&mut self.layout_motion_anchors)
            .into_iter()
            .filter_map(|chain| {
                chain
                    .iter()
                    .copied()
                    .find(|id| self.retained_display_list.is_retained_scroll_owner(*id))
                    .or_else(|| chain.last().copied())
            })
            .collect()
    }

    /// What `anchors` painted in the retained display list, or `None` when
    /// one of them has no recorded extent and the surface must be repainted.
    fn layout_motion_damage(
        &self,
        anchors: &[mesh_core_elements::NodeId],
    ) -> Option<Vec<DamageRect>> {
        anchors
            .iter()
            .map(|id| self.retained_display_list.painted_subtree_bounds(*id))
            .collect()
    }

    fn dispatch_post_layout_resize_events(
        &mut self,
        tree: &WidgetNode,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        fn collect<'a>(
            node: &'a WidgetNode,
            offset_x: f32,
            offset_y: f32,
            seen: &mut HashMap<NodeId, (f32, f32, f32, f32)>,
            previous: &HashMap<NodeId, (f32, f32, f32, f32)>,
            changed: &mut Vec<(&'a WidgetNode, (f32, f32, f32, f32))>,
        ) {
            if node.event_handlers.contains_key("resize")
                || node.event_handler_calls.contains_key("resize")
            {
                let rect = (
                    offset_x + node.layout.x,
                    offset_y + node.layout.y,
                    node.layout.width,
                    node.layout.height,
                );
                seen.insert(node.id, rect);
                let is_changed = previous.get(&node.id).is_none_or(|&(px, py, pw, ph)| {
                    (px - rect.0).abs() > 0.01
                        || (py - rect.1).abs() > 0.01
                        || (pw - rect.2).abs() > 0.01
                        || (ph - rect.3).abs() > 0.01
                });
                if is_changed {
                    changed.push((node, rect));
                }
            }
            let scroll = node.resolved_scroll_metrics();
            let child_offset_x = offset_x - scroll.x;
            let child_offset_y = offset_y - scroll.y;
            for child in &node.children {
                collect(child, child_offset_x, child_offset_y, seen, previous, changed);
            }
        }

        let mut seen = HashMap::new();
        let mut changed = Vec::new();
        collect(tree, 0.0, 0.0, &mut seen, &self.last_resize_rects, &mut changed);
        self.last_resize_rects = seen;
        if changed.is_empty() {
            return Ok(Vec::new());
        }
        let mut requests = Vec::new();
        for (node, (x, y, width, height)) in changed {
            let event = serde_json::json!({
                "width": width,
                "height": height,
                "x": x,
                "y": y,
            });
            requests.extend(self.call_resolved_node_handler(node, "resize", &[event])?);
        }
        Ok(requests)
    }
}

use crate::service::{
    ServiceCapabilities, apply_service_update_with_name,
    apply_shared_service_update, script_events_to_requests_at,
    seed_service_context, service_capabilities, typed_effects_to_requests_at,
};
use mesh_core_surface_config::{SurfaceLayoutSettings, resolve_frontend_module_settings_with_props};
use mesh_core_frontend_shell_adapter::{
    ChildSurfaceDiagnostic, ChildSurfaceKind, ChildSurfaceRequest, ComponentContext,
    ComponentError, ComponentInput, ComponentProfilingRecord, CoreEvent, CoreRequest,
    FrontendEffectRevision, FrontendFrame, FrontendFrameEffects, FrontendFrameRevisions,
    FrontendInvalidation, FrontendPaintMetadata, FrontendServiceSnapshot, KeyModifiers,
    ModuleActionOutcome, PaintOverflow, ServiceEvent, ShellComponent, SurfaceExtent, TabFocusTarget,
};
use mesh_core_config::SettingsStore;
use mesh_core_interaction::{
    GestureKind, InteractionDelta, InteractionFrame, InteractionState, ScrollbarAxis,
    collect_focus_traversal, find_click_handler, find_event_handler, find_node_bounds_by_key,
    find_node_by_key, find_node_path_at, find_node_with_bounds_by_key, find_nodes_by_keys,
    find_scrollable_at_with_limits, find_scrollbar_at, is_editable_input_key, is_input_key,
    is_slider_key, measure_content_size, next_focus_target,
    node_can_receive_target as tree_target_is_eligible, node_is_source,
    pointer_press_hit, scroll_into_view_offsets, scroll_limits, source_element_tag,
};
mod animation;
mod catalog;
mod composition;
mod diagnostics;
mod disclosure;
mod error_placeholder;
pub use error_placeholder::error_placeholder_translations;
mod input;
mod interaction_state;
mod layout_animation;
mod light_dismiss;
mod memo;
mod open_motion;
mod primitives;
mod rendering;
mod runtime;
mod runtime_tree;
mod shell_component;
mod template_patch;
mod tooltip;
mod virtual_list;

/// A module's declared icon requirements, checked against the registry
/// captured when the check was taken. Missing icons are recorded on the
/// module instance's diagnostics.
pub struct DeclaredIconCheck {
    lookup: mesh_core_icon::ModuleIconLookup,
    required: Vec<String>,
    optional: Vec<String>,
    diagnostics: Diagnostics,
}

impl DeclaredIconCheck {
    pub fn run(self) {
        for semantic_name in &self.required {
            if let mesh_core_icon::IconResolution::Missing { tried, .. } =
                self.lookup.resolve_on_worker(semantic_name, 24)
            {
                self.diagnostics
                    .record_missing_icon(semantic_name.clone(), tried);
            }
        }
        for semantic_name in &self.optional {
            if let mesh_core_icon::IconResolution::Missing { tried, .. } =
                self.lookup.resolve_on_worker(semantic_name, 24)
            {
                self.diagnostics
                    .record_optional_missing_icon(semantic_name.clone(), tried);
            }
        }
    }
}

pub(crate) use catalog::{
    FrontendCatalog, FrontendCatalogHandle, SharedCompiledFrontendModule,
};
use disclosure::DisclosureRegistry;
use input::ComboboxRegistry;
#[cfg(test)]
pub(crate) use input::KeybindResolutionSource;
use input::{DeferredScriptFocus, FocusReveal, ResolvedSurfaceShortcut};
use mesh_core_animation::{AnimationInstanceId, MotionPolicy, transition::TransitionAnimator};
pub(crate) use mesh_core_interaction::ScrollOffsetState;
#[cfg(test)]
use runtime_tree::stable_runtime_node_id;
use runtime_tree::{
    MetricReader, NodeServiceFieldDependencies, RetainedWidgetTree, RuntimeAnnotationContext,
    RuntimeAnnotationInputs, annotate_runtime_and_overflow_tree, annotate_runtime_nodes,
    collect_element_metrics, input_accepts_char, runtime_node_id_for_key,
};

use mesh_core_capability::EffectiveCapabilities;
use mesh_core_component::template::{AttributeValue, TemplateNode};
use mesh_core_config::TooltipSettings;
use mesh_core_diagnostics::{DiagnosticSourceSpan, Diagnostics};
use mesh_core_elements::{
    FramePhaseStamps, FrameSnapshot, HandlerTarget, InteractionTarget, IntrinsicLayoutCache,
    LayoutEngine, NodeId, NodeState, PerSurfaceLayoutState, PopoverPlacement, StyleContext,
    StyleResolver, VariableStore, WidgetNode, WindowSurfaceState, element_snapshot_json,
};
use mesh_core_frontend::{CompiledFrontendModule, root_accessibility_role};
use mesh_core_locale::{LocaleEngine, LocaleSnapshot, OwnedModuleTranslator};
use mesh_core_scripting::{
    LocaleBoundState, OperationRegistry, PublishedEvent, ScriptContext, ScriptInterfaceImport,
    ScriptState, SurfaceVm,
};
use mesh_core_surface_policy::{SurfacePolicyGenerator, SurfacePolicySnapshot};
use mesh_core_theme::{Theme, default_theme};
use mesh_core_wayland::{Edge, KeyboardMode, ShellSurface, WindowStates};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) type SurfaceCssProps = mesh_core_elements::style::StyleVariables;

pub(super) fn find_node_by_id(node: &WidgetNode, node_id: NodeId) -> Option<&WidgetNode> {
    if node.id == node_id {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_node_by_id(child, node_id))
}

pub(super) fn node_can_receive_interaction(
    tree: &WidgetNode,
    node_key: &str,
    interaction: InteractionTarget,
) -> bool {
    find_node_by_key(tree, node_key)
        .is_some_and(|node| tree_target_is_eligible(tree, node.id, interaction))
}

pub(super) fn node_can_receive_activation(tree: &WidgetNode, node_key: &str) -> bool {
    node_can_receive_interaction(tree, node_key, InteractionTarget::Pointer)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StyleStateDependencies {
    mask: u32,
}

impl StyleStateDependencies {
    fn contains(self, state: mesh_core_elements::PseudoState) -> bool {
        self.mask & state.spec().bit != 0
    }

    fn contains_any<const N: usize>(self, states: [mesh_core_elements::PseudoState; N]) -> bool {
        states.into_iter().any(|state| self.contains(state))
    }
}

#[derive(Clone)]
struct CachedServicePayload {
    value: Arc<serde_json::Value>,
    fingerprint: u64,
    generation: u64,
    source_module: String,
}

#[cfg(test)]
fn update_cached_service_payload(
    cache: &mut HashMap<String, CachedServicePayload>,
    service_name: &str,
    payload: &serde_json::Value,
    fingerprint: u64,
) -> Option<Arc<serde_json::Value>> {
    update_cached_service_payload_with_generation(
        cache,
        service_name,
        &Arc::new(payload.clone()),
        fingerprint,
        "<cached>",
        0,
    )
}

fn update_cached_service_payload_with_generation(
    cache: &mut HashMap<String, CachedServicePayload>,
    service_name: &str,
    payload: &Arc<serde_json::Value>,
    fingerprint: u64,
    source_module: &str,
    generation: u64,
) -> Option<Arc<serde_json::Value>> {
    if let Some(cached) = cache.get_mut(service_name) {
        let previous = Arc::clone(&cached.value);
        if generation != 0 && cached.generation != 0 && generation < cached.generation {
            return Some(previous);
        }
        if cached.fingerprint != fingerprint {
            cached.value = Arc::clone(payload);
            cached.fingerprint = fingerprint;
        }
        if generation != 0 {
            cached.generation = generation;
            cached.source_module = source_module.to_owned();
        }
        return Some(previous);
    }

    cache.insert(
        service_name.to_owned(),
        CachedServicePayload {
            value: Arc::clone(payload),
            fingerprint,
            generation,
            source_module: source_module.to_owned(),
        },
    );
    None
}

fn cached_service_capabilities(
    cache: &mut HashMap<String, Arc<ServiceCapabilities>>,
    interface: &str,
) -> Arc<ServiceCapabilities> {
    if let Some(capabilities) = cache.get(interface) {
        return Arc::clone(capabilities);
    }

    let capabilities = service_capabilities(interface);
    cache.insert(interface.to_owned(), Arc::clone(&capabilities));
    capabilities
}

fn update_last_service_trace(
    summary: &mut Option<String>,
    service: &str,
    source_module: &str,
    debug_enabled: bool,
) {
    if !debug_enabled {
        summary.take();
        return;
    }

    let mut value = String::with_capacity(service.len() + source_module.len() + 1);
    value.push_str(service);
    value.push(':');
    value.push_str(source_module);
    *summary = Some(value);
}

#[derive(Default)]
struct InstanceKeyInterner {
    keys: HashSet<Arc<str>>,
    keyed: HashSet<Arc<str>>,
    scratch: String,
}

const MAX_RETAINED_CHILD_DISPLAY_LISTS: usize = 64;

#[derive(Debug)]
struct ChildDisplayListCacheEntry {
    display_list: RetainedDisplayList,
    last_used: u64,
    hinted: bool,
    hint_damage: bool,
}

/// Bounded popup-local display-list cache.
///
/// Cache misses are uncommon, so hits only update a timestamp while misses
/// scan the bounded set for the least-recently-used entry. This avoids the
/// previous flush-all cliff, where adding one popup at the cap discarded every
/// still-hot popup display list.
#[derive(Debug)]
struct ChildDisplayListCache {
    entries: HashMap<NodeId, ChildDisplayListCacheEntry>,
    clock: u64,
}

impl Default for ChildDisplayListCache {
    fn default() -> Self {
        Self {
            entries: HashMap::with_capacity(MAX_RETAINED_CHILD_DISPLAY_LISTS),
            clock: 0,
        }
    }
}

impl ChildDisplayListCache {
    fn clear(&mut self) {
        self.entries.clear();
        self.clock = 0;
    }

    fn get(&self, node_id: NodeId) -> Option<&RetainedDisplayList> {
        self.entries.get(&node_id).map(|entry| &entry.display_list)
    }

    fn get_or_insert(&mut self, node_id: NodeId) -> &mut ChildDisplayListCacheEntry {
        self.clock = self.clock.saturating_add(1);
        if self.clock == u64::MAX {
            for entry in self.entries.values_mut() {
                entry.last_used = 0;
            }
            self.clock = 1;
        }
        let last_used = self.clock;

        if self.entries.contains_key(&node_id) {
            let entry = self
                .entries
                .get_mut(&node_id)
                .expect("child display-list entry checked above");
            entry.last_used = last_used;
            return entry;
        }

        if self.entries.len() >= MAX_RETAINED_CHILD_DISPLAY_LISTS
            && let Some(evicted) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(node_id, _)| *node_id)
        {
            self.entries.remove(&evicted);
        }
        self.entries
            .entry(node_id)
            .or_insert_with(|| ChildDisplayListCacheEntry {
                display_list: RetainedDisplayList::default(),
                last_used,
                hinted: false,
                hint_damage: false,
            })
    }
}

impl InstanceKeyInterner {
    fn intern(&mut self, key: &str) -> Arc<str> {
        if let Some(key) = self.keys.get(key) {
            return Arc::clone(key);
        }
        let key: Arc<str> = Arc::from(key);
        self.keys.insert(Arc::clone(&key));
        key
    }

    #[cfg(test)]
    fn intern_embedded(&mut self, host: &str, kind: &str, identifier: &str) -> Arc<str> {
        self.intern_embedded_occurrence(host, kind, identifier, None, None, None)
    }

    fn intern_embedded_occurrence(
        &mut self,
        host: &str,
        kind: &str,
        identifier: &str,
        duplicate_ordinal: Option<usize>,
        loop_ordinal: Option<usize>,
        loop_identity: Option<&str>,
    ) -> Arc<str> {
        self.scratch.clear();
        self.scratch
            .reserve(host.len() + 1 + kind.len() + 1 + identifier.len() + 4);
        self.scratch.push_str(host);
        self.scratch.push('/');
        self.scratch.push_str(kind);
        self.scratch.push(':');
        self.scratch.push_str(identifier);
        if let Some(ordinal) = duplicate_ordinal {
            use std::fmt::Write;
            write!(&mut self.scratch, "#{ordinal}").expect("writing to a String cannot fail");
        }
        if let Some(ordinal) = loop_ordinal {
            use std::fmt::Write;
            write!(&mut self.scratch, "@{ordinal}").expect("writing to a String cannot fail");
        }
        if let Some(identity) = loop_identity {
            self.scratch.push_str("@key:");
            for ch in identity.chars() {
                match ch {
                    '%' => self.scratch.push_str("%25"),
                    '/' => self.scratch.push_str("%2F"),
                    _ => self.scratch.push(ch),
                }
            }
        }
        if let Some(key) = self.keys.get(self.scratch.as_str()) {
            return Arc::clone(key);
        }
        let key: Arc<str> = Arc::from(self.scratch.as_str());
        self.keys.insert(Arc::clone(&key));
        if loop_identity.is_some() || self.keyed.contains(host) {
            self.keyed.insert(Arc::clone(&key));
        }
        key
    }

    fn intern_slot(&mut self, host: &str, slot: &str, contribution: &str) -> Arc<str> {
        self.scratch.clear();
        self.scratch
            .reserve(host.len() + "/slot:".len() + slot.len() + 1 + contribution.len());
        self.scratch.push_str(host);
        self.scratch.push_str("/slot:");
        self.scratch.push_str(slot);
        self.scratch.push('/');
        self.scratch.push_str(contribution);
        if let Some(key) = self.keys.get(self.scratch.as_str()) {
            return Arc::clone(key);
        }
        let key: Arc<str> = Arc::from(self.scratch.as_str());
        self.keys.insert(Arc::clone(&key));
        if self.keyed.contains(host) {
            self.keyed.insert(Arc::clone(&key));
        }
        key
    }
}

use mesh_core_render::{
    DamageRect, DisplayListMetrics, DisplayListRepaintPolicy, DisplayPaintCommand,
    PixelCanvasSession, RetainedDisplayList, SharedTextMeasurer, SurfaceCanvas, TextCacheMetrics,
};

#[cfg(any(test, feature = "test-support"))]
use mesh_core_render::PixelBuffer;

const TOOLTIP_OVERLAY_WIDTH: u32 = 352;
const TOOLTIP_OVERLAY_HEIGHT: u32 = 200;

/// Extra logical pixels a parent layer surface reserves beyond its content so
/// tooltips can paint outside the content box (e.g. below a bar).
///
/// The reserve is a presentation-boundary concern only: the compositor
/// configure and the paint buffer are inflated by it (`render_components`),
/// while every component-facing size — `surface_size_changed`,
/// `observe_surface_size`, `content_input_size`, popup sizing — stays the
/// plain content size. Feeding an inflated size back into the component
/// invalidates its measurement cache and ping-pongs with paint's own content
/// observation, forcing a full rebuild every frame. Pointer input is confined
/// back to the content rect at present time, so the reserve never takes
/// clicks or focus from windows beneath it.
pub fn tooltip_overlay_extra_for_content(width: u32, height: u32) -> (u32, u32) {
    let extra_w = if width > 0 && width < TOOLTIP_OVERLAY_WIDTH {
        TOOLTIP_OVERLAY_WIDTH.saturating_sub(width)
    } else {
        0
    };
    let extra_h = if height > 0 {
        TOOLTIP_OVERLAY_HEIGHT
    } else {
        0
    };
    (extra_w, extra_h)
}

pub(super) struct PaintedBounds<'a>(&'a RetainedDisplayList);

impl mesh_core_interaction::PaintedExtents for PaintedBounds<'_> {
    fn subtree_bounds(&self, id: NodeId) -> Option<mesh_core_interaction::ContentBounds> {
        let bounds = self.0.painted_subtree_bounds(id)?;
        Some((
            bounds.x as f32,
            bounds.y as f32,
            bounds.x as f32 + bounds.width as f32,
            bounds.y as f32 + bounds.height as f32,
        ))
    }

    fn is_retained_scroll_owner(&self, id: NodeId) -> bool {
        self.0.is_retained_scroll_owner(id)
    }
}

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(super) struct ComponentDirtyFlags: u16 {
        const SCRIPT = 1 << 0;
        const STATE = 1 << 1;
        const STYLE = 1 << 2;
        const LAYOUT = 1 << 3;
        const PAINT = 1 << 4;
        const TEXT = 1 << 5;
        const ACCESSIBILITY = 1 << 6;
        const METRICS = 1 << 7;
        const SURFACE_CONFIG = 1 << 8;
        /// Script change eligible for retained diffing and damage tracking.
        /// The template is still evaluated so structural changes remain safe,
        /// but the authoritative retained diff avoids forcing a full-surface
        /// repaint for ordinary bound-value changes.
        const SCRIPT_NARROW = 1 << 9;
        /// The style container (surface) size changed. Resolved before the
        /// frame: it becomes STYLE only when a container query's outcome
        /// changed, so a resize that crosses no breakpoint only relayouts.
        const CONTAINER = 1 << 10;
    }
}

/// A running smooth-scroll animation from `start` to `target` over `duration`,
/// eased with `EaseOut`. Created when a script requests a scroll with
/// `{ smooth = true }`; advanced each frame by `advance_scroll_animations`.
#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollAnimation {
    pub(super) start: ScrollOffsetState,
    pub(super) target: ScrollOffsetState,
    pub(super) start_time: std::time::Instant,
    pub(super) duration: std::time::Duration,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollbarDragState {
    pub(super) node_id: NodeId,
    pub(super) axis: ScrollbarAxis,
    pub(super) axis_direction: (f32, f32),
    pub(super) grab_offset: f32,
    pub(super) track_start: f32,
    pub(super) track_extent: f32,
    pub(super) thumb_extent: f32,
    pub(super) max_scroll: f32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollInertia {
    pub(super) velocity: ScrollOffsetState,
    /// Unsnapped momentum position; the published offset is snapped to
    /// device pixels so momentum frames can shift retained pixels.
    pub(super) position: ScrollOffsetState,
    pub(super) samples: u8,
    pub(super) travel: f32,
    pub(super) last_input: Instant,
    pub(super) last_tick: Instant,
    pub(super) max_x: f32,
    pub(super) max_y: f32,
}

impl ComponentDirtyFlags {
    pub(super) const TREE_REBUILD: Self = Self::SCRIPT
        .union(Self::STATE)
        .union(Self::STYLE)
        .union(Self::LAYOUT)
        .union(Self::PAINT)
        .union(Self::TEXT)
        .union(Self::ACCESSIBILITY)
        .union(Self::METRICS);

    pub(super) const STYLE_RELAYOUT: Self = Self::STYLE
        .union(Self::LAYOUT)
        .union(Self::PAINT)
        .union(Self::ACCESSIBILITY)
        .union(Self::METRICS);

    pub(super) const TEXT_RELAYOUT: Self = Self::STATE
        .union(Self::TEXT)
        .union(Self::STYLE)
        .union(Self::LAYOUT)
        .union(Self::PAINT)
        .union(Self::ACCESSIBILITY)
        .union(Self::METRICS);

    /// Invalidations a frame serves with the retained computed styles as
    /// they are: repaint, measurement and surface configuration.
    pub(super) const STYLES_KEPT: Self = Self::PAINT
        .union(Self::METRICS)
        .union(Self::SURFACE_CONFIG);

    pub(super) const VISUAL_REPAINT: Self = Self::STYLE
        .union(Self::PAINT)
        .union(Self::ACCESSIBILITY)
        .union(Self::METRICS);

    pub(super) const INTERACTION_RESTYLE: Self = Self::STATE
        .union(Self::STYLE)
        .union(Self::LAYOUT)
        .union(Self::PAINT)
        .union(Self::ACCESSIBILITY)
        .union(Self::METRICS);

    pub(super) fn requires_tree_rebuild(self) -> bool {
        self.intersects(Self::SCRIPT | Self::TEXT)
    }

    pub(super) fn to_debug_counts(self) -> mesh_core_debug::ComponentInvalidationCounts {
        mesh_core_debug::ComponentInvalidationCounts {
            script: self.contains(Self::SCRIPT) as u64,
            state: self.contains(Self::STATE) as u64,
            style: self.contains(Self::STYLE) as u64,
            layout: self.contains(Self::LAYOUT) as u64,
            paint: self.contains(Self::PAINT) as u64,
            text: self.contains(Self::TEXT) as u64,
            accessibility: self.contains(Self::ACCESSIBILITY) as u64,
            metrics: self.contains(Self::METRICS) as u64,
            surface_config: self.contains(Self::SURFACE_CONFIG) as u64,
            script_narrow: self.contains(Self::SCRIPT_NARROW) as u64,
        }
    }
}

const MAX_DAMAGE_RECTS: usize = 4;

#[derive(Debug, Clone)]
struct EffectiveDamage {
    rect: Option<DamageRect>,
    rects: Vec<DamageRect>,
    full_surface: bool,
    policy: DisplayListRepaintPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeStyleDiagnosticFingerprint {
    rules_generation: u64,
    retained_tree_generation: u64,
    props: u64,
    container_width: u32,
    container_height: u32,
}

impl EffectiveDamage {
    fn none() -> Self {
        Self {
            rect: None,
            rects: Vec::new(),
            full_surface: false,
            policy: DisplayListRepaintPolicy::MinimalDamage,
        }
    }

    fn damage_area(&self, surface_area: u64) -> u64 {
        if self.full_surface {
            surface_area
        } else {
            self.rects.iter().map(|rect| rect.area()).sum()
        }
    }

    fn damage_rect_count(&self) -> u64 {
        if self.full_surface {
            u64::from(self.rect.is_some())
        } else {
            self.rects.len() as u64
        }
    }
}

fn retained_paint_snapshot(
    metrics: DisplayListMetrics,
    effective_damage: &EffectiveDamage,
) -> mesh_core_debug::RetainedPaintSnapshot {
    let damage_area = effective_damage.damage_area(metrics.surface_area);
    mesh_core_debug::RetainedPaintSnapshot {
        retained_generation: metrics.retained_generation,
        entries_total: metrics.entries_total,
        entries_reused: metrics.entries_reused,
        entries_rebuilt: metrics.entries_rebuilt,
        entries_removed: metrics.entries_removed,
        subtree_segments_reused: metrics.subtree_segments_reused,
        subtree_segments_rebuilt: metrics.subtree_segments_rebuilt,
        subtree_commands_rebuilt: metrics.subtree_commands_rebuilt,
        changed_layout_count: metrics.changed_layout_count,
        changed_paint_count: metrics.changed_paint_count,
        effect_overflow_count: metrics.effect_overflow_count,
        fallback_promotion_count: metrics.fallback_promotion_count,
        full_fallback_count: metrics.full_fallback_count,
        broad_dirty_fallback_count: metrics.broad_dirty_fallback_count,
        damage_rect_count: effective_damage.damage_rect_count(),
        damage_area,
        surface_area: metrics.surface_area,
        full_surface_damage: effective_damage.full_surface,
        partial_present_supported: metrics.partial_present_supported,
        skipped_paint_pixels: if metrics.partial_present_supported {
            metrics.surface_area.saturating_sub(damage_area)
        } else {
            0
        },
        omitted_subtrees: metrics.omitted_subtrees,
        omitted_nodes: metrics.omitted_nodes,
        omitted_commands: metrics.omitted_commands,
        preclipped_descendants: metrics.preclipped_descendants,
        repaint_policy: repaint_policy_snapshot(metrics.repaint_policy),
        filtered_span_count: metrics.filtered_span_count,
        filtered_command_count: metrics.filtered_command_count,
        filtered_commands_skipped: metrics.filtered_commands_skipped,
        filtered_fallback_count: metrics.filtered_fallback_count,
        batch_count: metrics.batch_count,
        batched_primitives: metrics.batched_primitives,
        barrier_count: metrics.barrier_count,
        barriers: mesh_core_debug::DisplayBatchBarrierSnapshot {
            text: metrics.barriers.text,
            icon: metrics.barriers.icon,
            opacity: metrics.barriers.opacity,
            clip: metrics.barriers.clip,
            translucency: metrics.barriers.translucency,
            material_change: metrics.barriers.material_change,
        },
        ..Default::default()
    }
}

fn repaint_policy_snapshot(
    policy: DisplayListRepaintPolicy,
) -> mesh_core_debug::RepaintPolicySnapshot {
    match policy {
        DisplayListRepaintPolicy::MinimalDamage => {
            mesh_core_debug::RepaintPolicySnapshot::MinimalDamage
        }
        DisplayListRepaintPolicy::BoundingRect => {
            mesh_core_debug::RepaintPolicySnapshot::BoundingRect
        }
        DisplayListRepaintPolicy::FullSurface => {
            mesh_core_debug::RepaintPolicySnapshot::FullSurface
        }
    }
}

fn text_cache_snapshot(metrics: TextCacheMetrics) -> mesh_core_debug::TextCacheSnapshot {
    mesh_core_debug::TextCacheSnapshot {
        layout_hits: metrics.layout_hits,
        layout_misses: metrics.layout_misses,
        layout_invalidations: metrics.layout_invalidations,
        shaped_entries: metrics.shaped_entries,
        glyph_cache_active: metrics.glyph_cache_active,
        shaping_micros: metrics.shaping_micros,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct TextSelectionPoint {
    pub(super) node_key: String,
    pub(super) x: f32,
    pub(super) y: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct TextSelectionState {
    pub(super) anchor: TextSelectionPoint,
    pub(super) focus: TextSelectionPoint,
    pub(super) dragging: bool,
}

/// Transient IME composition for an input. The committed value remains in
/// `input_values`; this state is only projected into the rendered input value
/// until the compositor sends the next text-input transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TextPreeditState {
    pub(super) text: String,
    pub(super) cursor_begin: i32,
    pub(super) cursor_end: i32,
    pub(super) insert_at: usize,
}

#[derive(Debug)]
pub(super) struct GestureTargetCapture {
    pub(super) node_key: String,
    pub(super) fingers: u32,
    pub(super) started_at: Instant,
    pub(super) pointer: (f32, f32),
}

#[derive(Debug)]
pub(super) enum GestureCapture {
    Swipe {
        target: GestureTargetCapture,
        dx: f32,
        dy: f32,
    },
    Pinch {
        target: GestureTargetCapture,
        dx: f32,
        dy: f32,
        scale: f32,
        rotation: f32,
    },
    Hold {
        target: GestureTargetCapture,
    },
}

#[derive(Debug)]
pub(super) struct TouchGestureCapture {
    pub(super) node_key: String,
    pub(super) started_at: Instant,
    pub(super) origin: (f32, f32),
    pub(super) point: (f32, f32),
    pub(super) eligible: bool,
    pub(super) long_press_enabled: bool,
    pub(super) long_press_fired: bool,
}

#[derive(Debug)]
pub(super) struct TapRecord {
    pub(super) node_key: String,
    pub(super) at: Instant,
    pub(super) point: (f32, f32),
}

/// Where focus goes once an opened embedded popover can take it.
#[derive(Debug, Clone)]
pub(crate) struct PendingPopoverFocus {
    /// Whether the focus shows its ring: only when the keyboard opened it.
    visible: bool,
    /// The popover that opened, when known. Without it focus enters the
    /// innermost open popover, which is the one just opened inside another.
    popover_key: Option<String>,
}


pub struct FrontendSurfaceComponent {
    /// Runtime instance identity. Defaults to the module's declared surface id
    /// and is replaced by a profile root key for composed instances.
    surface_id: String,
    /// Shared immutable frontend source. Multiple profile roots of the same
    /// module must not duplicate the compiled template, scripts, or styles.
    pub(super) compiled: SharedCompiledFrontendModule,
    pub(super) module_dir: PathBuf,
    /// `module.json`'s modification time and parsed identity (the value the
    /// module graph compares) when this component was created. A source
    /// reload that finds the identity changed leaves the recompile to the
    /// graph reload, which mounts a replacement with the new manifest.
    mounted_manifest: (Option<std::time::SystemTime>, Option<serde_json::Value>),
    /// The one settings store, shared with the shell and every sibling
    /// component. Swapped wholesale when the file changes.
    settings: Arc<SettingsStore>,
    /// This component's namespace in the store — the module id today, an
    /// instance key (`@scope/name#instance`) once profiles land.
    settings_namespace: String,
    /// This component's resolved overrides: `settings.namespace(&namespace)`.
    /// Cached because it is handed to Luau on every runtime creation.
    settings_json: serde_json::Value,
    child_settings_cache: RefCell<HashMap<String, HashMap<PathBuf, serde_json::Value>>>,
    /// Reduced-motion preference captured as an immutable decision for the
    /// current animation/scroll scheduling pass.
    motion_policy: MotionPolicy,
    /// What the last resolution of this namespace rejected. Kept so a live
    /// reload can report only what is new: the file is re-validated on every
    /// save, and a user fixing one of five mistakes should hear about four.
    settings_diagnostics: Vec<mesh_core_config::SettingsDiagnostic>,
    pub(super) surface_layout: SurfaceLayoutSettings,
    /// The root asked for the whole output (`height: 100%` on a top/bottom
    /// surface), so the layer request spans both axes.
    pub(super) surface_fills_output: bool,
    /// The root spans its anchored top/bottom edge (`width: auto` or `100%`);
    /// otherwise the layer request carries the measured width and the
    /// compositor centres it.
    pub(super) surface_spans_width: bool,
    /// The root spans its docked left/right edge (`height: auto` or `100%`):
    /// the layer request spans vertically and layout takes the configured
    /// height rather than the content measurement.
    pub(super) surface_spans_height: bool,
    /// The normalized settings policy and its accepted monotonic generation.
    surface_policy: SurfacePolicySnapshot,
    surface_policy_generation: SurfacePolicyGenerator,
    /// Authorized settings role changes wait here until the shell's
    /// transactional transition supervisor replaces the compositor surface.
    pending_surface_role_change: Option<mesh_core_wayland::SurfaceRole>,
    /// Runtime override for `surface_layout.keyboard_mode`. Used during
    /// cross-surface Tab transfer to force `Exclusive` on the popover
    /// (compositors don't reliably switch `OnDemand` mid-flight). `None`
    /// means use the configured value from the manifest. Cleared when the
    /// surface hides.
    pub(super) keyboard_mode_override: Option<KeyboardMode>,
    /// Connector of the output this surface is placed on, published to
    /// scripts as `surface.output`.
    pub(super) placed_output: Option<String>,
    /// Safe-area insets reserved by visible exclusive-zone surfaces on this
    /// surface's placed output, published to scripts as `surface.safe_area`.
    pub(super) safe_area: mesh_core_surface_policy::SafeAreaInsets,
    /// Usable logical extent of this surface's placed output after subtracting
    /// `safe_area`, published to scripts as `surface.work_area` when known.
    pub(super) work_area: Option<(u32, u32)>,
    /// True while this surface is promoted to an `xdg_popup`. Popups are placed
    /// by their `xdg_positioner` (see `configure_popup`), so `render_layout`
    /// must not poke anchor/margin/size onto the underlying surface — doing so
    /// is harmless (the layer-surface `configure()` is skipped for popups) but
    /// noisy. Set/cleared alongside the wrapper's `popup_config`.
    pub(super) popup_promoted: bool,
    pub(super) frontend_catalog: Arc<FrontendCatalog>,
    /// The graph that validated `frontend_catalog`. Runtimes created for this
    /// surface resolve Luau libraries through it rather than the shared
    /// handle, so a surface retiring with a profile keeps its own libraries
    /// after the incoming profile's catalog is published.
    frontend_validation_graph: Option<Arc<mesh_core_module::package::InstalledModuleGraph>>,
    frontend_catalog_handle: FrontendCatalogHandle,
    frontend_catalog_version: u64,
    /// Activation-resolved grants keyed by owning module id. Embedded
    /// components use their own entry rather than inheriting the host's
    /// capabilities.
    effective_capabilities: Arc<HashMap<String, EffectiveCapabilities>>,
    has_drag_source: bool,
    #[cfg(any(test, feature = "test-support"))]
    /// Direct component fixtures opt into this compatibility adapter because
    /// they do not run through shell graph resolution. Production instances
    /// always receive the activation-resolved map explicitly.
    test_capability_fallback: bool,
    #[cfg(any(test, feature = "test-support"))]
    test_storage_root: Option<tempfile::TempDir>,
    pub(super) visible: bool,
    /// Stays true until the compositor has processed a hide.
    presentation_visible: bool,
    presentation_id: u64,
    surface_exiting: bool,
    /// The surface leaves because the shell switched profile.
    profile_exiting: bool,
    /// A paint has applied the exiting styles, so `transitions` and keyframe
    /// state describe the exit that is actually running.
    exit_frame_painted: bool,
    surface_entering: bool,
    /// The next style pass starts no transitions from the retained tree: a
    /// re-shown top-level surface snaps to its resting styles rather than
    /// animating from the pose it was hidden in.
    snap_transitions_once: bool,
    /// `_mesh_key`s of in-tree child popovers currently playing their exit
    /// transition. `finalize_tree` appends `mesh-surface-exiting` scoped to
    /// just these subtrees (not the whole tree, unlike `surface_exiting`) so
    /// each popover's own CSS exit animation resolves and advances through
    /// the normal transition engine while the shell keeps its child surface
    /// mapped. Set by the shell via `set_closing_child_keys`.
    closing_child_keys: HashSet<String>,
    /// Retained node keys whose embedded widget is currently realized as an
    /// independent `xdg_toplevel` child surface. The node stays in this
    /// component's tree so its shared surface VM and state remain live.
    promoted_window_keys: HashSet<String>,
    /// `_mesh_key`s of newly opened child popovers receiving a controlled
    /// first paint in their collapsed entrance state.
    entering_child_keys: HashSet<String>,
    /// Where the shell last reported each child popover's popup, by
    /// `_mesh_key`. `finalize_tree` writes it to the popover's node; `None`
    /// clears the node of a popup that is gone and is then dropped.
    popup_placements: HashMap<String, Option<mesh_core_elements::PlacedPopup>>,
    open_motions: open_motion::OpenMotions,
    dirty: bool,
    /// Set when only appearance changed (e.g. hover) without script-state
    /// changes. Triggers a paint via `wants_render`, but lets `paint` skip the
    /// expensive Luau-driven `build_tree_with_state` and reuse the previously
    /// built widget tree, only re-annotating hover/focus state and re-running
    /// restyle + layout. Cleared on render alongside `dirty`.
    style_only_dirty: bool,
    dirty_types: ComponentDirtyFlags,
    last_dirty_types: ComponentDirtyFlags,
    last_service_update: Option<String>,
    cached_service_capabilities: HashMap<String, Arc<ServiceCapabilities>>,
    cached_service_payloads: HashMap<String, CachedServicePayload>,
    /// Service names declared by this surface's manifest (and the manifests of
    /// the component modules it embeds). Payloads for these are cached even
    /// while no live runtime reads them, so lazily created child runtimes are
    /// seeded with real state instead of an empty service proxy.
    declared_service_names: HashSet<String>,
    observation_token_cache: Cell<Option<(u64, u64)>>,
    /// Readable key cache used only at event/ref navigation boundaries.
    focused_key: Option<String>,
    focus_visible_key: Option<String>,
    /// Authoritative focus identities for runtime annotation and restyling.
    focused_id: Option<NodeId>,
    focus_visible_id: Option<NodeId>,
    /// Canonical staged ownership for focus, pointer capture, press origin,
    /// gestures, scrolling, and their typed invalidation output. The legacy
    /// key/id fields beside it are lookup caches for script and render paths.
    pub(super) interaction_state: InteractionState,
    /// Renderer-neutral phase contract shared by input, state, style,
    /// layout, animation, paint, and semantic publication.
    pub(super) interaction_frame: InteractionFrame,
    /// Monotonic revision of service observations delivered to this surface.
    /// Payloads themselves remain in capability-filtered runtime state.
    service_revision: Cell<u64>,
    pointer_down_id: Option<NodeId>,
    pointer_down_bounds: Option<(f32, f32, f32, f32)>,
    pointer_down_target: Option<input::PressedTargetSnapshot>,
    active_slider_id: Option<NodeId>,
    /// A press on a slider jumped its value; the next layout change glides
    /// to it instead of following the pointer. A drag that moves the value
    /// clears it.
    slider_press_glides: bool,
    /// No seat has had input for the compositor's idle timeout.
    session_idle: bool,
    /// An endless keyframe animation is held paused because the session is
    /// idle, so the surface restyles when input resumes.
    idle_paused_animation: bool,
    /// When input last reached this surface or one of its child surfaces.
    last_user_input: Option<Instant>,
    gesture_capture: Option<GestureCapture>,
    touch_targets: HashMap<i32, String>,
    active_touches: HashMap<i32, (f32, f32)>,
    touch_gestures: HashMap<i32, TouchGestureCapture>,
    last_tap: Option<TapRecord>,
    keyboard_button_press_activations: HashSet<(NodeId, String)>,
    /// When a surface with keyboard interactivity transitions visible→true,
    /// this flag tells the next paint to seed focus on the first tabbable
    /// element. Lets a popover work with keyboard immediately after opening
    /// without the user needing to click inside it first.
    pending_auto_focus: bool,
    /// The control that auto focus seeded without a ring, until focus moves or
    /// shows. The first Tab reveals it rather than leaving it unseen, so the
    /// surface's leading control is a stop of its own.
    unshown_auto_focus: Option<String>,
    deferred_script_focus: Option<DeferredScriptFocus>,
    deferred_script_reveal: Option<Box<mesh_core_scripting::ElementAction>>,
    focus_reveal_after_frame: Option<FocusReveal>,
    /// Set while a key press is being dispatched, including the element
    /// actions its handlers queued.
    dispatching_key_press: bool,
    /// An embedded `<popover>` opened by a press or a key, or revealed by an
    /// `aria-haspopup` button. On the following paint, focus moves to its
    /// initial target.
    pending_embedded_popover_focus: Option<PendingPopoverFocus>,
    /// Trigger key to restore after Escape closes an embedded popover.
    embedded_popover_return_focus: Option<String>,
    /// Set by Escape and consumed after the close state reaches the next tree.
    /// Holds whether the restored focus shows its ring: the ring the popover's
    /// focus had before the Escape, so a pointer-opened popover returns
    /// without one and a keyboard-driven one keeps it.
    pending_embedded_popover_focus_restore: Option<bool>,
    /// Triggers and hover/deadline state of this surface's `<popover>`s.
    disclosures: DisclosureRegistry,
    comboboxes: ComboboxRegistry,
    /// The active option of the focused combobox field: it shows focus
    /// without holding it.
    combobox_active_id: Option<NodeId>,
    combobox_active_key: Option<String>,
    previous_combobox_active_id: Option<NodeId>,
    light_dismissals: light_dismiss::LightDismissals,
    primitives: primitives::PrimitiveState,
    /// Set when focus is transferred INTO this surface from another via Tab.
    /// `(surface_id, key)` of the trigger element to return to when Tab/
    /// Shift+Tab leaves this surface's chain. None for top-level surfaces
    /// (panels, navbar) that own the start of a focus chain.
    pub(super) return_focus: Option<(String, String)>,
    /// Set when this surface should be hidden after Tab/Shift+Tab leaves
    /// its chain. True for popovers transferred-into; false for stable
    /// surfaces. Reset whenever `return_focus` is reset.
    pub(super) close_on_focus_leave: bool,
    /// `trigger_key → popover_surface_id` for popovers activated *from*
    /// this surface. Populated by the shell when `mesh.popover.activate`
    /// runs. Tab forward on a trigger key transfers focus into the
    /// matching popover when activation did not already focus it; the
    /// entry is dropped when the popover hides.
    pub(super) triggered_popovers: HashMap<String, String>,
    selection: Option<TextSelectionState>,
    /// Element actions a handler queued while input dispatch held the
    /// retained tree; applied once the dispatch returns it.
    pending_element_actions: Vec<mesh_core_scripting::ElementAction>,
    input_values: HashMap<NodeId, String>,
    input_authored_values: HashMap<NodeId, String>,
    input_preedits: HashMap<NodeId, TextPreeditState>,
    /// UTF-8 byte cursor positions for editable inputs. A missing entry is
    /// initialized to the value's end, preserving the historic append-only
    /// behavior until an editor operation moves the cursor.
    input_cursors: HashMap<NodeId, usize>,
    slider_snap_nodes: HashSet<NodeId>,
    slider_values: HashMap<NodeId, f32>,
    slider_script_values: HashMap<NodeId, f32>,
    checked_values: HashMap<NodeId, bool>,
    /// Triggers whose disclosure popover is open: `:expanded` without a
    /// script-maintained `aria-expanded`. Owned by the disclosure controller.
    expanded_triggers: HashSet<NodeId>,
    reactive_effects_pending: bool,
    /// Whether effects settled since the last painted frame wrote script state
    /// that a template expression reads. An effect is only observable through
    /// that state, so effects that ran without touching any template input
    /// leave the retained and selective build paths valid. Effects may settle
    /// at service delivery as well as at paint, so `paint` clears this once
    /// the frame's tree is built.
    effects_changed_templates: bool,
    /// Whether the pending `SCRIPT_NARROW` needs a template pass even if no
    /// effect writes template state. Only a service update whose changed
    /// fields no evaluated template expression reads leaves this unset; its
    /// only remaining route to the tree is an effect write.
    script_narrow_requires_template: bool,
    pub(super) scroll_offsets: HashMap<NodeId, ScrollOffsetState>,
    /// In-flight smooth-scroll animations keyed by scroll-container node ID.
    /// Ticked at the top of `finalize_tree`; each writes an eased offset into
    /// `scroll_offsets` until it settles, then is dropped. Started by
    /// `refs.x:scroll_to(.., { smooth = true })` / `:scroll_into_view({ smooth })`.
    pub(super) scroll_animations: HashMap<NodeId, ScrollAnimation>,
    /// Pixel-precise touchpad motion that continues briefly after a finger
    /// lift, decaying until it settles or reaches a scroll boundary.
    pub(super) scroll_inertia: HashMap<NodeId, ScrollInertia>,
    /// Touchpad motion collected toward the next wheel-sized `onscroll` step
    /// for an element that handles only `onscroll`, keyed by its node key.
    pub(super) finger_scroll_steps: Option<(String, f32, f32)>,
    /// Pointer capture for dragging a painted scrollbar thumb.
    pub(super) active_scrollbar_drag: Option<ScrollbarDragState>,
    // Hover tracking for CSS :hover and tooltip system.
    hovered_key: Option<String>,
    hovered_path: Vec<NodeId>,
    /// Structural paths retained only to dispatch pointer enter/leave handlers.
    /// The runtime style/restyle path above is keyed by `NodeId`.
    hovered_event_path: Vec<String>,
    hovered_tooltip: Option<(String, String)>,
    /// Previous frame's hovered path — used to detect which nodes' hover state
    /// changed between frames for targeted interaction restyle.
    previous_hovered_path: Vec<NodeId>,
    /// Previous frame's focused key — used to detect which node's focus state
    /// changed between frames for targeted interaction restyle.
    previous_focused_key: Option<NodeId>,
    previous_focus_visible_key: Option<NodeId>,
    /// Previous interaction states whose pseudo-classes can change without a
    /// template rebuild. Together with hover/focus these make targeted
    /// interaction restyle complete for every supported dynamic pseudo-state.
    previous_active_key: Option<NodeId>,
    previous_checked_values: HashMap<NodeId, bool>,
    previous_expanded_triggers: HashSet<NodeId>,
    /// Previous slider positions. Unlike the states above these drive no
    /// pseudo-class — they change the node's *painted content*. A drag that
    /// moves only the knob leaves every pseudo-state untouched, so without
    /// this the targeted restyle finds nothing changed and the frame is
    /// skipped: the knob stops following the pointer.
    previous_slider_values: HashMap<NodeId, f32>,
    interaction_snapshot_valid: bool,
    hovered_pos: (f32, f32),
    child_input_offset: Option<(f32, f32)>,
    child_hover_interactive: Option<bool>,
    hover_start: Option<std::time::Instant>,
    tooltip_visible: bool,
    /// Bounding box of the currently hovered element: (left, top, right, bottom).
    hovered_element_bounds: Option<(f32, f32, f32, f32)>,
    /// Fully resolved tooltip render inputs for stable paint-only/fade frames.
    /// Retained generation and hovered key jointly guard every borrowed tree
    /// fact copied into this cache.
    tooltip_target_cache: mesh_core_interaction::TooltipTargetCache,
    /// Timestamp when the current tooltip became visible (for fade-in animation timing).
    tooltip_appeared_at: Option<std::time::Instant>,
    last_tooltip_damage: Option<DamageRect>,
    /// The hovered tooltip while it is promoted to a popup rather than painted
    /// into this surface.
    tooltip_popup: Option<tooltip::TooltipPopup>,
    /// The popup whose pixels were last painted, or discarded unpainted.
    tooltip_popup_handled: RefCell<Option<tooltip::TooltipPopup>>,
    /// An empty display list for the tooltip popup's frame: its paint pass
    /// clears the buffer and overlays the tooltip on that frame plan.
    tooltip_popup_display_list: RefCell<RetainedDisplayList>,
    /// Compositor blur regions of the tooltip painted in place, in surface
    /// coordinates; empty while it animates or has no backdrop blur.
    tooltip_blur_regions: Vec<DamageRect>,
    runtimes: Arc<Mutex<HashMap<Arc<str>, EmbeddedFrontendRuntime>>>,
    instance_keys: RefCell<InstanceKeyInterner>,
    composition_occurrences: RefCell<HashMap<(Arc<str>, usize, Option<Arc<str>>), usize>>,
    /// The single Lua realm shared by every component instance in this surface.
    /// Each runtime's `ScriptContext` attaches a clone, so sibling/child
    /// components can hold live `bind:this` references to one another.
    surface_vm: SurfaceVm,
    render_stack: RefCell<Vec<String>>,
    /// The theme used by the current/last paint, shared cheaply with child
    /// component builds and animation restyle. Refreshed from the paint-time
    /// `&Theme` only when `active_theme_stale` is set — cloning the full
    /// token/defaults maps every frame is wasted work while the theme is
    /// unchanged.
    active_theme: RefCell<Arc<Theme>>,
    /// Set on construction and by `theme_changed()`; cleared once the next
    /// paint captures the new theme into `active_theme`.
    active_theme_stale: Cell<bool>,
    measured_size: Option<(u32, u32)>,
    /// The last completed measurement, kept while `measured_size` is cleared
    /// for a re-measure so layer requests do not fall back to zero.
    last_measured_size: Option<(u32, u32)>,
    paint_overflow: PaintOverflow,
    /// Frozen base paint overflow for the active layer-surface layout-animation
    /// envelope, mirroring `ChildSurfaceCache::envelope_reserves` so the layer
    /// surface is configured at most once on start and once on completion.
    surface_envelope_reserve: Option<(mesh_core_elements::LayoutRect, PaintOverflow)>,
    /// Where the shell placed the content inside the padded buffer; the
    /// synthetic surface root pads its layout by this much.
    surface_content_origin: (u32, u32),
    /// Pending shift in `surface_content_origin` caused by an envelope padding
    /// update while a layout animation is in flight.
    surface_origin_shift: (f32, f32),
    /// Cumulative origin shift applied to in-flight layout-animation tracks so
    /// painted rects stay aligned with the padded buffer origin.
    layout_animation_origin_offset: (f32, f32),
    /// Per axis: this paint has no size for the surface, only a stand-in, so
    /// the synthetic surface root is laid out `auto` on that axis and the
    /// content measures itself. Written by `paint`, read by `finalize_tree`.
    unmeasured_root_axes: (bool, bool),
    /// Per axis, the last size a paint actually had for the surface. Container
    /// queries read it while that axis is a stand-in; see
    /// `root_style_container`.
    last_definite_root_size: (Option<u32>, Option<u32>),
    initial_style_container_size: Option<(u32, u32)>,
    last_surface_size: Option<(u32, u32)>,
    /// The surface size changed since the last layout animation step; its
    /// geometry changes land at once.
    surface_resized: bool,
    /// The compositor's toplevel states for this surface, projected onto every
    /// node at annotation time so `:fullscreen`, `:maximized`, `:activated`,
    /// and `:tiled` can be styled. Stays default for layer surfaces.
    window_states: WindowSurfaceState,
    last_painted_buffer_size: Option<(u32, u32)>,
    surface_pixels_invalid: bool,
    paint_context: mesh_core_render::PaintContext,
    /// The immutable locale decision prepared by the shell's graph
    /// coordinator. All component instances receive the same Arc for a
    /// generation; surfaces never read or parse catalog files themselves.
    locale: Arc<LocaleSnapshot>,
    i18n_translators: RefCell<HashMap<String, Arc<OwnedModuleTranslator>>>,
    #[cfg(test)]
    disable_i18n_translator_cache: bool,
    interface_catalog: Arc<mesh_core_service::ResolvedServiceCatalog>,
    last_tree: Option<WidgetNode>,
    /// Immutable cross-phase hand-off produced after layout and semantic
    /// normalization. The mutable `last_tree` remains the input-side working
    /// copy; consumers that need a coherent frame use this snapshot instead.
    last_frame_snapshot: Option<FrameSnapshot>,
    frame_revision: u64,
    /// The last complete frontend-to-shell publication. It is replaced only
    /// after tree, invalidation, diagnostics, service observations, and
    /// effects have been assembled from one completed paint boundary.
    last_frontend_frame: Option<FrontendFrame>,
    /// The observation summary and diagnostic issues the last published frame
    /// carried, keyed by the observation token and diagnostics generation, so
    /// unchanged frames (scroll and animation ticks) reuse them instead of
    /// rescanning every embedded runtime.
    published_observations: Option<(u64, mesh_core_frontend_shell_adapter::ServiceObservationSummary)>,
    published_diagnostics: Option<(u64, Vec<mesh_core_diagnostics::DiagnosticIssue>)>,
    pending_frontend_effects: FrontendFrameEffects,
    pending_paint_requests: Vec<CoreRequest>,
    intrinsic_layout_cache: IntrinsicLayoutCache,
    layout_state: PerSurfaceLayoutState,
    pub(in crate::component) retained_tree: RetainedWidgetTree,
    /// Authoritative roots touched by the latest targeted retained restyle.
    /// Consumed by the retained-tree fingerprint pass in the same paint.
    retained_update_dirty_roots: Option<HashSet<NodeId>>,
    /// Local annotation changes and semantic ancestors. Unlike dirty roots,
    /// these IDs do not invalidate every descendant's fingerprint.
    retained_update_dirty_nodes: HashSet<NodeId>,
    /// Nodes whose only change this frame is the painted rect a layout
    /// animation moved. Semantics, hit testing, style and attributes follow
    /// the final layout, so only paint consumes them.
    painted_geometry_nodes: HashSet<NodeId>,
    /// Nodes whose layout animation ended since the last frame was finalized,
    /// whose popup envelopes end with them.
    ended_layout_tracks: Vec<NodeId>,
    /// Root-to-parent id chains of the boxes a layout animation moved since
    /// the last paint; the paint damages what those parents paint.
    layout_motion_anchors: Vec<Vec<NodeId>>,
    frame_dirty: mesh_core_elements::FrameDirty,
    /// Last selection projection, including layout origin and theme colors.
    selection_annotation: Option<(TextSelectionState, [u32; 4], String, String)>,
    #[cfg(test)]
    force_full_retained_update: bool,
    #[cfg(test)]
    style_animation_passes: u64,
    #[cfg(test)]
    animation_nodes_visited: usize,
    /// `mesh.events.publish` calls drained from every runtime on this surface.
    #[cfg(test)]
    drained_script_events: u64,
    /// True only when the pending style frame was requested exclusively by
    /// the animation pass. Any unrelated invalidation clears this marker.
    animation_only_dirty: bool,
    /// True while every pending invalidation is a next-frame re-arm from a
    /// live style animation or scroll tick. Such dirt is resolved by the next
    /// presented frame, never by an immediate corrective pass.
    next_frame_only_dirty: bool,
    node_service_field_deps: NodeServiceFieldDependencies,
    template_binding_index: template_patch::TemplateBindingIndex,
    /// Nodes whose bound properties `try_patch_template_writes` updated since
    /// the last restyle; the targeted restyle treats them as changed.
    patched_binding_nodes: HashSet<NodeId>,
    /// A patched binding reached the layout stage, whatever its style says.
    patched_binding_layout: bool,
    /// Template nodes whose tracked service fields changed since the last
    /// paint. `None` means a narrow invalidation without an authoritative
    /// service-node scope and therefore requires normal template evaluation.
    pending_service_template_nodes: Option<HashSet<NodeId>>,
    pending_service_binding_readers: HashMap<String, HashSet<String>>,
    template_patch_recovery_pending: Cell<bool>,
    reactive_binding_pending: Cell<bool>,
    /// Instances whose handler writes await a template patch, collected while
    /// a dispatch holds the retained tree outside `last_tree`. `None` when no
    /// dispatch holds it.
    held_tree_template_writes: Option<Vec<String>>,
    selective_service_build_supported: bool,
    #[cfg(test)]
    last_template_build_reused_nodes: usize,
    #[cfg(test)]
    force_full_template_build: bool,
    retained_display_list: RetainedDisplayList,
    /// Popup-local display lists keyed by the promoted subtree's stable node id.
    /// These retain the expensive tree-to-paint-command lowering between child
    /// rasters; the shell's per-child generation cache decides when raster is
    /// needed, while this cache makes that raster a command replay.
    child_display_lists: RefCell<ChildDisplayListCache>,
    child_surface_cache: RefCell<shell_component::ChildSurfaceCache>,
    diagnostics: Option<Diagnostics>,
    /// A profile candidate mounts before its icon registry is published, so
    /// its declared-icon check waits for the commit.
    defer_declared_icon_diagnostics: bool,
    /// A root runtime that failed during initialization/replacement leaves no
    /// usable runtime state to evaluate. Keep the failure outside the tree so
    /// every subsequent paint can publish the same bounded placeholder until
    /// the next successful runtime creation.
    runtime_failure: RefCell<Option<String>>,
    /// `(instance_key, expression)` pairs whose evaluation errored during the
    /// current build or write-time patch pass.
    template_expression_failures_this_pass: RefCell<HashSet<(String, String)>>,
    /// Open template-expression diagnostic issue codes keyed by
    /// `(instance_key, expression)`. Reconciled per pass so recovered
    /// expressions clear without clobbering sibling failures.
    active_template_expression_issues: RefCell<HashMap<(String, String), String>>,
    /// Monotonic counter incremented on every template expression failure so
    /// component memoization vetoes caching subtrees containing failing nodes.
    template_expression_failure_marks: Cell<u64>,
    /// Desired visibility for surface portals (`<ImportedSurface hidden={...} />`).
    /// Updated during build_tree; compared to last_surface_states in tick().
    pending_surface_states: RefCell<HashMap<String, bool>>,
    /// Last visibility state emitted for each surface portal, to avoid redundant requests.
    last_surface_states: HashMap<String, bool>,
    /// `surface_id -> (owner_instance_key, state variable)` for portals
    /// declared as `<ImportedSurface hidden={some_state} />`. Used when the
    /// shell hides a popover through keyboard navigation so the owner script
    /// does not immediately re-show it from stale state. The owner instance
    /// key identifies which component runtime owns the bound variable — the
    /// portal may be declared inside a nested child component (e.g. a
    /// navigation-bar button), not the surface's root component, so the
    /// write-back must target that child's `_ENV`, not the root's.
    portal_hidden_bindings: RefCell<HashMap<String, (Arc<str>, String)>>,
    /// `parent_instance_key -> [(binding, child_instance_key)]` for live
    /// `bind:this` references. After a parent event handler runs, each linked
    /// child is re-synced so values its parent mutated through the live proxy
    /// re-render. Refreshed every render by `bind_child_instance`.
    bound_children: RefCell<HashMap<Arc<str>, Vec<(String, Arc<str>)>>>,
    component_prop_recipes: RefCell<HashMap<Arc<str>, composition::ComponentPropRecipe>>,
    component_subtrees_patched: bool,
    pending_component_prop_refreshes: Vec<(Vec<usize>, composition::ComponentPropRecipe)>,
    component_callbacks: RefCell<
        HashMap<Arc<str>, std::collections::BTreeMap<mesh_core_elements::AttrKey, HandlerTarget>>,
    >,
    /// `refs.<name>` -> live widget node key, rebuilt every paint by
    /// `publish_element_metrics`. Lets imperative element actions
    /// (`refs.<name>:focus()`) resolve a script-facing ref name back to the
    /// retained node it targets.
    ref_node_keys: RefCell<HashMap<String, String>>,
    /// Nodes whose snapshots the last element-metric publication included,
    /// with the hash of the attributes each snapshot was built from.
    element_metric_nodes: RefCell<HashMap<NodeId, u64>>,
    #[cfg(test)]
    element_metric_publications: std::cell::Cell<u64>,
    transitions: TransitionAnimator,
    layout_animator: mesh_core_animation::layout::LayoutAnimator,
    /// The last style animation pass sampled a layout-affecting value
    /// (font size, border width, a keyframe), so its layout changes are not
    /// interpolated again by the layout animator.
    style_animation_moves_layout: bool,
    keyframe_animations:
        HashMap<AnimationInstanceId, mesh_core_animation::keyframes::ActiveKeyframeAnimation>,
    keyframe_rules: HashMap<AnimationInstanceId, animation::CompiledKeyframeRule>,
    keyframe_sources: HashMap<String, Option<animation::KeyframeSource>>,
    keyframe_sources_theme_revision: Option<u64>,
    /// Keyframe rules resolved against their node since creation.
    keyframe_rule_compilations: u64,
    /// The currently active instance in each node/list slot. Keeping the slot
    /// separate from the declaration fingerprint makes replacement and
    /// cancellation explicit when a rule changes or disappears.
    keyframe_animation_slots: HashMap<(NodeId, u32), AnimationInstanceId>,
    /// Last reconciliation decision for each live declaration slot. This keeps
    /// replacement and cancellation observable at the shell boundary without
    /// making renderers infer lifecycle from map mutations.
    keyframe_animation_lifecycles: HashMap<(NodeId, u32), mesh_core_animation::AnimationLifecycle>,
    /// Authored values of each keyframe-animated node, kept for the frames
    /// that reuse the previous frame's animated computed style.
    keyframe_base_styles: HashMap<NodeId, animation::KeyframeBaseStyle>,
    previous_visual_styles_scratch:
        HashMap<NodeId, mesh_core_animation::transition::AnimatableStyle>,
    /// Per-animation-pass key sets. Retain their hash-table allocations across
    /// ticks because the same surface is usually traversed every frame.
    animation_live_keys_scratch: HashSet<NodeId>,
    animation_live_keyframe_keys_scratch: HashSet<AnimationInstanceId>,
    animation_dirty_node_ids_scratch: HashSet<NodeId>,
    has_animatable_style_rules: bool,
    has_active_keyframe_animation: bool,
    /// Every live animation is holding its value (a delay or a `steps()`
    /// plateau) until this instant; the dirt to raise when it arrives.
    animation_hold: Option<(Instant, ComponentDirtyFlags)>,
    has_promoted_popover_wrappers: Cell<bool>,
    has_error_placeholders: Cell<bool>,
    /// Instances whose runtime creation failed in a way no later frame can
    /// change: an interface with no provider, or a capability not granted.
    /// Both are fixed for this component's catalog, so retrying rebuilt a
    /// whole Luau context per instance on every frame. Holds the placeholder
    /// message; cleared wherever the runtime map is rebuilt.
    pub(super) failed_runtime_creations: RefCell<HashMap<Arc<str>, String>>,
    /// Memoized built subtrees for embedded/local component instances, keyed
    /// by instance key. An entry is reused wholesale on rebuild when the
    /// instance's props, script-state generations (own + descendants), theme,
    /// locale and any size-dependent inputs are unchanged.
    component_memo: RefCell<HashMap<Arc<str>, memo::ComponentMemoEntry>>,
    /// The last rebuild of each instance that holds projected content.
    projection_epochs: RefCell<HashMap<Arc<str>, u64>>,
    projection_epoch: Cell<u64>,
    /// Projected memo entries built or reused during the current tree build,
    /// as `(instance_key, host_instance_key, host_own_generation)`, so their
    /// `ProjectionStamp` can be settled once sibling prop syncs finish.
    projected_memo_entries_this_build: RefCell<Vec<(Arc<str>, Arc<str>, u64)>>,
    /// The slots each embedded instance's parent filled, published to the
    /// child's script as `slots`.
    component_slots: RefCell<HashMap<Arc<str>, Arc<[Arc<str>]>>>,
    /// Parent/child aggregate generations used to validate component memo
    /// entries without scanning every embedded runtime.
    runtime_generations: RefCell<memo::RuntimeGenerationIndex>,
    /// Host-module → local-component alias → immutable merged rules and
    /// selector index. Local source and host styles are stable for this
    /// compiled surface, so cache misses can reuse the prepared style input.
    prepared_component_styles: RefCell<
        HashMap<String, HashMap<String, Arc<mesh_core_frontend::PreparedComponentStyleRules>>>,
    >,
    /// Monotonic counters for build side effects that a memoized subtree must
    /// replay (popover wrapper promotion, error placeholders) or that veto
    /// caching entirely (surface-portal state writes). `render_import`
    /// snapshots them around a child build; a delta records the effect on the
    /// stored entry.
    popover_wrapper_marks: Cell<u64>,
    error_placeholder_marks: Cell<u64>,
    container_query_marks: Cell<u64>,
    portal_state_writes: Cell<u64>,
    /// Number of `render_import` calls served from `component_memo`.
    component_memo_hits: Cell<u64>,
    narrow_path_active: bool,
    affected_node_count: u64,
    profiling_enabled: bool,
    /// Break restyle time down per style rule while profiling. Timing every
    /// rule costs a `clock_gettime` pair per match and inflates the restyle it
    /// measures, so it is opt-in: `MESH_PROFILE_STYLE_RULES=1`.
    pub(super) style_rule_attribution: bool,
    profiling_records: RefCell<Vec<ComponentProfilingRecord>>,
    invalidation_snapshot: Option<mesh_core_debug::ProfilingInvalidationSnapshot>,
    #[cfg(test)]
    focused_proof_snapshot: Option<mesh_core_render::FocusedProofSnapshot>,
    /// Build the focused renderer proof on every paint. On in debug test
    /// builds, where it checks renderer invariants across the suite; off in
    /// release test builds, the profile every frame benchmark runs in, where
    /// it would add ~10% to each measured frame. Tests that assert on the
    /// proof turn it on explicitly.
    #[cfg(test)]
    pub(super) focused_proof_enabled: bool,
    last_present_damage_rects: Vec<DamageRect>,
    /// The last painted command sequence and the content rect its visual
    /// damage was clipped to; dirty nodes' previous bounds are read from it.
    last_visual_commands: Option<(
        Arc<mesh_core_render::display_list::PaintSequence<mesh_core_render::DisplayPaintCommand>>,
        DamageRect,
    )>,
    visual_damage_lookup_scratch: (HashMap<NodeId, DamageRect>, HashMap<NodeId, DamageRect>),
    /// The paint buffer holds shell-drawn overlay pixels until the next full
    /// repaint, so its retained pixels must not be moved in place.
    buffer_overlaid: bool,
    /// Frames whose scrolled viewports were moved in place.
    scroll_shifted_frames: u64,
    tooltip_damage_scratch: Vec<DamageRect>,
    dirty_node_visual_damage_scratch: Vec<DamageRect>,
    /// Current tooltip configuration from the effective shell settings.
    tooltip_settings: TooltipSettings,
    /// Durable/effective settings revision used to avoid reading or cloning
    /// tooltip configuration on every interaction and paint frame.
    tooltip_settings_revision: u64,
    /// Enter animation lowered from the active theme's CSS (`tooltip {
    /// animation: ... }` + `@keyframes`). `None` = show instantly.
    tooltip_animation: Option<tooltip::TooltipAnimation>,
    visual_damage_scratch: Vec<DamageRect>,
    effective_damage_scratch: Vec<DamageRect>,
    /// Cached aggregate of restyle rules collected from `compiled.component`
    /// and every entry in `compiled.local_components`. Populated lazily on the
    /// first restyle and invalidated whenever the compiled module is replaced
    /// (source reload). Avoids allocating + cloning every StyleRule per paint.
    cached_restyle_rules: Option<Vec<mesh_core_component::style::StyleRule>>,
    cached_restyle_uses_css_props: bool,
    cached_container_query_modules: HashSet<String>,
    /// The number of contribution entries the cached rules were built from.
    /// A contribution root appearing or disappearing changes the rule set
    /// without replacing the compiled module, so the count is compared on
    /// every lookup and invalidates the cache on its own.
    cached_restyle_rules_contribution_count: usize,
    restyle_summary_key: Option<(u64, u64)>,
    /// Pseudo-state dependencies in the cached aggregate. Interaction diffs
    /// use this to target only states that can change CSS for this surface.
    cached_restyle_state_dependencies: StyleStateDependencies,
    cached_layout_state_dependencies: StyleStateDependencies,
    /// Whether any rule in the cached restyle set — imported modules,
    /// contributions and the active theme's selector rules — declares a
    /// transition or animation. Theme tag defaults (`node { transition: … }`)
    /// do not count: they would animate every geometry change in modules that
    /// declare no motion of their own.
    cached_restyle_rules_animate: bool,
    /// Cached `StyleRuleIndex` built from `cached_restyle_rules`. Reused
    /// across restyle passes; `is_for()` verifies identity against the rules
    /// slice before each restyle so a rules rebuild forces a rebuild here too.
    cached_style_rule_index: Option<mesh_core_elements::style::StyleRuleIndex>,
    /// Container-query outcome the retained styles were resolved against,
    /// with the revision of the rule index that computed it.
    /// The rule-index revision and container-query matches the styles were
    /// resolved under, and the UI scale bits the queries were measured at.
    style_container_key: Option<((u64, mesh_core_elements::style::ContainerKey), u32)>,
    /// Incremented whenever the flattened rule cache is rebuilt. Runtime
    /// diagnostic fingerprints include this generation so source/rule reloads
    /// can never reuse a result produced from the previous rule set.
    style_rules_generation: u64,
    /// Inputs from the last full runtime style-diagnostic pass. Script/text
    /// rebuilds often reproduce an identical selector-facing tree; retaining
    /// this lets them skip a second full style resolution per node.
    runtime_style_diagnostic_fingerprint: Option<RuntimeStyleDiagnosticFingerprint>,
    /// On a frame that only relaid the retained tree, the nodes whose
    /// runtime annotations changed; every other node kept its style,
    /// attributes, state and children.
    relaid_changed_nodes: Option<HashSet<NodeId>>,
    /// The focused text input resolved for a retained-tree generation and
    /// focused key; `None` inside when that key is not a text input.
    /// `(tree generation, focused key, (input node, masked))`.
    text_input_target: std::cell::RefCell<Option<(u64, String, Option<(NodeId, bool)>)>>,
    /// The earliest script task deadline across runtimes, with the task
    /// schedule revision it was computed at.
    script_task_deadline: std::cell::Cell<Option<(u64, Option<Instant>)>>,
    /// Per node, the inputs its runtime animation diagnostics were last
    /// computed from under the current fingerprint.
    runtime_style_diagnostic_inputs: std::cell::RefCell<HashMap<NodeId, u64>>,
    /// The style resolutions already examined for those diagnostics.
    runtime_style_diagnosed: std::cell::RefCell<HashSet<u64>>,
    /// Which per-element host metric tables this module can observe. When both
    /// flags are false, `publish_element_metrics` is skipped: building the JSON
    /// snapshots costs meaningful interaction-frame time and is wasted on
    /// scripts that never read them. Recomputed on source reload.
    element_metric_usage: ElementMetricUsage,
    /// Whether the last retained tree contained a windowed `{#for}` list.
    virtual_lists_seen: virtual_list::VirtualListsSeen,
    /// Set when a paint pass changed a windowed list's range.
    virtual_window_changed: bool,
    virtual_pitches: virtual_list::PitchCache,
    /// Cache of resolved surface shortcuts keyed by the already-cached
    /// `KeyboardSettings` plus active locale. Resolution clones manifest
    /// declarations, checks overrides, and localizes triggers, so avoid doing
    /// that again for every key event when neither input changed.
    resolved_surface_shortcuts_cache: RefCell<Option<ResolvedSurfaceShortcutsCache>>,
    /// Auto-assigned keys the last resolution derived and the saved
    /// assignment lacks. The next paint or key press sends the write.
    pending_assigned_write: RefCell<Option<HashMap<String, String>>>,
    key_hints: input::KeyHintState,
    last_assigned_write: RefCell<Option<HashMap<String, String>>>,
    /// Annotation inputs whose projection and overflow extents the retained
    /// tree still carries; see [`RuntimeAnnotationInputs`].
    scoped_annotation_inputs: Option<RuntimeAnnotationInputs>,
    overflow_bounds: mesh_core_interaction::RetainedOverflow,
    /// The last finalize reported its exact restyled set over reused geometry,
    /// so the retained update can skip subtree discovery.
    frame_restyled_nodes: Option<HashSet<NodeId>>,
    /// Inputs of this paint's style animation pass, consumed by
    /// `finalize_tree` so samples are taken before layout.
    pending_animation_pass: Option<animation::PendingAnimationPass>,
    /// Device scale of the last paint, for snapping momentum offsets.
    paint_scale: f32,
    /// Surface pixels per CSS pixel (`shell.fonts.shell_scale`). Geometry
    /// handed to scripts is divided by it and script-supplied lengths
    /// multiplied, so scripts measure in the unit they style in.
    script_unit_scale: f32,
    /// Nodes the pre-layout animation pass sampled this paint.
    animation_pass_dirty_roots: Option<HashSet<NodeId>>,
    previous_lifecycle_nodes: HashSet<NodeId>,
    lifecycle_base_classes: HashMap<NodeId, (Option<String>, String)>,
    #[cfg(test)]
    scoped_annotation_frames: u64,
    /// Forces interaction frames onto the full annotation, restyle and
    /// retained-discovery walks, as the reference for scoped-frame tests.
    #[cfg(test)]
    force_full_interaction_frames: bool,
}

#[derive(Debug, Clone)]
struct ResolvedSurfaceShortcutsCache {
    /// Distinct per resolution, so annotation can tell a replaced cache apart.
    generation: u64,
    keyboard_settings: mesh_core_config::KeyboardSettings,
    locale: String,
    shortcuts: Vec<ResolvedSurfaceShortcut>,
    shortcuts_by_keybind: HashMap<String, Vec<String>>,
    ordinal_labels: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ElementMetricUsage {
    elements: bool,
    refs: bool,
}

impl ElementMetricUsage {
    fn any(self) -> bool {
        self.elements || self.refs
    }

    fn union(self, other: Self) -> Self {
        Self {
            elements: self.elements || other.elements,
            refs: self.refs || other.refs,
        }
    }
}

#[derive(Debug)]
struct EmbeddedFrontendRuntime {
    module_id: String,
    /// The package the component belongs to; `module_id` also names the
    /// component inside it.
    package_id: String,
    unpatchable_template_expressions: HashSet<String>,
    structural_readers: HashMap<String, mesh_core_frontend::StructuralReaders>,
    /// Source ownership for diagnostics emitted after the component has been
    /// compiled. Embedded runtimes may belong to a different file than the
    /// surface's primary module.
    source_path: PathBuf,
    script_source_span: Option<DiagnosticSourceSpan>,
    script_ctx: ScriptContext,
    /// The host metric tables this instance's own script and template read.
    element_metric_usage: ElementMetricUsage,
    /// Whether the authored component has a script in which lifecycle hooks
    /// can exist. Template-only components should not initialize a Luau VM
    /// merely to discover that they have no hooks during teardown.
    has_script: bool,
    /// The declarations used to validate script writes to the reactive props
    /// table. Host layers have already been resolved into `host_props`.
    prop_definitions: Vec<mesh_core_component::PropDef>,
    /// Last prop snapshot supplied by declaration/settings/instance layers.
    /// Used on settings reload to distinguish host-owned values from a newer
    /// script assignment, which has higher precedence and must survive.
    host_props: serde_json::Value,
    /// Props the script has overridden; see `merge_reloaded_props`.
    script_owned_props: HashSet<String>,
    /// Cached clone of the script state, keyed by its mutation generation.
    /// Tree builds need a state snapshot that outlives the runtimes lock;
    /// this avoids re-cloning the full variable map on every frame the
    /// state did not change.
    cached_state_clone: Option<(u64, Arc<ScriptState>)>,
}

impl FrontendSurfaceComponent {
    pub(super) fn root_instance_key(&self) -> &str {
        &self.surface_id
    }

    pub fn new(
        compiled: impl Into<SharedCompiledFrontendModule>,
        module_dir: PathBuf,
        frontend_catalog: impl Into<FrontendCatalogHandle>,
        interface_catalog: impl Into<Arc<mesh_core_service::ResolvedServiceCatalog>>,
        settings: impl Into<Arc<SettingsStore>>,
    ) -> Self {
        let compiled = compiled.into();
        let settings = settings.into();
        mesh_core_render::install_font_metrics();
        let motion_policy = MotionPolicy::new(settings.shell().motion.reduced);
        let settings_namespace = compiled.manifest.package.id.clone();
        let settings_state = resolve_frontend_module_settings_with_props(
            &settings_namespace,
            settings.namespace(&settings_namespace),
            &compiled.manifest,
            compiled.component.props.as_ref(),
        );
        let tooltip_settings = settings.shell().tooltip.clone();
        let tooltip_settings_revision = settings.revision();
        let mut surface_policy_generation = SurfacePolicyGenerator::default();
        let surface_policy = surface_policy_generation
            .update(settings_state.effective_policy.snapshot.clone())
            .current;
        mesh_core_config::log_settings_diagnostics("settings", &settings_state.diagnostics);
        let service_payload_capacity = service_payload_cache_capacity(&compiled.manifest);
        let element_metric_usage = element_metric_usage(&compiled);
        let has_animatable_style_rules = compiled_module_has_animatable_style_rules(&compiled);
        let selective_service_build_supported = compiled.supports_selective_service_build();
        let frontend_catalog_handle = frontend_catalog.into();
        let frontend_catalog_state = frontend_catalog_handle.snapshot();
        let frontend_catalog = frontend_catalog_state.catalog;
        let frontend_validation_graph = frontend_catalog_state.validation_graph;
        let declared_service_names = declared_service_names(&compiled, &frontend_catalog);
        let surface_id = compiled.surface_id().to_string();
        let mounted_manifest = (manifest_mtime(&module_dir), manifest_identity(&module_dir));
        Self {
            surface_id,
            compiled,
            mounted_manifest,
            module_dir,
            settings,
            settings_namespace,
            settings_json: settings_state.effective,
            child_settings_cache: RefCell::new(HashMap::new()),
            motion_policy,
            settings_diagnostics: settings_state.diagnostics,
            surface_layout: settings_state.layout.clone(),
            surface_fills_output: false,
            surface_spans_width: true,
            surface_spans_height: false,
            surface_policy,
            surface_policy_generation,
            pending_surface_role_change: None,
            keyboard_mode_override: None,
            placed_output: None,
            safe_area: mesh_core_surface_policy::SafeAreaInsets::default(),
            work_area: None,
            popup_promoted: false,
            frontend_catalog,
            frontend_validation_graph,
            frontend_catalog_handle,
            frontend_catalog_version: frontend_catalog_state.version,
            effective_capabilities: Arc::new(HashMap::new()),
            has_drag_source: false,
            #[cfg(any(test, feature = "test-support"))]
            test_capability_fallback: false,
            #[cfg(any(test, feature = "test-support"))]
            test_storage_root: None,
            visible: settings_state.layout.visible_on_start,
            presentation_visible: settings_state.layout.visible_on_start,
            presentation_id: 1,
            surface_exiting: false,
            profile_exiting: false,
            exit_frame_painted: false,
            surface_entering: false,
            snap_transitions_once: false,
            closing_child_keys: HashSet::new(),
            promoted_window_keys: HashSet::new(),
            entering_child_keys: HashSet::new(),
            popup_placements: HashMap::new(),
            open_motions: open_motion::OpenMotions::default(),
            dirty: true,
            style_only_dirty: false,
            dirty_types: ComponentDirtyFlags::TREE_REBUILD | ComponentDirtyFlags::SURFACE_CONFIG,
            last_dirty_types: ComponentDirtyFlags::empty(),
            last_service_update: None,
            cached_service_capabilities: HashMap::with_capacity(service_payload_capacity),
            cached_service_payloads: HashMap::with_capacity(service_payload_capacity),
            declared_service_names,
            observation_token_cache: Cell::new(None),
            focused_key: None,
            focus_visible_key: None,
            focused_id: None,
            focus_visible_id: None,
            interaction_state: InteractionState::default(),
            interaction_frame: InteractionFrame::default(),
            service_revision: Cell::new(0),
            pointer_down_id: None,
            pointer_down_bounds: None,
            pointer_down_target: None,
            active_slider_id: None,
            slider_press_glides: false,
            last_user_input: None,
            session_idle: false,
            idle_paused_animation: false,
            gesture_capture: None,
            touch_targets: HashMap::new(),
            active_touches: HashMap::new(),
            touch_gestures: HashMap::new(),
            last_tap: None,
            keyboard_button_press_activations: HashSet::new(),
            pending_auto_focus: settings_state.layout.visible_on_start
                && settings_state.layout.keyboard_mode != KeyboardMode::None,
            unshown_auto_focus: None,
            deferred_script_focus: None,
            deferred_script_reveal: None,
            focus_reveal_after_frame: None,
            dispatching_key_press: false,
            pending_embedded_popover_focus: None,
            embedded_popover_return_focus: None,
            pending_embedded_popover_focus_restore: None,
            disclosures: DisclosureRegistry::default(),
            comboboxes: ComboboxRegistry::default(),
            combobox_active_id: None,
            combobox_active_key: None,
            previous_combobox_active_id: None,
            light_dismissals: Default::default(),
            primitives: primitives::PrimitiveState::default(),
            return_focus: None,
            close_on_focus_leave: false,
            triggered_popovers: HashMap::new(),
            selection: None,
            pending_element_actions: Vec::new(),
            input_values: HashMap::new(),
            input_authored_values: HashMap::new(),
            input_preedits: HashMap::new(),
            input_cursors: HashMap::new(),
            slider_snap_nodes: HashSet::new(),
            slider_values: HashMap::new(),
            slider_script_values: HashMap::new(),
            checked_values: HashMap::new(),
            expanded_triggers: HashSet::new(),
            reactive_effects_pending: true,
            effects_changed_templates: false,
            script_narrow_requires_template: false,
            scroll_offsets: HashMap::new(),
            scroll_animations: HashMap::new(),
            scroll_inertia: HashMap::new(),
            finger_scroll_steps: None,
            active_scrollbar_drag: None,
            hovered_key: None,
            hovered_path: Vec::new(),
            hovered_event_path: Vec::new(),
            hovered_tooltip: None,
            previous_hovered_path: Vec::new(),
            previous_focused_key: None,
            previous_focus_visible_key: None,
            previous_active_key: None,
            previous_checked_values: HashMap::new(),
            previous_expanded_triggers: HashSet::new(),
            previous_slider_values: HashMap::new(),
            interaction_snapshot_valid: false,
            hovered_pos: (0.0, 0.0),
            child_input_offset: None,
            child_hover_interactive: None,
            hover_start: None,
            tooltip_visible: false,
            hovered_element_bounds: None,
            tooltip_target_cache: mesh_core_interaction::TooltipTargetCache::default(),
            tooltip_appeared_at: None,
            last_tooltip_damage: None,
            tooltip_popup: None,
            tooltip_popup_handled: RefCell::new(None),
            tooltip_popup_display_list: RefCell::new(RetainedDisplayList::default()),
            tooltip_blur_regions: Vec::new(),
            runtimes: Arc::new(Mutex::new(HashMap::new())),
            instance_keys: RefCell::new(InstanceKeyInterner::default()),
            composition_occurrences: RefCell::new(HashMap::new()),
            surface_vm: SurfaceVm::new(),
            render_stack: RefCell::new(Vec::new()),
            active_theme: RefCell::new(Arc::new(default_theme())),
            active_theme_stale: Cell::new(true),
            measured_size: None,
            last_measured_size: None,
            paint_overflow: PaintOverflow::default(),
            surface_envelope_reserve: None,
            surface_content_origin: (0, 0),
            surface_origin_shift: (0.0, 0.0),
            layout_animation_origin_offset: (0.0, 0.0),
            unmeasured_root_axes: (false, false),
            last_definite_root_size: (None, None),
            initial_style_container_size: None,
            surface_resized: false,
            last_surface_size: None,
            // A surface declared `role: "window"` is windowed from its first
            // frame; only role changes flip it later.
            window_states: WindowSurfaceState {
                windowed: settings_state.layout.role.is_compositor_sized(),
                ..WindowSurfaceState::default()
            },
            last_painted_buffer_size: None,
            surface_pixels_invalid: true,
            paint_context: mesh_core_render::PaintContext::default(),
            locale: Arc::new(LocaleSnapshot::new("en", "en")),
            i18n_translators: RefCell::new(HashMap::new()),
            #[cfg(test)]
            disable_i18n_translator_cache: false,
            interface_catalog: interface_catalog.into(),
            last_tree: None,
            last_frame_snapshot: None,
            frame_revision: 0,
            last_frontend_frame: None,
            published_observations: None,
            published_diagnostics: None,
            pending_frontend_effects: FrontendFrameEffects::default(),
            pending_paint_requests: Vec::new(),
            intrinsic_layout_cache: IntrinsicLayoutCache::default(),
            layout_state: PerSurfaceLayoutState::default(),
            retained_tree: RetainedWidgetTree::default(),
            retained_update_dirty_roots: None,
            retained_update_dirty_nodes: HashSet::new(),
            painted_geometry_nodes: HashSet::new(),
            ended_layout_tracks: Vec::new(),
            layout_motion_anchors: Vec::new(),
            frame_dirty: mesh_core_elements::FrameDirty::default(),
            selection_annotation: None,
            #[cfg(test)]
            force_full_retained_update: false,
            #[cfg(test)]
            style_animation_passes: 0,
            #[cfg(test)]
            animation_nodes_visited: 0,
            #[cfg(test)]
            drained_script_events: 0,
            animation_only_dirty: false,
            next_frame_only_dirty: false,
            node_service_field_deps: NodeServiceFieldDependencies::default(),
            template_binding_index: template_patch::TemplateBindingIndex::default(),
            patched_binding_nodes: HashSet::new(),
            patched_binding_layout: false,
            pending_service_template_nodes: None,
            pending_service_binding_readers: HashMap::new(),
            template_patch_recovery_pending: Cell::new(false),
            reactive_binding_pending: Cell::new(false),
            held_tree_template_writes: None,
            selective_service_build_supported,
            #[cfg(test)]
            last_template_build_reused_nodes: 0,
            #[cfg(test)]
            force_full_template_build: false,
            retained_display_list: RetainedDisplayList::default(),
            child_display_lists: RefCell::new(ChildDisplayListCache::default()),
            child_surface_cache: RefCell::new(shell_component::ChildSurfaceCache::default()),
            diagnostics: None,
            defer_declared_icon_diagnostics: false,
            runtime_failure: RefCell::new(None),
            template_expression_failures_this_pass: RefCell::new(HashSet::new()),
            active_template_expression_issues: RefCell::new(HashMap::new()),
            template_expression_failure_marks: Cell::new(0),
            pending_surface_states: RefCell::new(HashMap::new()),
            last_surface_states: HashMap::new(),
            portal_hidden_bindings: RefCell::new(HashMap::new()),
            bound_children: RefCell::new(HashMap::new()),
            component_prop_recipes: RefCell::new(HashMap::new()),
            component_subtrees_patched: false,
            pending_component_prop_refreshes: Vec::new(),
            component_callbacks: RefCell::new(HashMap::new()),
            ref_node_keys: RefCell::new(HashMap::new()),
            element_metric_nodes: RefCell::new(HashMap::new()),
            #[cfg(test)]
            element_metric_publications: std::cell::Cell::new(0),
            transitions: TransitionAnimator::new(),
            layout_animator: mesh_core_animation::layout::LayoutAnimator::new(),
            style_animation_moves_layout: false,
            keyframe_animations: HashMap::new(),
            keyframe_rules: HashMap::new(),
            keyframe_sources: HashMap::new(),
            keyframe_sources_theme_revision: None,
            keyframe_rule_compilations: 0,
            keyframe_animation_slots: HashMap::new(),
            keyframe_animation_lifecycles: HashMap::new(),
            keyframe_base_styles: HashMap::new(),
            previous_visual_styles_scratch: HashMap::new(),
            animation_live_keys_scratch: HashSet::new(),
            animation_live_keyframe_keys_scratch: HashSet::new(),
            animation_dirty_node_ids_scratch: HashSet::new(),
            has_animatable_style_rules,
            has_active_keyframe_animation: false,
            animation_hold: None,
            has_promoted_popover_wrappers: Cell::new(false),
            has_error_placeholders: Cell::new(false),
            failed_runtime_creations: RefCell::new(HashMap::new()),
            component_memo: RefCell::new(HashMap::new()),
            projection_epochs: RefCell::new(HashMap::new()),
            projection_epoch: Cell::new(0),
            projected_memo_entries_this_build: RefCell::new(Vec::new()),
            component_slots: RefCell::new(HashMap::new()),
            runtime_generations: RefCell::new(memo::RuntimeGenerationIndex::default()),
            prepared_component_styles: RefCell::new(HashMap::new()),
            popover_wrapper_marks: Cell::new(0),
            error_placeholder_marks: Cell::new(0),
            container_query_marks: Cell::new(0),
            portal_state_writes: Cell::new(0),
            component_memo_hits: Cell::new(0),
            narrow_path_active: false,
            affected_node_count: 0,
            profiling_enabled: false,
            style_rule_attribution: style_rule_attribution_requested(),
            profiling_records: RefCell::new(Vec::new()),
            invalidation_snapshot: None,
            #[cfg(test)]
            focused_proof_snapshot: None,
            #[cfg(test)]
            focused_proof_enabled: cfg!(debug_assertions),
            last_present_damage_rects: Vec::new(),
            last_visual_commands: None,
            visual_damage_lookup_scratch: (HashMap::new(), HashMap::new()),
            buffer_overlaid: false,
            scroll_shifted_frames: 0,
            tooltip_damage_scratch: Vec::new(),
            dirty_node_visual_damage_scratch: Vec::new(),
            tooltip_settings,
            tooltip_settings_revision,
            tooltip_animation: None,
            visual_damage_scratch: Vec::new(),
            effective_damage_scratch: Vec::new(),
            cached_restyle_rules: None,
            cached_restyle_uses_css_props: true,
            cached_container_query_modules: HashSet::new(),
            cached_restyle_rules_contribution_count: 0,
            restyle_summary_key: None,
            cached_restyle_state_dependencies: StyleStateDependencies::default(),
            cached_layout_state_dependencies: StyleStateDependencies::default(),
            cached_restyle_rules_animate: false,
            cached_style_rule_index: None,
            style_container_key: None,
            style_rules_generation: 0,
            runtime_style_diagnostic_fingerprint: None,
            relaid_changed_nodes: None,
            text_input_target: Default::default(),
            script_task_deadline: Default::default(),
            runtime_style_diagnostic_inputs: Default::default(),
            runtime_style_diagnosed: Default::default(),
            element_metric_usage,
            virtual_lists_seen: virtual_list::VirtualListsSeen::default(),
            virtual_window_changed: false,
            virtual_pitches: Default::default(),
            resolved_surface_shortcuts_cache: RefCell::new(None),
            pending_assigned_write: RefCell::new(None),
            key_hints: Default::default(),
            last_assigned_write: RefCell::new(None),
            scoped_annotation_inputs: None,
            overflow_bounds: mesh_core_interaction::RetainedOverflow::default(),
            frame_restyled_nodes: None,
            pending_animation_pass: None,
            paint_scale: 1.0,
            script_unit_scale: 1.0,
            animation_pass_dirty_roots: None,
            previous_lifecycle_nodes: HashSet::new(),
            lifecycle_base_classes: HashMap::new(),
            #[cfg(test)]
            scoped_annotation_frames: 0,
            #[cfg(test)]
            force_full_interaction_frames: false,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn new_for_test(
        compiled: impl Into<SharedCompiledFrontendModule>,
        module_dir: PathBuf,
        frontend_catalog: impl Into<FrontendCatalogHandle>,
        interface_catalog: impl Into<Arc<mesh_core_service::ResolvedServiceCatalog>>,
        settings: impl Into<Arc<SettingsStore>>,
    ) -> Self {
        let mut component = Self::new(
            compiled,
            module_dir,
            frontend_catalog,
            interface_catalog,
            settings,
        );
        component.test_capability_fallback = true;
        component.test_storage_root = Some(tempfile::tempdir().expect("component fixture storage"));
        component
    }

    /// Bind this compiled module to a named profile instance. The instance key
    /// scopes surface identity and settings while the compiled module remains
    /// reusable by other profiles or sibling instances.
    pub fn with_instance_id(mut self, instance_id: &str) -> Self {
        self.surface_id = instance_id.to_string();
        self.settings_namespace = instance_id.to_string();
        let settings_state = resolve_frontend_module_settings_with_props(
            &self.settings_namespace,
            self.settings.namespace(&self.settings_namespace),
            &self.compiled.manifest,
            self.compiled.component.props.as_ref(),
        );
        mesh_core_config::log_settings_diagnostics("profile settings", &settings_state.diagnostics);
        self.settings_json = settings_state.effective;
        self.settings_diagnostics = settings_state.diagnostics;
        self.surface_layout = settings_state.layout;
        self.visible = self.surface_layout.visible_on_start;
        self.presentation_visible = self.visible;
        self.window_states.windowed = self.surface_layout.role.is_compositor_sized();
        self
    }

    /// Give an extra per-output instance of a root its own surface id. Call
    /// after [`Self::with_instance_id`]: the instance keeps reading the
    /// root's settings namespace.
    pub fn with_output_instance_surface_id(mut self, surface_id: &str) -> Self {
        self.surface_id = surface_id.to_string();
        self
    }

    pub fn with_effective_capabilities(
        mut self,
        effective_capabilities: Arc<HashMap<String, EffectiveCapabilities>>,
    ) -> Self {
        self.has_drag_source = effective_capabilities
            .values()
            .any(|grants| grants.granted_ids().any(|id| id == "shell.drag.send"));
        self.effective_capabilities = effective_capabilities;
        #[cfg(any(test, feature = "test-support"))]
        {
            self.test_capability_fallback = false;
        }
        self
    }

    pub fn adopt_frontend_catalog(&mut self, handle: FrontendCatalogHandle) {
        let snapshot = handle.snapshot();
        self.frontend_catalog_handle = handle;
        self.child_settings_cache.get_mut().clear();
        self.resolved_surface_shortcuts_cache.get_mut().take();
        self.frontend_catalog = snapshot.catalog;
        self.frontend_validation_graph = snapshot.validation_graph;
        self.frontend_catalog_version = snapshot.version;
        self.last_frontend_frame = None;
    }

    /// Retain requests produced between two completed frame publications. The
    /// requests are copied into the next immutable frame with the exact
    /// catalog/runtime revision that produced them, and returned to the
    /// existing shell request queue unchanged.
    pub(super) fn record_frontend_host_effects(
        &mut self,
        requests: Vec<CoreRequest>,
    ) -> Vec<CoreRequest> {
        let revision = self.current_frontend_effect_revision();
        self.pending_frontend_effects
            .extend_host_requests_at(requests.iter().cloned(), revision);
        requests
    }

    pub(super) fn current_frontend_effect_revision(&self) -> FrontendEffectRevision {
        let catalog = self.frontend_catalog_handle.snapshot();
        FrontendEffectRevision::new(
            catalog.version,
            self.runtime_generations.borrow().revision(),
        )
    }

    /// Publish all frontend outputs at one boundary. The mutable widget tree
    /// and runtime maps stay private; shell consumers receive only this
    /// immutable snapshot and cannot accidentally combine revisions from
    /// different phases.
    pub(super) fn publish_frontend_frame(&mut self) {
        let Some(tree) = self.last_frame_snapshot.clone() else {
            return;
        };
        let catalog = self.frontend_catalog_handle.snapshot();
        let observations = match self.service_observation_token() {
            Some(token) => match &self.published_observations {
                Some((published, summary)) if *published == token => summary.clone(),
                _ => {
                    let summary = self.service_observation_summary().unwrap_or_default();
                    self.published_observations = Some((token, summary.clone()));
                    summary
                }
            },
            None => self.service_observation_summary().unwrap_or_default(),
        };
        let child_surface_requests = self.child_surface_requests();
        let diagnostics = match self.diagnostics.as_ref() {
            Some(diagnostics) => {
                let generation = diagnostics.generation();
                match &self.published_diagnostics {
                    Some((published, issues)) if *published == generation => issues.clone(),
                    _ => {
                        let issues = diagnostics.issues();
                        self.published_diagnostics = Some((generation, issues.clone()));
                        issues
                    }
                }
            }
            None => Vec::new(),
        };
        let revisions = FrontendFrameRevisions::new(
            self.frame_revision,
            catalog.version,
            self.runtime_generations.borrow().revision(),
            tree.revision(),
            self.service_revision.get(),
        );
        let mut effects = std::mem::take(&mut self.pending_frontend_effects);
        // Host requests were already returned to the shell queue when emitted.
        // Runtime state can advance before the next paint (including while
        // creating nested runtimes). Keep only current requests in this frame's
        // snapshot instead of rejecting an entire mixed-revision batch.
        let discarded = effects.discard_stale(revisions.effect_revision());
        if discarded > 0 {
            tracing::debug!(
                component_id = %self.compiled.manifest.package.id,
                discarded,
                "omitting superseded frontend effects from frame snapshot"
            );
        }
        if let Err(error) = effects.bind_revision(revisions.effect_revision()) {
            tracing::warn!(
                component_id = %self.compiled.manifest.package.id,
                error = %error,
                "discarding stale frontend host effects before frame publication"
            );
            effects = FrontendFrameEffects::default();
        }
        let frame = match FrontendFrame::try_new(
            mesh_core_frontend_abi::EffectSource::new(
                self.compiled.manifest.package.id.clone(),
                Some(self.surface_id.clone()),
            ),
            revisions,
            Some(tree),
            FrontendServiceSnapshot::new(self.service_revision.get(), observations),
            FrontendInvalidation::new(self.frame_revision, self.invalidation_snapshot.clone()),
            diagnostics,
            effects,
            child_surface_requests,
            FrontendPaintMetadata::new(
                self.retained_display_list.generation(),
                self.last_present_damage_rects.clone(),
            ),
        ) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::error!(
                    component_id = %self.compiled.manifest.package.id,
                    error = %error,
                    "frontend frame publication rejected"
                );
                return;
            }
        };
        if let Some(previous) = self.last_frontend_frame.replace(frame) {
            crate::deferred_drop::defer_drop(previous);
        }
    }

    pub fn with_locale_snapshot(mut self, snapshot: Arc<LocaleSnapshot>) -> Self {
        self.locale = snapshot;
        self.i18n_translators.get_mut().clear();
        self
    }

    fn shared_i18n_translator(&self, module_id: &str) -> Arc<OwnedModuleTranslator> {
        #[cfg(test)]
        if self.disable_i18n_translator_cache {
            return Arc::new(self.locale.module_translator(module_id).owned());
        }
        let mut cache = self.i18n_translators.borrow_mut();
        if let Some(translator) = cache.get(module_id) {
            return Arc::clone(translator);
        }
        if cache.len() >= 128 {
            cache.clear();
        }
        let translator = Arc::new(self.locale.module_translator(module_id).owned());
        cache.insert(module_id.to_owned(), Arc::clone(&translator));
        translator
    }

    pub fn with_deferred_declared_icon_diagnostics(mut self) -> Self {
        self.defer_declared_icon_diagnostics = true;
        self
    }

    /// The declared-icon check skipped at mount, bound to the registry this
    /// module resolves against now. Host icon lookups can take hundreds of
    /// milliseconds, so callers run it off the shell thread.
    pub fn take_deferred_declared_icon_check(&mut self) -> Option<DeclaredIconCheck> {
        if !std::mem::take(&mut self.defer_declared_icon_diagnostics) {
            return None;
        }
        let requirements = &self.compiled.manifest.icon_requirements;
        if requirements.required.is_empty() && requirements.optional.is_empty() {
            return None;
        }
        Some(DeclaredIconCheck {
            lookup: mesh_core_icon::ModuleIconLookup::new(
                self.compiled.manifest.package.id.as_str(),
            ),
            required: requirements.required.clone(),
            optional: requirements.optional.clone(),
            diagnostics: self.diagnostics.clone()?,
        })
    }

    #[cfg(test)]
    pub(super) fn update_test_locale(&mut self, update: impl FnOnce(&mut LocaleEngine)) {
        let mut engine = LocaleEngine::from_snapshot(self.locale.clone());
        update(&mut engine);
        self.locale = engine.snapshot();
        self.i18n_translators.get_mut().clear();
    }

    pub(super) fn invalidate(&mut self, flags: ComponentDirtyFlags) {
        self.animation_only_dirty = false;
        self.next_frame_only_dirty = false;
        self.dirty_types |= flags;
        self.dirty = true;
        if invalidation_requires_pixel_repaint(flags) {
            self.surface_pixels_invalid = true;
        }
    }

    pub(super) fn invalidate_style_path(&mut self, flags: ComponentDirtyFlags) {
        self.animation_only_dirty = false;
        self.next_frame_only_dirty = false;
        self.dirty_types |= flags;
        self.style_only_dirty = true;
    }

    /// Whether live animations are holding their values right now, so a
    /// frame would repaint identical pixels.
    pub(super) fn animation_held(&self, now: Instant) -> bool {
        self.animation_hold.is_some_and(|(until, _)| now < until)
    }

    /// Raise the held animation's dirt once its hold has elapsed.
    pub(super) fn wake_due_animation_hold(&mut self, now: Instant) {
        if let Some((until, flags)) = self.animation_hold
            && until <= now
        {
            self.animation_hold = None;
            self.invalidate_animation_style_path(flags);
        }
    }

    pub(super) fn invalidate_animation_style_path(&mut self, flags: ComponentDirtyFlags) {
        let exclusively_animation = self.dirty_types.is_empty() || self.animation_only_dirty;
        self.next_frame_only_dirty = self.pending_dirt_is_next_frame_only();
        self.dirty_types |= flags;
        self.style_only_dirty = true;
        self.animation_only_dirty = exclusively_animation;
    }

    /// Schedule the next frame for a live smooth scroll or momentum tick. Like
    /// `invalidate_style_path`, but the dirt it adds does not ask the render
    /// loop for an immediate corrective pass, and it keeps the retained
    /// pixels: the display list damages exactly the scrolled viewports.
    pub(super) fn invalidate_scroll_tick(&mut self, flags: ComponentDirtyFlags) {
        let next_frame_only = self.pending_dirt_is_next_frame_only();
        self.invalidate_scroll(flags);
        self.style_only_dirty = true;
        self.next_frame_only_dirty = next_frame_only;
    }

    /// Mark a scroll offset change. Scroll damage is derived by the retained
    /// display list (scrolled viewports, moved entries, scrollbars), so unlike
    /// [`Self::invalidate`] this never forces a whole-surface pixel repaint.
    pub(super) fn invalidate_scroll(&mut self, flags: ComponentDirtyFlags) {
        self.animation_only_dirty = false;
        self.next_frame_only_dirty = false;
        self.dirty_types |= flags;
    }

    fn pending_dirt_is_next_frame_only(&self) -> bool {
        self.next_frame_only_dirty
            || (!self.dirty && !self.style_only_dirty && self.dirty_types.is_empty())
    }

    pub(super) fn invalidate_script_state(&mut self) {
        // Handler-driven state mutations can change any rendered value
        // (slider knob position, text content, icon names). Force a full
        // pixel-buffer repaint to bypass the selective-damage shortcut, which
        // can misjudge damage for content-only changes (e.g. drag-driven
        // continuous text and slider knob updates).
        self.surface_pixels_invalid = true;
        self.pending_service_template_nodes = None;
        self.pending_service_binding_readers.clear();
        self.invalidate(ComponentDirtyFlags::TREE_REBUILD);
    }

    /// Narrow script invalidation. Direct service-field updates may reuse clean
    /// static template subtrees; other callers evaluate the template normally.
    /// The retained tree and display list remain authoritative for sparse versus
    /// structural fallback and pixel damage.
    pub(super) fn invalidate_script_state_narrow(&mut self) {
        self.script_narrow_requires_template = true;
        self.invalidate(ComponentDirtyFlags::SCRIPT_NARROW);
    }

    /// A service update whose changed fields no evaluated template expression
    /// reads. Effects still run this frame; if they write nothing a template
    /// reads, `flush_reactive_effects` drops the template pass.
    pub(super) fn invalidate_unread_service_update(&mut self) {
        self.invalidate(ComponentDirtyFlags::SCRIPT_NARROW);
    }

    /// Whether the pending narrow template pass came only from service updates
    /// that no template reads and that no effect turned into a template write.
    pub(super) fn script_narrow_is_unread_service_update(&self) -> bool {
        self.dirty_types
            .contains(ComponentDirtyFlags::SCRIPT_NARROW)
            && !self.script_narrow_requires_template
            && self.pending_service_template_nodes.is_none()
            && self.pending_service_binding_readers.is_empty()
    }

    /// Drop the narrow template pass requested so effects would run, once
    /// `try_patch_template_writes` applied their writes or they wrote nothing a
    /// template reads.
    pub(super) fn drop_script_narrow_after_patch(&mut self) {
        self.dirty_types.remove(ComponentDirtyFlags::SCRIPT_NARROW);
        if self.dirty_types.is_empty() && !self.style_only_dirty {
            self.dirty = false;
        }
    }

    pub(super) fn invalidate_service_template_nodes(&mut self, nodes: HashSet<NodeId>) {
        self.pending_service_template_nodes
            .get_or_insert_with(HashSet::new)
            .extend(nodes);
        self.invalidate_script_state_narrow();
    }

    pub(super) fn invalidate_interaction_restyle(&mut self) {
        self.invalidate_style_path(ComponentDirtyFlags::INTERACTION_RESTYLE);
    }

    pub(super) fn invalidate_hover_change(&mut self, tooltip_may_change: bool) {
        if self.module_styles_have_hover_rules() {
            let mut flags = ComponentDirtyFlags::INTERACTION_RESTYLE;
            if !self
                .cached_layout_state_dependencies
                .contains(mesh_core_elements::PseudoState::Hovered)
            {
                flags.remove(ComponentDirtyFlags::LAYOUT);
            }
            self.invalidate_style_path(flags);
        } else if tooltip_may_change {
            self.invalidate_paint();
        }
    }

    /// An edit changes only the edited node's annotation inputs (its value,
    /// caret and selection), which the retained path re-projects, so typing
    /// does not rebuild the surface's tree.
    pub(super) fn invalidate_text_state(&mut self) {
        let flags = ComponentDirtyFlags::TEXT_RELAYOUT.difference(ComponentDirtyFlags::TEXT);
        self.invalidate_style_path(flags);
        self.surface_pixels_invalid |= invalidation_requires_pixel_repaint(flags);
    }

    /// Painted extents for pruning pointer hit tests, available only while
    /// the retained display list describes the live tree. Any pending change
    /// can move or add nodes the list has not seen.
    pub(super) fn painted_extents(&self) -> Option<PaintedBounds<'_>> {
        // Painted boxes lag the final layout that input targets while a
        // layout animation runs, so their extents cannot prune hit tests.
        let settled = self.child_input_offset.is_none()
            && self.layout_animator.is_idle()
            && !self.open_motions.moving()
            && !self.dirty
            && !self.style_only_dirty
            && !self.animation_only_dirty
            && !self.next_frame_only_dirty
            && self.dirty_types.is_empty()
            && self.frame_dirty.iter().next().is_none();
        settled.then_some(PaintedBounds(&self.retained_display_list))
    }

    pub(super) fn invalidate_paint(&mut self) {
        self.invalidate_style_path(ComponentDirtyFlags::PAINT);
    }

    pub(super) fn invalidate_surface_config(&mut self) {
        self.invalidate_style_path(ComponentDirtyFlags::SURFACE_CONFIG);
    }

    pub(super) fn should_update_surface_config_on_render(&self) -> bool {
        self.dirty_types
            .contains(ComponentDirtyFlags::SURFACE_CONFIG)
            || (self.dirty_types.is_empty() && (self.dirty || self.style_only_dirty))
    }

    pub(super) fn take_dirty_for_paint(
        &mut self,
    ) -> (bool, bool, ComponentDirtyFlags, ComponentDirtyFlags) {
        let legacy_dirty = self.dirty && self.dirty_types.is_empty();
        let legacy_style_only = self.style_only_dirty && self.dirty_types.is_empty();
        let flags = self.dirty_types;
        let requires_tree_rebuild = legacy_dirty || flags.requires_tree_rebuild();
        let can_use_retained_path =
            !requires_tree_rebuild && (legacy_style_only || !flags.is_empty());

        self.last_dirty_types = flags;
        self.dirty_types = ComponentDirtyFlags::empty();
        self.script_narrow_requires_template = false;
        self.dirty = false;
        self.style_only_dirty = false;
        self.next_frame_only_dirty = false;

        (
            requires_tree_rebuild,
            can_use_retained_path,
            flags,
            self.last_dirty_types,
        )
    }
}

fn style_rule_attribution_requested() -> bool {
    static REQUESTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REQUESTED.get_or_init(|| {
        std::env::var_os("MESH_PROFILE_STYLE_RULES").is_some_and(|value| value == "1")
    })
}

fn compiled_module_has_animatable_style_rules(compiled: &CompiledFrontendModule) -> bool {
    component_has_animatable_style_rules(&compiled.component)
        || compiled
            .all_local_components()
            .into_iter()
            .any(component_has_animatable_style_rules)
}

fn component_has_animatable_style_rules(component: &mesh_core_component::ComponentFile) -> bool {
    let Some(style) = &component.style else {
        return false;
    };
    !style.keyframes.is_empty()
        || style.rules.iter().any(|rule| {
            rule.declarations.iter().any(|declaration| {
                declaration.property == "transition"
                    || declaration.property.starts_with("transition-")
                    || declaration.property == "animation"
                    || declaration.property.starts_with("animation-")
            })
        })
}

#[cfg(test)]
mod animation_rule_detection_tests {
    use super::*;

    fn component(source: &str) -> mesh_core_component::ComponentFile {
        mesh_core_component::parse_component(source).expect("component parses")
    }

    #[test]
    fn detects_animatable_style_rules_from_declarations_and_keyframes() {
        let plain = component(
            r#"
<template><box class="panel" /></template>
<style>.panel { color: #fff; }</style>
"#,
        );
        assert!(!component_has_animatable_style_rules(&plain));

        let transition = component(
            r#"
<template><box class="panel" /></template>
<style>.panel { transition: opacity 120ms ease; }</style>
"#,
        );
        assert!(component_has_animatable_style_rules(&transition));

        let animation = component(
            r#"
<template><box class="panel" /></template>
<style>.panel { animation-name: pulse; }</style>
"#,
        );
        assert!(component_has_animatable_style_rules(&animation));

        let keyframes = component(
            r#"
<template><box class="panel" /></template>
<style>
@keyframes pulse {
  0% { opacity: 0; }
  100% { opacity: 1; }
}
</style>
"#,
        );
        assert!(component_has_animatable_style_rules(&keyframes));
    }
}

fn invalidation_requires_pixel_repaint(flags: ComponentDirtyFlags) -> bool {
    // Accessibility and metrics changes update metadata/measurements but do not
    // change the rendered pixels, so they are excluded from the repaint gate.
    flags.intersects(
        ComponentDirtyFlags::STATE
            | ComponentDirtyFlags::STYLE
            | ComponentDirtyFlags::LAYOUT
            | ComponentDirtyFlags::PAINT
            | ComponentDirtyFlags::TEXT,
    )
}

#[cfg(test)]
fn tracked_service_fields_changed(
    previous: Option<&serde_json::Value>,
    next: &serde_json::Value,
    tracked_fields: &HashSet<String>,
) -> bool {
    tracked_fields.iter().any(|field| {
        let previous_value = previous.and_then(|value| value.get(field));
        let next_value = next.get(field);
        previous_value != next_value
    })
}

/// Which element metric host tables a module can observe. Substring matches over
/// raw script/expression sources are intentionally conservative: a false
/// positive only re-enables publication, never breaks a consumer.
fn element_metric_usage(compiled: &CompiledFrontendModule) -> ElementMetricUsage {
    let mut usage =
        component_element_metric_usage(&compiled.component.script, &compiled.component.template);
    for component in compiled.all_local_components() {
        let component_usage =
            component_element_metric_usage(&component.script, &component.template);
        usage.elements |= component_usage.elements;
        usage.refs |= component_usage.refs;
    }
    usage
}

fn component_element_metric_usage(
    script: &Option<mesh_core_component::ScriptBlock>,
    template: &Option<mesh_core_component::template::TemplateBlock>,
) -> ElementMetricUsage {
    let mut usage = ElementMetricUsage::default();
    if let Some(script) = script {
        usage.elements |= source_uses_element_metrics_table(&script.source, "elements");
        usage.refs |= source_uses_element_metrics_table(&script.source, "refs");
    }
    let template_usage = template_element_metric_usage(template);
    usage.elements |= template_usage.elements;
    usage.refs |= template_usage.refs;
    usage.refs |= template_declares_element_refs(template) || template_uses_bind_this(template);
    usage
}

fn source_uses_element_metrics_table(source: &str, table: &str) -> bool {
    match table {
        "elements" => source.contains("elements.") || source.contains("elements["),
        // The table itself can be handed to a library function.
        "refs" => source.match_indices("refs").any(|(start, name)| {
            let identifier = |ch: char| ch.is_alphanumeric() || ch == '_';
            !source[..start].ends_with(identifier)
                && !source[start + name.len()..].starts_with(identifier)
        }),
        _ => false,
    }
}

fn template_element_metric_usage(
    template: &Option<mesh_core_component::template::TemplateBlock>,
) -> ElementMetricUsage {
    template
        .as_ref()
        .map_or_else(ElementMetricUsage::default, |template| {
            nodes_element_metric_usage(&template.root)
        })
}

fn nodes_element_metric_usage(nodes: &[TemplateNode]) -> ElementMetricUsage {
    let mut usage = ElementMetricUsage::default();
    for node in nodes {
        let node_usage = match node {
            TemplateNode::Element(element) => {
                let mut usage = attributes_element_metric_usage(&element.attributes);
                let child_usage = nodes_element_metric_usage(&element.children);
                usage.elements |= child_usage.elements;
                usage.refs |= child_usage.refs;
                usage
            }
            TemplateNode::Component(component) => {
                let mut usage = attributes_element_metric_usage(&component.props);
                let child_usage = nodes_element_metric_usage(&component.children);
                usage.elements |= child_usage.elements;
                usage.refs |= child_usage.refs;
                usage
            }
            TemplateNode::If(if_node) => {
                let mut usage = nodes_element_metric_usage(&if_node.then_children);
                let else_usage = nodes_element_metric_usage(&if_node.else_children);
                usage.elements |= else_usage.elements;
                usage.refs |= else_usage.refs;
                usage
            }
            TemplateNode::For(for_node) => nodes_element_metric_usage(&for_node.children),
            TemplateNode::Text(text) => string_element_metric_usage(&text.content),
            TemplateNode::Expr(expr) => string_element_metric_usage(&expr.expression),
            TemplateNode::Slot(slot) => nodes_element_metric_usage(&slot.children),
        };
        usage.elements |= node_usage.elements;
        usage.refs |= node_usage.refs;
    }
    usage
}

fn attributes_element_metric_usage(
    attributes: &[mesh_core_component::template::Attribute],
) -> ElementMetricUsage {
    let mut usage = ElementMetricUsage::default();
    for attribute in attributes {
        let attribute_usage = attribute_value_element_metric_usage(&attribute.value);
        usage.elements |= attribute_usage.elements;
        usage.refs |= attribute_usage.refs;
    }
    usage
}

fn attribute_value_element_metric_usage(value: &AttributeValue) -> ElementMetricUsage {
    match value {
        AttributeValue::Static(value)
        | AttributeValue::Binding(value)
        | AttributeValue::TwoWayBinding(value)
        | AttributeValue::InstanceBinding(value)
        | AttributeValue::EventHandler(value) => string_element_metric_usage(value),
        AttributeValue::EventHandlerExpression { source, .. } => {
            string_element_metric_usage(source)
        }
        AttributeValue::EventHandlerCall { handler, args } => {
            let mut usage = string_element_metric_usage(handler);
            for arg in args {
                let arg_usage = string_element_metric_usage(arg);
                usage.elements |= arg_usage.elements;
                usage.refs |= arg_usage.refs;
            }
            usage
        }
    }
}

fn string_element_metric_usage(value: &str) -> ElementMetricUsage {
    ElementMetricUsage {
        elements: source_uses_element_metrics_table(value, "elements"),
        refs: source_uses_element_metrics_table(value, "refs"),
    }
}

fn template_declares_element_refs(
    template: &Option<mesh_core_component::template::TemplateBlock>,
) -> bool {
    template
        .as_ref()
        .is_some_and(|template| nodes_declare_element_refs(&template.root))
}

fn nodes_declare_element_refs(nodes: &[TemplateNode]) -> bool {
    nodes.iter().any(|node| match node {
        TemplateNode::Element(element) => {
            element
                .attributes
                .iter()
                .any(|attribute| matches!(attribute.name.as_str(), "ref" | "id"))
                || nodes_declare_element_refs(&element.children)
        }
        TemplateNode::Component(component) => {
            component
                .props
                .iter()
                .any(|attribute| matches!(attribute.name.as_str(), "ref" | "id"))
                || nodes_declare_element_refs(&component.children)
        }
        TemplateNode::If(if_node) => {
            nodes_declare_element_refs(&if_node.then_children)
                || nodes_declare_element_refs(&if_node.else_children)
        }
        TemplateNode::For(for_node) => nodes_declare_element_refs(&for_node.children),
        TemplateNode::Slot(slot) => nodes_declare_element_refs(&slot.children),
        TemplateNode::Text(_) | TemplateNode::Expr(_) => false,
    })
}

fn template_uses_bind_this(
    template: &Option<mesh_core_component::template::TemplateBlock>,
) -> bool {
    template
        .as_ref()
        .is_some_and(|template| nodes_use_bind_this(&template.root))
}

fn nodes_use_bind_this(nodes: &[TemplateNode]) -> bool {
    nodes.iter().any(|node| match node {
        TemplateNode::Element(element) => {
            element
                .attributes
                .iter()
                .any(|attribute| matches!(attribute.value, AttributeValue::InstanceBinding(_)))
                || nodes_use_bind_this(&element.children)
        }
        TemplateNode::Component(component) => {
            component
                .props
                .iter()
                .any(|attribute| matches!(attribute.value, AttributeValue::InstanceBinding(_)))
                || nodes_use_bind_this(&component.children)
        }
        TemplateNode::If(if_node) => {
            nodes_use_bind_this(&if_node.then_children)
                || nodes_use_bind_this(&if_node.else_children)
        }
        TemplateNode::For(for_node) => nodes_use_bind_this(&for_node.children),
        TemplateNode::Slot(slot) => nodes_use_bind_this(&slot.children),
        TemplateNode::Text(_) | TemplateNode::Expr(_) => false,
    })
}

fn service_payload_cache_capacity(manifest: &mesh_core_module::Manifest) -> usize {
    manifest
        .capabilities
        .required
        .iter()
        .chain(manifest.capabilities.optional.iter())
        .filter(|capability| capability_caches_service_payload(capability))
        .count()
}

fn capability_caches_service_payload(capability: &str) -> bool {
    capability == "theme.read"
        || capability == "locale.read"
        || capability
            .strip_prefix("service.")
            .and_then(|capability| capability.strip_suffix(".read"))
            .is_some_and(|service| !service.is_empty())
}

/// Service names this surface may read: everything its manifest (and the
/// manifests of the component modules it embeds) declares through interface
/// dependencies or read capabilities. Runtime field tracking only knows what
/// has already been read, so this is what keeps the payload cache warm for
/// runtimes that do not exist yet.
fn declared_service_names(
    compiled: &CompiledFrontendModule,
    frontend_catalog: &FrontendCatalog,
) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut collect = |manifest: &mesh_core_module::Manifest| {
        for dependency in &manifest.dependencies.interfaces {
            names.insert(
                crate::service::service_name_from_interface(&dependency.name).to_string(),
            );
        }
        for capability in manifest
            .capabilities
            .required
            .iter()
            .chain(manifest.capabilities.optional.iter())
            .filter(|capability| capability_caches_service_payload(capability))
        {
            let service = match capability.as_str() {
                "theme.read" => "theme",
                "locale.read" => "locale",
                other => other
                    .strip_prefix("service.")
                    .and_then(|other| other.strip_suffix(".read"))
                    .unwrap_or_default(),
            };
            if !service.is_empty() {
                names.insert(service.to_string());
            }
        }
    };

    // Embedded modules and contributions placed into hosted slots (including
    // profile `nodeSlots` placements) run inside this surface, so their
    // declarations count too, transitively.
    let mut visited: HashSet<*const CompiledFrontendModule> = HashSet::new();
    let mut pending: Vec<&CompiledFrontendModule> = vec![compiled];
    while let Some(module) = pending.pop() {
        if !visited.insert(module as *const CompiledFrontendModule) {
            continue;
        }
        collect(&module.manifest);
        for module_id in module.imported_module_ids() {
            if let Some(entry) = frontend_catalog.modules.get(module_id) {
                pending.push(&entry.compiled);
            }
        }
        for point in module.manifest.hosted_extension_points.keys() {
            for contribution in frontend_catalog
                .extension_point_contributions_for(&module.manifest.package.id, point)
            {
                if let Some(entry) = frontend_catalog
                    .contribution_entry(&contribution.source_module_id, &contribution.contribution_id)
                {
                    pending.push(entry);
                }
            }
        }
    }
    names
}

pub(super) fn json_field_diff(
    service: &str,
    previous: &serde_json::Value,
    next: &serde_json::Value,
) -> Vec<(String, String)> {
    let mut changed = Vec::new();
    let prev_obj = match previous.as_object() {
        Some(o) => o,
        None => return changed,
    };
    let next_obj = match next.as_object() {
        Some(o) => o,
        None => return changed,
    };
    for (key, val) in next_obj {
        match prev_obj.get(key) {
            Some(prev_val) if prev_val == val => {}
            _ => {
                changed.push((service.to_string(), key.clone()));
            }
        }
    }
    for key in prev_obj.keys() {
        if !next_obj.contains_key(key) {
            changed.push((service.to_string(), key.clone()));
        }
    }
    changed
}

#[cfg(any(test, feature = "test-support"))]
fn grant_capabilities_from_manifest(
    manifest: &mesh_core_module::Manifest,
) -> mesh_core_capability::CapabilitySet {
    use mesh_core_capability::CapabilitySet;

    CapabilitySet::from_ids(
        manifest
            .capabilities
            .required
            .iter()
            .chain(manifest.capabilities.optional.iter())
            .cloned(),
    )
}

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;

fn manifest_mtime(module_dir: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(module_dir.join("module.json"))
        .and_then(|metadata| metadata.modified())
        .ok()
}

/// `module.json` parsed and serialized, as the module graph compares it.
fn manifest_identity(module_dir: &std::path::Path) -> Option<serde_json::Value> {
    mesh_core_module::package::ModuleManifest::from_path(&module_dir.join("module.json"))
        .ok()
        .and_then(|manifest| serde_json::to_value(manifest).ok())
}

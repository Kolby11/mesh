use super::*;
use crate::component::TextPreeditState;
use mesh_core_elements::Prop;

pub(in crate::component) fn input_accepts_char(node: &WidgetNode, ch: char) -> bool {
    if ch.is_control() {
        return false;
    }

    match node.attributes.get(Prop::Type).map(|value| value.as_str()) {
        Some("number") => ch.is_ascii_digit() || matches!(ch, '.' | '-'),
        _ => true,
    }
}

pub(in crate::component) fn scoped_ref_target(instance_key: &str, name: &str) -> String {
    format!("{instance_key}\u{0}{name}")
}

/// Which module or component instance a set of element metrics is collected for.
#[derive(Clone, Copy)]
pub(in crate::component) enum MetricReader<'a> {
    /// The surface's own module. It composed the surface, so it sees every
    /// element, but not the text of another module's masked input.
    Surface {
        module: &'a str,
        instance_key: &'a str,
    },
    /// A specific component instance: only its own elements.
    Instance {
        module: &'a str,
        instance_key: &'a str,
    },
}

impl MetricReader<'_> {
    fn owns(self, node: &WidgetNode, effective_instance: &str) -> bool {
        match self {
            Self::Surface { module, .. } => node.module_id().is_none_or(|owner| owner == module),
            Self::Instance {
                module,
                instance_key,
            } => node.module_id() == Some(module) && effective_instance == instance_key,
        }
    }
}

fn remove_value(snapshot: &mut serde_json::Value) {
    snapshot["value"] = serde_json::Value::String(String::new());
    if let Some(attributes) = snapshot["attributes"].as_object_mut() {
        attributes.remove("value");
    }
}

pub(in crate::component) fn collect_element_metrics(
    reader: MetricReader<'_>,
    node: &WidgetNode,
    current_instance: &str,
    offset_x: f32,
    offset_y: f32,
    collect_elements: bool,
    collect_refs: bool,
    elements: &mut serde_json::Map<String, serde_json::Value>,
    refs: &mut serde_json::Map<String, serde_json::Value>,
    ref_keys: &mut HashMap<String, String>,
    published: &mut HashMap<NodeId, u64>,
) {
    let subtree_instance = node.memo_instance().unwrap_or(current_instance);
    let effective_instance = node
        .template_bindings()
        .map_or(subtree_instance, |bindings| bindings.instance_key.as_ref());
    let owned = reader.owns(node, effective_instance);
    let visible = owned || matches!(reader, MetricReader::Surface { .. });
    let (publish_elements, publish_refs) = (collect_elements && visible, collect_refs && visible);
    let node_key = node.mesh_key();
    let id = publish_refs
        .then(|| node.attributes.get(Prop::Id).map(String::as_str))
        .flatten();
    let reference = publish_refs
        .then(|| node.attributes.get(Prop::Ref).map(String::as_str))
        .flatten();
    let binding = publish_refs.then(|| node.bind_this()).flatten();
    let publishes_element = publish_elements && node_key.is_some();
    let publishes_ref = id.is_some() || reference.is_some() || binding.is_some();

    if publishes_element || publishes_ref {
        published.insert(node.id, element_metric_attributes_hash(node));
    }
    let mut metrics = (publishes_element || publishes_ref)
        .then(|| element_snapshot_json(node, offset_x, offset_y));
    if !owned && node.is_masked_input() {
        metrics.iter_mut().for_each(remove_value);
    }
    let mut remaining_publications = usize::from(publishes_element)
        + usize::from(id.is_some())
        + usize::from(reference.is_some())
        + usize::from(binding.is_some());

    if publish_elements && let (Some(key), Some(_)) = (node_key, metrics.as_ref()) {
        elements.insert(
            key.to_owned(),
            clone_or_take_last_metric(&mut metrics, &mut remaining_publications),
        );
    }
    // Map each `refs.<name>` to the node's runtime key so imperative element
    // actions (focus/blur/…) can resolve a name back to the live widget node.
    // Record both the instance-scoped key and (as a first-writer-wins fallback)
    // the unscoped name so sibling instances never collide.
    if publish_refs && metrics.is_some() {
        let mut insert_ref = |name: &str, value: serde_json::Value| {
            refs.insert(name.to_owned(), value);
            if let Some(key) = node_key {
                match reader {
                    MetricReader::Surface { instance_key, .. } => {
                        ref_keys
                            .entry(scoped_ref_target(instance_key, name))
                            .or_insert_with(|| key.to_owned());
                    }
                    MetricReader::Instance { instance_key, .. } => {
                        ref_keys.insert(scoped_ref_target(instance_key, name), key.to_owned());
                    }
                }
            }
        };
        if let Some(id) = id {
            let value = clone_or_take_last_metric(&mut metrics, &mut remaining_publications);
            insert_ref(id, value);
        }
        if let Some(reference) = reference {
            let value = clone_or_take_last_metric(&mut metrics, &mut remaining_publications);
            insert_ref(reference, value);
        }
        if let Some(binding) = binding {
            let value = clone_or_take_last_metric(&mut metrics, &mut remaining_publications);
            insert_ref(binding, value);
        }
    }

    let scroll = node.resolved_scroll_metrics();
    let scroll_x = scroll.x;
    let scroll_y = scroll.y;
    let child_offset_x = offset_x - scroll_x;
    let child_offset_y = offset_y - scroll_y;
    for child in &node.children {
        collect_element_metrics(
            reader,
            child,
            subtree_instance,
            child_offset_x,
            child_offset_y,
            collect_elements,
            collect_refs,
            elements,
            refs,
            ref_keys,
            published,
        );
    }
}

/// Hash of the inputs an element snapshot takes from the node besides its
/// geometry, scroll metrics and interaction state: its attributes and
/// `bind:this` name. A node's accessibility projection is not among them, so
/// an ancestor whose accessible name follows a descendant's text keeps its
/// snapshot.
pub(in crate::component) fn element_metric_attributes_hash(node: &WidgetNode) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (key, value) in &node.attributes {
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    node.bind_this().hash(&mut hasher);
    hasher.finish()
}

pub(super) fn clone_or_take_last_metric(
    metrics: &mut Option<serde_json::Value>,
    remaining_publications: &mut usize,
) -> serde_json::Value {
    debug_assert!(*remaining_publications > 0);
    *remaining_publications -= 1;
    if *remaining_publications == 0 {
        metrics.take().expect("metric exists for final publication")
    } else {
        metrics
            .as_ref()
            .expect("metric exists for shared publication")
            .clone()
    }
}

pub(in crate::component) struct RuntimeAnnotationContext<'a> {
    pub(in crate::component) changed: HashSet<NodeId>,
    retained: bool,
    pub(super) focused_id: Option<NodeId>,
    pub(super) focus_visible_id: Option<NodeId>,
    /// A combobox's active option: it shows focus without holding it.
    pub(super) active_descendant_id: Option<NodeId>,
    pub(super) hovered_ids: HashSet<NodeId>,
    pub(super) active_id: Option<NodeId>,
    pub(super) active_slider_id: Option<NodeId>,
    pub(super) input_cursors: Option<&'a HashMap<NodeId, usize>>,
    /// Where each input's selection starts, paired with `input_cursors`.
    pub(super) input_selection_anchors: Option<&'a HashMap<NodeId, usize>>,
    pub(super) input_values: &'a HashMap<NodeId, String>,
    /// The script-bound `value` each input last projected. A binding write
    /// that changes it replaces the typed text, as with a controlled input.
    pub(super) input_authored_values: Option<&'a mut HashMap<NodeId, String>>,
    /// Typed values replaced by binding writes during this annotation, for
    /// the caller to store back into its input state.
    pub(in crate::component) input_value_resets: Vec<(NodeId, String)>,
    pub(super) input_preedits: &'a HashMap<NodeId, TextPreeditState>,
    pub(super) slider_values: &'a mut HashMap<NodeId, f32>,
    pub(super) slider_script_values: &'a mut HashMap<NodeId, f32>,
    pub(super) checked_values: &'a HashMap<NodeId, bool>,
    pub(super) expanded_triggers: Option<&'a HashSet<NodeId>>,
    pub(super) scroll_offsets: &'a mut HashMap<NodeId, ScrollOffsetState>,
    pub(super) window: WindowSurfaceState,
    pub(super) promoted_windows: Option<&'a HashSet<String>>,
    pub(super) shortcuts: Option<&'a HashMap<String, Vec<String>>>,
}

impl<'a> RuntimeAnnotationContext<'a> {
    pub(in crate::component) fn with_input_authored_values(
        mut self,
        values: &'a mut HashMap<NodeId, String>,
    ) -> Self {
        self.input_authored_values = Some(values);
        self
    }

    pub(in crate::component) fn with_input_cursors(
        mut self,
        cursors: &'a HashMap<NodeId, usize>,
        selection_anchors: &'a HashMap<NodeId, usize>,
    ) -> Self {
        self.input_cursors = Some(cursors);
        self.input_selection_anchors = Some(selection_anchors);
        self
    }

    pub(in crate::component) fn new(
        focused_id: Option<NodeId>,
        focus_visible_id: Option<NodeId>,
        hovered_path: &'a [NodeId],
        active_id: Option<NodeId>,
        active_slider_id: Option<NodeId>,
        input_values: &'a HashMap<NodeId, String>,
        input_preedits: &'a HashMap<NodeId, TextPreeditState>,
        slider_values: &'a mut HashMap<NodeId, f32>,
        slider_script_values: &'a mut HashMap<NodeId, f32>,
        checked_values: &'a HashMap<NodeId, bool>,
        scroll_offsets: &'a mut HashMap<NodeId, ScrollOffsetState>,
    ) -> Self {
        Self {
            changed: HashSet::new(),
            retained: false,
            focused_id,
            focus_visible_id,
            active_descendant_id: None,
            hovered_ids: hovered_path.iter().copied().collect(),
            active_id,
            active_slider_id,
            input_cursors: None,
            input_selection_anchors: None,
            input_values,
            input_authored_values: None,
            input_value_resets: Vec::new(),
            input_preedits,
            slider_values,
            slider_script_values,
            checked_values,
            expanded_triggers: None,
            scroll_offsets,
            window: WindowSurfaceState::default(),
            shortcuts: None,
            promoted_windows: None,
        }
    }

    pub(in crate::component) fn with_retained_tree(mut self, retained: bool) -> Self {
        self.retained = retained;
        self
    }

    pub(in crate::component) fn with_promoted_windows(
        mut self,
        keys: &'a HashSet<String>,
    ) -> Self {
        self.promoted_windows = Some(keys);
        self
    }

    pub(in crate::component) fn with_active_descendant(mut self, id: Option<NodeId>) -> Self {
        self.active_descendant_id = id;
        self
    }

    pub(in crate::component) fn with_expanded_triggers(
        mut self,
        ids: &'a HashSet<NodeId>,
    ) -> Self {
        self.expanded_triggers = Some(ids);
        self
    }

    pub(in crate::component) fn with_shortcuts(
        mut self,
        shortcuts: Option<&'a HashMap<String, Vec<String>>>,
    ) -> Self {
        self.shortcuts = shortcuts;
        self
    }

    /// Ambient toplevel state for this surface, projected onto every annotated
    /// node so `:windowed`, `:fullscreen` and friends are reachable from any
    /// selector. Popups and layer surfaces that were never promoted leave it at
    /// the default (all false).
    pub(in crate::component) fn with_window_state(
        mut self,
        window: WindowSurfaceState,
    ) -> Self {
        self.window = window;
        self
    }
}

fn clamp_preedit_cursor(text: &str, cursor: i32) -> usize {
    let cursor = usize::try_from(cursor).unwrap_or(0).min(text.len());
    (0..=cursor)
        .rev()
        .find(|offset| text.is_char_boundary(*offset))
        .unwrap_or(0)
}

fn compose_input_value(
    value: &str,
    preedit: Option<&TextPreeditState>,
) -> (String, Option<mesh_core_elements::InputPreedit>) {
    let Some(preedit) = preedit.filter(|preedit| !preedit.text.is_empty()) else {
        return (value.to_owned(), None);
    };
    let insert_at = preedit.insert_at.min(value.len());
    let insert_at = value
        .is_char_boundary(insert_at)
        .then_some(insert_at)
        .unwrap_or(value.len());
    let preedit_end = insert_at + preedit.text.len();
    let mut composed = String::with_capacity(value.len() + preedit.text.len());
    composed.push_str(&value[..insert_at]);
    composed.push_str(&preedit.text);
    composed.push_str(&value[insert_at..]);
    let cursor_begin = insert_at + clamp_preedit_cursor(&preedit.text, preedit.cursor_begin);
    let cursor_end = insert_at + clamp_preedit_cursor(&preedit.text, preedit.cursor_end);
    (
        composed,
        Some(mesh_core_elements::InputPreedit {
            start: insert_at,
            end: preedit_end,
            cursor_begin,
            cursor_end,
        }),
    )
}

pub(in crate::component) fn annotate_runtime_tree(
    node: &mut WidgetNode,
    key: String,
    context: &mut RuntimeAnnotationContext<'_>,
) {
    let node_id = stable_runtime_node_id(&key);
    let mut key = key;
    annotate_runtime_tree_inner(node, &mut key, node_id, context, false);
}

pub(in crate::component) fn annotate_runtime_and_overflow_tree(
    node: &mut WidgetNode,
    key: String,
    context: &mut RuntimeAnnotationContext<'_>,
) {
    let node_id = stable_runtime_node_id(&key);
    let mut key = key;
    annotate_runtime_tree_inner(node, &mut key, node_id, context, true);
}

pub(super) fn annotate_runtime_tree_inner(
    node: &mut WidgetNode,
    key: &mut String,
    node_id: NodeId,
    context: &mut RuntimeAnnotationContext<'_>,
    annotate_overflow: bool,
) -> Option<mesh_core_interaction::ContentBounds> {
    mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::Annotation);
    if needs_projection(node, key, node_id, context) {
        if context.retained {
            context.changed.insert(node_id);
        }
        project_runtime_node(node, key, node_id, context);
    }

    let previous_scroll = node.scroll_metrics;
    let offset = context
        .scroll_offsets
        .get(&node_id)
        .copied()
        .unwrap_or_default();
    let scroll = node.scroll_metrics.get_or_insert_default();
    scroll.x = offset.x;
    scroll.y = offset.y;

    let mut children_bounds: Option<mesh_core_interaction::ContentBounds> = None;
    for (index, child) in node.children.iter_mut().enumerate() {
        let previous_len = key.len();
        {
            use std::fmt::Write as _;
            if let Some(loop_identity) = child.loop_identity() {
                key.push_str("/@loop:");
                push_key_segment_escaped(key, loop_identity);
            } else {
                let _ = write!(key, "/{index}");
            }
        }
        let child_id = if child.loop_identity().is_some() {
            stable_runtime_node_id(key)
        } else {
            child_runtime_node_id(node_id, index)
        };
        let child_bounds =
            annotate_runtime_tree_inner(child, key, child_id, context, annotate_overflow);
        if let Some(next) = child_bounds {
            children_bounds = Some(match children_bounds {
                Some(current) => (
                    current.0.min(next.0),
                    current.1.min(next.1),
                    current.2.max(next.2),
                    current.3.max(next.3),
                ),
                None => next,
            });
        }
        key.truncate(previous_len);
    }

    let bounds = if annotate_overflow {
        mesh_core_interaction::annotate_overflow_node(node, context.scroll_offsets, children_bounds)
    } else {
        None
    };
    if context.retained && previous_scroll != node.scroll_metrics {
        context.changed.insert(node.id);
    }
    if !context.retained {
        node.validate_finalized_subtree();
    }
    bounds
}

/// A retained node already has its stable key and authored projection. Only
/// interaction transitions and widgets with mutable values need the projection
/// again; overflow remains a geometry pass.
fn needs_projection(
    node: &WidgetNode,
    key: &str,
    node_id: NodeId,
    context: &RuntimeAnnotationContext<'_>,
) -> bool {
    !context.retained
        || node.state.contains(NodeState::FOCUSED) != (context.focused_id == Some(node_id))
        || node.state.contains(NodeState::FOCUS_VISIBLE)
            != (context.focus_visible_id == Some(node_id)
                || context.active_descendant_id == Some(node_id)
                || (context.focus_visible_id.is_none()
                    && context.focused_id == Some(node_id)
                    && node.tag == "input"))
        || node.state.contains(NodeState::HOVERED) != context.hovered_ids.contains(&node_id)
        || node.state.contains(NodeState::ACTIVE) != (context.active_id == Some(node_id))
        || node.state.window() != context.window
        || matches!(node.tag.as_str(), "input" | "slider")
        || context.checked_values.contains_key(&node_id)
        || (node.state.contains(NodeState::EXPANDED)
            || context
                .expanded_triggers
                .is_some_and(|ids| ids.contains(&node_id)))
        || context.input_values.contains_key(&node_id)
        || node.attributes.contains_key(Prop::Keybind)
        || context
            .promoted_windows
            .is_some_and(|keys| keys.contains(key))
}

fn project_runtime_node(
    node: &mut WidgetNode,
    key: &str,
    node_id: NodeId,
    context: &mut RuntimeAnnotationContext<'_>,
) {
    node.id = node_id;
    if node.mesh_key() != Some(key) {
        node.set_mesh_key(key.to_owned());
    }
    if let Some(shortcuts) = context.shortcuts {
        super::super::input::annotate_node_by_keybind(node, shortcuts);
    }
    if context
        .promoted_windows
        .is_some_and(|keys| keys.contains(key))
    {
        node.attributes.insert(Prop::Hidden, "true".into());
        node.mark_promoted_window();
    }

    let authored = node.authored_payload();
    let authored_state = mesh_core_elements::authored_element_state(&authored.attributes);
    let is_input = authored.tag == "input";
    let is_slider = authored.tag == "slider";
    let is_switch_or_checkbox = matches!(authored.tag.as_str(), "switch" | "checkbox");
    let authored_value = authored.attributes.get(Prop::Value).cloned();
    let source_tag = authored
        .attributes
        .get(Prop::DataMeshElement)
        .map(String::as_str)
        .unwrap_or(authored.tag.as_str());
    let checkable_choice = matches!(source_tag, "switch" | "checkbox" | "radio" | "option");
    let selects_choice = matches!(source_tag, "radio" | "option");
    let selectable_group = matches!(source_tag, "select" | "radio-group");
    let trace_tag = context
        .hovered_ids
        .contains(&node_id)
        .then(|| authored.tag.clone());
    let checked = context
        .checked_values
        .get(&node_id)
        .copied()
        .or(Some(
            mesh_core_elements::PseudoState::Checked.value(authored_state),
        ))
        .unwrap_or(false);

    let mut state = authored_state;
    state.set(NodeState::FOCUSED, context.focused_id == Some(node_id));
    state.set(
        NodeState::FOCUS_VISIBLE,
        context.focus_visible_id == Some(node_id)
            || context.active_descendant_id == Some(node_id)
            || (context.focus_visible_id.is_none()
                && context.focused_id == Some(node_id)
                && is_input),
    );
    state.set(NodeState::HOVERED, context.hovered_ids.contains(&node_id));
    state.set(NodeState::ACTIVE, context.active_id == Some(node_id));
    state.set_window(context.window);
    node.state = state;
    // Runtime widget state is authoritative over the authored fallback.
    mesh_core_elements::PseudoState::Checked.set_value(&mut node.state, checked);
    if context
        .expanded_triggers
        .is_some_and(|ids| ids.contains(&node_id))
    {
        node.state.set(NodeState::EXPANDED, true);
    }
    if node.state.contains(NodeState::HOVERED) {
        tracing::trace!(
            "[hover] annotate: key={key} tag={} set hovered=true",
            trace_tag.as_deref().unwrap_or_default()
        );
    }

    // Compatibility projection for callers inspecting the live node. Semantic
    // snapshots derive focus from `node.state`, so this is not authoritative.
    node.accessibility.focused = node.state.contains(NodeState::FOCUSED);

    if is_input {
        let typed = context.input_values.get(&node_id);
        let value_is_bound = node.template_bindings().is_some_and(|bindings| {
            bindings
                .attributes
                .iter()
                .any(|(name, _)| name.as_str() == "value")
        });
        let projected_values = context
            .input_authored_values
            .as_deref_mut()
            .filter(|_| value_is_bound);
        let rebound = match (&authored_value, projected_values) {
            (Some(authored), Some(projected)) => {
                let previous = projected.insert(node_id, authored.clone());
                previous.is_some_and(|previous| previous != *authored)
                    && typed.is_some_and(|typed| typed != authored)
            }
            _ => false,
        };
        let value = if rebound {
            let authored = authored_value.clone().unwrap_or_default();
            context.input_value_resets.push((node_id, authored.clone()));
            authored
        } else {
            typed.cloned().or(authored_value.clone()).unwrap_or_default()
        };
        let preedit = (context.focused_id == Some(node_id))
            .then(|| context.input_preedits.get(&node_id))
            .flatten();
        let (value, preedit) = compose_input_value(&value, preedit);
        node.attributes.insert(Prop::Value, value);
        node.input_cursor = preedit.map(|preedit| preedit.cursor_end)
            .or_else(|| context.input_cursors.and_then(|cursors| cursors.get(&node_id).copied()));
        node.input_selection = match preedit {
            Some(preedit) => (preedit.cursor_begin != preedit.cursor_end)
                .then_some((preedit.cursor_begin, preedit.cursor_end)),
            None => node.input_cursor.and_then(|cursor| {
                let anchor = *context.input_selection_anchors?.get(&node_id)?;
                (anchor != cursor).then_some((anchor.min(cursor), anchor.max(cursor)))
            }),
        };
        node.input_preedit = preedit;
    } else if is_slider {
        annotate_slider_node(node, node_id, context);
    } else if is_switch_or_checkbox {
        node.attributes
            .insert(Prop::Checked, if checked { "true" } else { "false" }.into());
    }

    if checkable_choice {
        node.attributes
            .insert(Prop::Checked, if checked { "true" } else { "false" }.into());
        if selects_choice {
            node.attributes.insert(
                Prop::Selected,
                if checked { "true" } else { "false" }.into(),
            );
        }
        mesh_core_elements::PseudoState::Checked.set_value(&mut node.state, checked);
        mesh_core_elements::PseudoState::Selected.set_value(&mut node.state, checked);
        node.accessibility.state.checked = Some(checked);
        node.accessibility.state.selected = checked;
    }

    if selectable_group
        && let Some(value) = context
            .input_values
            .get(&node_id)
            .cloned()
            .or(authored_value)
    {
        node.attributes.insert(Prop::Value, value.clone());
        mesh_core_elements::PseudoState::Value.set_value(&mut node.state, true);
        node.accessibility.state.value = Some(value);
    }
}

pub(super) fn annotate_slider_node(
    node: &mut WidgetNode,
    node_id: NodeId,
    context: &mut RuntimeAnnotationContext<'_>,
) {
    let script_value = node
        .attributes
        .authored_text(Prop::Value)
        .and_then(|value| value.parse::<f32>().ok());
    // A provider can reject an edit without publishing another value. On
    // release, the binding is authoritative even when it did not change.
    if context.active_slider_id != Some(node_id)
        && context.slider_values.contains_key(&node_id)
        && script_value.is_some()
        && node.event_handlers.contains_key("release")
        && node.template_bindings().is_some_and(|bindings| {
            bindings
                .attributes
                .iter()
                .any(|(target, _)| target.prop() == Some(Prop::Value))
        })
    {
        context.slider_values.remove(&node_id);
        context.slider_script_values.remove(&node_id);
    }
    let value = resolved_slider_value(node_id, script_value, context);
    {
        use std::fmt::Write as _;
        let entry = if context.slider_values.contains_key(&node_id) {
            node.attributes.project_text(Prop::Value)
        } else {
            node.attributes
                .entry(Prop::Value)
                .or_insert_with(String::new)
        };
        entry.clear();
        let _ = write!(entry, "{:.2}", value);
    }
}

pub(super) fn resolved_slider_value(
    node_id: NodeId,
    script_value: Option<f32>,
    context: &mut RuntimeAnnotationContext<'_>,
) -> f32 {
    let preserved_value = context.slider_values.get(&node_id).copied();
    if context.active_slider_id == Some(node_id) {
        return preserved_value.or(script_value).unwrap_or(0.0);
    }

    if let Some(script_value) = script_value {
        match (
            preserved_value,
            context.slider_script_values.get(&node_id).copied(),
        ) {
            (Some(preserved), Some(previous_script)) if float_eq(script_value, previous_script) => {
                preserved
            }
            (Some(preserved), None) => preserved,
            (Some(_), Some(_)) => {
                context.slider_values.remove(&node_id);
                context.slider_script_values.remove(&node_id);
                script_value
            }
            (None, _) => script_value,
        }
    } else {
        preserved_value.unwrap_or(0.0)
    }
}

pub(super) fn float_eq(left: f32, right: f32) -> bool {
    (left - right).abs() <= f32::EPSILON
}

/// Every input of [`annotate_runtime_and_overflow_tree`] except scroll offsets,
/// captured after an annotation (slider values included, which annotation
/// itself settles). Stored only while the retained tree's overflow extents
/// are current; a frame that ran layout after annotating stores none. The next
/// retained frame projects only the nodes whose inputs differ; see
/// [`annotate_runtime_nodes`].
#[derive(Debug, PartialEq)]
pub(in crate::component) struct RuntimeAnnotationInputs {
    pub(in crate::component) focused_id: Option<NodeId>,
    pub(in crate::component) focus_visible_id: Option<NodeId>,
    pub(in crate::component) active_descendant_id: Option<NodeId>,
    pub(in crate::component) hovered_path: Vec<NodeId>,
    pub(in crate::component) active_id: Option<NodeId>,
    pub(in crate::component) active_slider_id: Option<NodeId>,
    pub(in crate::component) window: WindowSurfaceState,
    pub(in crate::component) promoted_windows: HashSet<String>,
    pub(in crate::component) input_values: HashMap<NodeId, String>,
    pub(in crate::component) input_preedits: HashMap<NodeId, TextPreeditState>,
    pub(in crate::component) input_cursors: HashMap<NodeId, usize>,
    pub(in crate::component) input_selection_anchors: HashMap<NodeId, usize>,
    pub(in crate::component) checked_values: HashMap<NodeId, bool>,
    pub(in crate::component) expanded_triggers: HashSet<NodeId>,
    pub(in crate::component) slider_values: HashMap<NodeId, f32>,
    pub(in crate::component) slider_script_values: HashMap<NodeId, f32>,
    pub(in crate::component) shortcuts_generation: Option<u64>,
}

/// Projects only `ids`, then writes every scroll container's clamped offset,
/// locating nodes through `snapshot`'s paths. The tree must retain the
/// snapshot's structure and the layout its overflow extents were measured
/// against, so this is what the full walk would produce for these inputs.
/// Returns `false` without mutating the tree when a path no longer matches.
pub(in crate::component) fn annotate_runtime_nodes(
    tree: &mut WidgetNode,
    snapshot: &mesh_core_elements::FrameSnapshot,
    ids: &HashSet<NodeId>,
    context: &mut RuntimeAnnotationContext<'_>,
) -> bool {
    let visit =
        || mesh_core_elements::frame_work::visit(mesh_core_elements::frame_work::Pass::Annotation);
    let Some(projected) = snapshot.live_paths(tree, ids, visit) else {
        return false;
    };
    let scroll_ids: Vec<NodeId> = context.scroll_offsets.keys().copied().collect();
    let Some(scrolled) = snapshot.live_paths(tree, &scroll_ids, visit) else {
        return false;
    };
    mesh_core_elements::for_each_node_at_paths_mut(tree, &projected, |_, node| {
        let Some(key) = node.mesh_key().map(str::to_owned) else {
            return;
        };
        let node_id = node.id;
        context.changed.insert(node_id);
        project_runtime_node(node, &key, node_id, context);
    });
    mesh_core_elements::for_each_node_at_paths_mut(tree, &scrolled, |_, node| {
        if (node.computed_style.overflow_x.is_scrollable()
            || node.computed_style.overflow_y.is_scrollable())
            && let Some(metrics) = node.scroll_metrics.as_mut()
        {
            let previous = *metrics;
            let offset = context.scroll_offsets.entry(node.id).or_default();
            offset.x = offset.x.clamp(0.0, metrics.max_x);
            offset.y = offset.y.clamp(0.0, metrics.max_y);
            metrics.x = offset.x;
            metrics.y = offset.y;
            if previous != *metrics {
                context.changed.insert(node.id);
            }
        }
    });
    true
}

/// Loop identities embed their own `/` (`"key"/child/fragment`) and authored
/// key values may contain `/` too, while every interaction path splits mesh
/// keys on `/` to rebuild node ids (`runtime_node_id_for_key`). Escaping keeps
/// the whole identity one segment, so hit-testing and annotation agree on the
/// id of a `{#for}`-generated node.
fn push_key_segment_escaped(key: &mut String, segment: &str) {
    for ch in segment.chars() {
        match ch {
            '%' => key.push_str("%25"),
            '/' => key.push_str("%2F"),
            _ => key.push(ch),
        }
    }
}

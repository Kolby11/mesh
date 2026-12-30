use super::*;
use mesh_core_elements::Prop;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

impl FrontendSurfaceComponent {
    /// On stable structure, text content and paint-only attributes may change
    /// without changing target eligibility, scope ownership or anchor references.
    pub(super) fn text_patch_preserves_interaction_targets(&self, tree: &WidgetNode) -> bool {
        let Some(snapshot) = &self.last_frame_snapshot else {
            return false;
        };
        let ids: HashSet<_> = self
            .frame_dirty
            .iter()
            .map(|(id, _)| id)
            .chain(self.patched_binding_nodes.iter().copied())
            .collect();
        if ids.is_empty() {
            return false;
        }
        let Some(nodes) = snapshot
            .live_nodes(tree, &ids, || {
                mesh_core_elements::frame_work::visit(
                    mesh_core_elements::frame_work::Pass::InteractionLookup,
                );
            })
            .filter(|nodes| nodes.len() == ids.len())
        else {
            return false;
        };
        nodes.into_iter().all(|(_, node)| {
            let Some(old) = snapshot.node_by_id(node.id) else {
                return false;
            };
            if old.tag() != node.tag
                || old.style() != &node.computed_style
                || old.state() != node.state
                || old.layout() != node.layout
            {
                return false;
            }
            let text_leaf = node.tag == "text" && node.children.is_empty();
            // Paint-only attributes, including shape geometry, clipping and
            // scroll offsets, move hit regions but cannot change which nodes
            // are targets or how focus scopes nest.
            let compared = |key: &mesh_core_elements::AttrKey| match key.prop() {
                Some(Prop::Content | Prop::Text) if text_leaf => false,
                Some(prop) => !(mesh_core_elements::ChangeClass::PAINT
                    | mesh_core_elements::ChangeClass::HIT)
                    .contains(prop.change_class()),
                None => true,
            };
            node.attributes
                .iter()
                .filter(|(key, _)| compared(key))
                .eq(old.attributes().iter().filter(|(key, _)| compared(key)))
        })
    }

    pub(super) fn prepare_interaction_frame(&mut self) {
        self.interaction_frame.prepare_for_paint(
            self.frame_revision.saturating_add(1),
            mesh_core_interaction::InteractionStateSnapshot::from_state(&self.interaction_state),
            mesh_core_scripting::clock::now(),
        );
    }

    pub(super) fn commit_interaction_delta(
        &mut self,
        transaction: mesh_core_interaction::InteractionTransaction,
    ) -> InteractionDelta {
        let delta = transaction.commit(&mut self.interaction_state);
        self.interaction_frame
            .record_interaction_delta(&delta, &self.interaction_state);
        if delta
            .dirty
            .contains(mesh_core_interaction::InteractionDirtyFlags::STYLE)
        {
            self.invalidate_interaction_restyle();
        }
        if delta
            .dirty
            .contains(mesh_core_interaction::InteractionDirtyFlags::PAINT)
        {
            self.invalidate_paint();
        }
        delta
    }

    pub(super) fn record_interaction_frame_dirty(
        &mut self,
        nodes: impl IntoIterator<Item = NodeId>,
        flags: mesh_core_interaction::InteractionDirtyFlags,
    ) {
        self.interaction_frame.record_dirty(nodes, flags);
    }

    pub(super) fn record_component_frame_dirty(&mut self, dirty_types: ComponentDirtyFlags) {
        let mut flags = mesh_core_interaction::InteractionDirtyFlags::empty();
        if dirty_types.intersects(ComponentDirtyFlags::STATE | ComponentDirtyFlags::STYLE) {
            flags = flags | mesh_core_interaction::InteractionDirtyFlags::STYLE;
        }
        if dirty_types.contains(ComponentDirtyFlags::LAYOUT) {
            flags = flags | mesh_core_interaction::InteractionDirtyFlags::LAYOUT;
        }
        if dirty_types.intersects(
            ComponentDirtyFlags::PAINT
                | ComponentDirtyFlags::METRICS
                | ComponentDirtyFlags::SURFACE_CONFIG,
        ) {
            flags = flags | mesh_core_interaction::InteractionDirtyFlags::PAINT;
        }
        if dirty_types.contains(ComponentDirtyFlags::ACCESSIBILITY) {
            flags = flags | mesh_core_interaction::InteractionDirtyFlags::ACCESSIBILITY;
        }
        self.record_interaction_frame_dirty([], flags);
    }

    pub(super) fn advance_interaction_frame(
        &mut self,
        phase: mesh_core_interaction::InteractionFramePhase,
    ) {
        if let Err(error) = self.interaction_frame.advance(phase) {
            tracing::warn!(
                surface = %self.id(),
                ?error,
                "interaction frame phase order recovered"
            );
        }
    }

    pub(super) fn publish_interaction_tree_snapshot(
        &mut self,
        snapshot: mesh_core_elements::FrameSnapshot,
    ) {
        if let Err(error) = self.interaction_frame.publish_tree_snapshot(snapshot) {
            tracing::warn!(
                surface = %self.id(),
                ?error,
                "interaction frame rejected tree snapshot"
            );
        }
    }

    pub(super) fn reconcile_interaction_state(&mut self, tree: &WidgetNode) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.reconcile(tree, self.last_frame_snapshot.as_ref());
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn stage_pointer_press(
        &mut self,
        pointer_id: NodeId,
        button: u32,
        focus_id: Option<NodeId>,
        focus_visible: bool,
    ) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.focus(focus_id, focus_visible);
        transaction.capture_pointer(Some(mesh_core_interaction::PressOrigin {
            node_id: pointer_id,
            button,
        }));
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn stage_scrollbar_press(
        &mut self,
        node_id: NodeId,
        button: u32,
    ) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.capture_pointer(Some(mesh_core_interaction::PressOrigin { node_id, button }));
        transaction.transfer_scroll(node_id);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn release_pointer_and_focus(&mut self, button: Option<u32>) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.release_pointer(button);
        transaction.focus(None, false);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn release_scrollbar_drag(&mut self, button: Option<u32>) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.release_pointer(button);
        transaction.release_scroll(None);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn release_pointer_capture(&mut self, button: Option<u32>) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.release_pointer(button);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn claim_scroll_owner(&mut self, node_id: NodeId) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.transfer_scroll(node_id);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn release_scroll_owner(&mut self, node_id: Option<NodeId>) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.release_scroll(node_id);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn claim_gesture_owner(&mut self, node_id: NodeId, kind: GestureKind) -> bool {
        let mut transaction = self.interaction_state.begin();
        let decision = transaction.claim_gesture(node_id, kind);
        if matches!(decision, mesh_core_interaction::OwnershipDecision::Rejected) {
            return false;
        }
        self.commit_interaction_delta(transaction);
        true
    }

    pub(super) fn release_gesture_owner(&mut self, node_id: Option<NodeId>) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.release_gesture(node_id);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn claim_touch_owner(&mut self, touch_id: i32, node_id: NodeId) -> bool {
        let mut transaction = self.interaction_state.begin();
        let decision = transaction.claim_touch(touch_id, node_id);
        if matches!(decision, mesh_core_interaction::OwnershipDecision::Rejected) {
            return false;
        }
        self.commit_interaction_delta(transaction);
        true
    }

    pub(super) fn release_touch_owner(&mut self, touch_id: i32) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.release_touch(touch_id);
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn release_touch_owners(&mut self, touch_ids: &[i32]) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        for touch_id in touch_ids {
            transaction.release_touch(*touch_id);
        }
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn reset_interaction_owners(&mut self) -> InteractionDelta {
        let mut transaction = self.interaction_state.begin();
        transaction.focus(None, false);
        transaction.capture_pointer(None);
        transaction.release_gesture(None);
        transaction.release_scroll(None);
        let touch_ids = self.interaction_state.touch_ids().collect::<Vec<_>>();
        for touch_id in touch_ids {
            transaction.release_touch(touch_id);
        }
        self.commit_interaction_delta(transaction)
    }

    pub(super) fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub(super) fn begin_text_selection(&mut self, node_key: String, x: f32, y: f32) {
        let point = TextSelectionPoint { node_key, x, y };
        self.selection = Some(TextSelectionState {
            anchor: point.clone(),
            focus: point,
            dragging: true,
        });
    }

    pub(super) fn end_text_selection_drag(&mut self) {
        if let Some(selection) = self.selection.as_mut() {
            selection.dragging = false;
        }
    }

    pub(super) fn update_text_selection_focus(&mut self, x: f32, y: f32) {
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        if !selection.dragging {
            return;
        }
        selection.focus.x = x;
        selection.focus.y = y;
        selection.focus.node_key = selection.anchor.node_key.clone();
    }

    pub(super) fn clear_runtime_dirty_states(&self) {
        for runtime in self.runtimes.lock().unwrap().values_mut() {
            runtime.script_ctx.state_mut().clear_dirty();
        }
    }

    /// The module's own usage plus that of every mounted instance, which
    /// includes components imported from other modules.
    pub(super) fn surface_element_metric_usage(&self) -> ElementMetricUsage {
        self.runtimes
            .lock()
            .unwrap()
            .values()
            .fold(self.element_metric_usage, |usage, runtime| {
                usage.union(runtime.element_metric_usage)
            })
    }

    pub(super) fn publish_element_metrics(&self, tree: &WidgetNode, usage: ElementMetricUsage) {
        #[cfg(test)]
        self.element_metric_publications
            .set(self.element_metric_publications.get() + 1);
        let mut ref_keys = {
            let mut stored = self.ref_node_keys.borrow_mut();
            std::mem::take(&mut *stored)
        };
        ref_keys.clear();
        let mut published = std::mem::take(&mut *self.element_metric_nodes.borrow_mut());
        published.clear();
        let surface_module = self.compiled.manifest.package.id.as_str();
        let metrics = self.collect_metric_tables(
            MetricReader::Surface(surface_module),
            tree,
            usage,
            &mut ref_keys,
            &mut published,
        );
        *self.element_metric_nodes.borrow_mut() = published;
        let mut imported = HashMap::<String, ElementMetricTables>::new();
        let root = self.root_instance_key();
        for (key, runtime) in self.runtimes.lock().unwrap().iter_mut() {
            // The root receives every table the surface collects; a child
            // instance receives the tables its own script or template reads.
            let reads = if key.as_ref() == root {
                usage
            } else {
                runtime.element_metric_usage
            };
            if !reads.elements && !reads.refs {
                continue;
            }
            let metrics = if runtime.package_id == surface_module {
                &metrics
            } else {
                imported.entry(runtime.package_id.clone()).or_insert_with(|| {
                    let mut own_keys = HashMap::new();
                    let tables = self.collect_metric_tables(
                        MetricReader::Imported(&runtime.package_id),
                        tree,
                        usage,
                        &mut own_keys,
                        &mut HashMap::new(),
                    );
                    ref_keys.extend(
                        own_keys
                            .into_iter()
                            .map(|(name, key)| (imported_ref_target(&runtime.package_id, &name), key)),
                    );
                    tables
                })
            };
            // `elements` and the `refs` snapshot stay in script state (templates can
            // bind `{refs.x.width}`); the shared metrics additionally feed the
            // live `refs.<name>` proxy that scripts read, which also exposes
            // imperative methods (`refs.x:focus()`). The instances of a module
            // share one snapshot, so no publication clones the JSON tree.
            if reads.elements
                && let Some((elements, fingerprint)) = &metrics.elements
            {
                runtime
                    .script_ctx
                    .state_mut()
                    .set_host_shared_value_with_fingerprint(
                        "elements",
                        Arc::clone(elements),
                        *fingerprint,
                    );
            }
            if reads.refs
                && let Some((refs, fingerprint)) = &metrics.refs
            {
                runtime
                    .script_ctx
                    .apply_shared_element_metrics_with_fingerprint(Arc::clone(refs), *fingerprint);
                runtime
                    .script_ctx
                    .state_mut()
                    .set_host_shared_value_with_fingerprint("refs", Arc::clone(refs), *fingerprint);
            }
        }
        // Remember name -> node key so drained element actions resolve their target.
        *self.ref_node_keys.borrow_mut() = ref_keys;
    }

    fn collect_metric_tables(
        &self,
        reader: MetricReader<'_>,
        tree: &WidgetNode,
        usage: ElementMetricUsage,
        ref_keys: &mut HashMap<String, String>,
        published: &mut HashMap<NodeId, u64>,
    ) -> ElementMetricTables {
        let mut elements = serde_json::Map::new();
        let mut refs = serde_json::Map::new();
        collect_element_metrics(
            reader,
            tree,
            0.0,
            0.0,
            usage.elements,
            usage.refs,
            &mut elements,
            &mut refs,
            ref_keys,
            published,
        );
        for snapshot in elements.values_mut().chain(refs.values_mut()) {
            if let Some(snapshot) = snapshot.as_object_mut() {
                mesh_core_elements::scale_snapshot_lengths(snapshot, self.script_unit_scale);
            }
        }
        let table = |map: serde_json::Map<String, serde_json::Value>| {
            let fingerprint = json_map_fingerprint(&map);
            (Arc::new(serde_json::Value::Object(map)), fingerprint)
        };
        ElementMetricTables {
            elements: usage.elements.then(|| table(elements)),
            refs: usage.refs.then(|| table(refs)),
        }
    }

    /// Execute imperative element actions queued by scripts through live
    /// `refs.<name>` references (`focus`, `blur`, …), resolving each target to its
    /// live widget node and routing through the real focus/interaction paths.
    ///
    /// A handler run by input dispatch executes while the dispatch holds the
    /// tree; its actions wait in `pending_element_actions` until the dispatch
    /// calls this again with the tree back in place.
    ///
    /// Every component instance on the surface queues into its own context, and
    /// ref names resolve surface-wide within the surface's module, so a child
    /// component's `refs.x:focus()` is applied like the root's: root first,
    /// then children in key order. A component imported from another module
    /// reaches only that module's own elements.
    pub(super) fn apply_element_actions(&mut self) -> Result<Vec<CoreRequest>, ComponentError> {
        let drained = {
            let mut runtimes = self.runtimes.lock().unwrap();
            let root = self.root_instance_key();
            let mut drained = runtimes
                .get_mut(root)
                .map(|runtime| runtime.script_ctx.drain_element_actions())
                .unwrap_or_default();
            let mut children = Vec::new();
            for (key, runtime) in runtimes.iter_mut() {
                if key.as_ref() == root {
                    continue;
                }
                let mut actions = runtime.script_ctx.drain_element_actions();
                if runtime.package_id != self.compiled.manifest.package.id {
                    for action in &mut actions {
                        action.target = imported_ref_target(&runtime.package_id, &action.target);
                    }
                }
                if !actions.is_empty() {
                    children.push((Arc::clone(key), actions));
                }
            }
            children.sort_by(|(left, _), (right, _)| left.cmp(right));
            for (_, actions) in children {
                drained.extend(actions);
            }
            drained
        };
        self.pending_element_actions.extend(drained);
        if self.pending_element_actions.is_empty() {
            return Ok(Vec::new());
        }
        let Some(tree) = self.last_tree.take() else {
            return Ok(Vec::new());
        };
        let actions = std::mem::take(&mut self.pending_element_actions);
        let ref_keys = {
            let mut ref_node_keys = self.ref_node_keys.borrow_mut();
            std::mem::take(&mut *ref_node_keys)
        };

        let held = self.begin_held_tree_dispatch();
        let result = self.apply_element_actions_with_tree(&tree, &ref_keys, actions);
        debug_assert!(
            self.last_tree.is_none(),
            "element actions must not replace the retained tree"
        );
        *self.ref_node_keys.borrow_mut() = ref_keys;
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        result
    }

    /// Apply one element action to the node with `node_key`, as automation
    /// and the component test harness address nodes. `None` when the last
    /// tree has no such node.
    pub(super) fn apply_keyed_element_action(
        &mut self,
        node_key: &str,
        action: &str,
        args: serde_json::Value,
    ) -> Option<Result<Vec<CoreRequest>, ComponentError>> {
        // Not a valid `ref` name, so it cannot collide with an authored one.
        const TARGET: &str = "\u{0}keyed";
        let tree = self.last_tree.take()?;
        if find_node_by_key(&tree, node_key).is_none() {
            self.last_tree = Some(tree);
            return None;
        }
        let ref_keys = HashMap::from([(TARGET.to_string(), node_key.to_string())]);
        let held = self.begin_held_tree_dispatch();
        let result = self.apply_element_actions_with_tree(
            &tree,
            &ref_keys,
            vec![mesh_core_scripting::ElementAction {
                target: TARGET.to_string(),
                action: action.to_string(),
                args,
                options: serde_json::Value::Null,
            }],
        );
        self.last_tree = Some(tree);
        self.end_held_tree_dispatch(held);
        Some(result)
    }

    fn apply_element_actions_with_tree(
        &mut self,
        tree: &WidgetNode,
        ref_keys: &HashMap<String, String>,
        actions: Vec<mesh_core_scripting::ElementAction>,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        let mut requests = Vec::new();
        for action in actions {
            match action.action.as_str() {
                "focus" => {
                    let key = ref_keys.get(&action.target).filter(|key| {
                        node_can_receive_interaction(tree, key, InteractionTarget::Focus)
                    });
                    if let Some(key) = key {
                        self.deferred_script_focus = None;
                        requests.extend(self.set_focus_target(tree, Some(key.clone()), true)?);
                    } else if !self.defer_script_focus(&action.target)
                        && let Some(key) = ref_keys.get(&action.target)
                    {
                        requests.extend(self.set_focus_target(tree, Some(key.clone()), true)?);
                    }
                }
                "blur" => {
                    // Only clear focus if the target currently holds it, so a stale
                    // blur does not steal focus from an unrelated element.
                    let holds_focus = ref_keys
                        .get(&action.target)
                        .is_some_and(|key| self.focused_key.as_deref() == Some(key));
                    if holds_focus {
                        requests.extend(self.set_focus_target(tree, None, false)?);
                    }
                }
                "scroll_to" => {
                    // `refs.x:scroll_to(top[, left])` sets the element's own scroll
                    // offset (DOM `element.scrollTop = y`), clamped to the container's
                    // range; omitted axes stay put. `{ smooth = true }` eases there.
                    if let Some(key) = ref_keys.get(&action.target).cloned()
                        && let Some(node) = find_node_by_key(tree, &key)
                    {
                        let node_id = node.id;
                        let (max_x, max_y) = scroll_limits(node);
                        let nums = action.args.as_array();
                        let arg_f32 = |index: usize| {
                            nums.and_then(|values| values.get(index))
                                .and_then(serde_json::Value::as_f64)
                                .map(|value| value as f32 * self.script_unit_scale)
                        };
                        let current = self
                            .scroll_offsets
                            .get(&node_id)
                            .copied()
                            .unwrap_or_default();
                        let mut target = current;
                        if let Some(top) = arg_f32(0) {
                            target.y = top.clamp(0.0, max_y);
                        }
                        if let Some(left) = arg_f32(1) {
                            target.x = left.clamp(0.0, max_x);
                        }
                        if self.apply_scroll_target(node_id, current, target, &action.options) {
                            self.invalidate(
                                ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS,
                            );
                        }
                    }
                }
                "set_value" => {
                    // `refs.input.value = "..."` / `refs.input:set_value("...")`
                    // sets the input's text directly (DOM `input.value = ...`). Like
                    // the DOM, this does not fire `oninput`/`onchange`.
                    if let Some(key) = ref_keys.get(&action.target).cloned()
                        && let Some(node) = find_node_by_key(tree, &key)
                    {
                        let text = action
                            .args
                            .as_array()
                            .and_then(|values| values.first())
                            .map(json_value_to_string)
                            .unwrap_or_default();
                        self.input_cursors.insert(node.id, text.len());
                        self.input_preedits.remove(&node.id);
                        self.input_values.insert(node.id, text);
                        self.invalidate_text_state();
                    }
                }
                "commit_value" => {
                    if let Some(key) = ref_keys.get(&action.target).cloned() {
                        let value = action
                            .args
                            .as_array()
                            .and_then(|values| values.first())
                            .cloned()
                            .unwrap_or_default();
                        requests.extend(self.commit_user_value(tree, &key, &value)?);
                    }
                }
                "select_text" => {
                    if let Some(key) = ref_keys.get(&action.target).cloned() {
                        let offset = |index: usize| {
                            action
                                .args
                                .get(index)
                                .and_then(serde_json::Value::as_u64)
                                .and_then(|value| usize::try_from(value).ok())
                        };
                        if let (Some(anchor), Some(focus)) = (offset(0), offset(1)) {
                            self.select_input_text(tree, &key, anchor, focus);
                        }
                    }
                }
                "replace_selection" => {
                    if let Some(key) = ref_keys.get(&action.target).cloned()
                        && let Some(text) = action.args.get(0).and_then(serde_json::Value::as_str)
                    {
                        requests.extend(self.replace_input_selection(tree, &key, text)?);
                    }
                }
                "step" => {
                    if let Some(key) = ref_keys.get(&action.target).cloned() {
                        let steps = action
                            .args
                            .as_array()
                            .and_then(|values| values.first())
                            .and_then(serde_json::Value::as_f64)
                            .unwrap_or(0.0);
                        requests.extend(self.step_slider(tree, &key, steps)?);
                    }
                }
                "click" => {
                    // `refs.x:click()` synthesizes a click on the live node through
                    // the same dispatch a real pointer release uses.
                    if let Some(key) = ref_keys.get(&action.target).cloned() {
                        requests.extend(self.synthesize_click(tree, &key)?);
                    }
                }
                "expand" | "collapse" => {
                    if let Some(key) = ref_keys.get(&action.target).cloned() {
                        let open = action.action == "expand";
                        requests.extend(match self.expand_popover(tree, &key, open)? {
                            Some(requests) => requests,
                            None => self.synthesize_click(tree, &key)?,
                        });
                    }
                }
                "scroll_into_view" => {
                    let key = ref_keys.get(&action.target);
                    let frame_pending =
                        self.dirty || self.style_only_dirty || !self.dirty_types.is_empty();
                    if frame_pending
                        && key.is_none_or(|key| {
                            !node_can_receive_interaction(tree, key, InteractionTarget::Scroll)
                        })
                    {
                        // This handler may have just inserted its target. Let
                        // the next layout resolve the scoped reference once.
                        self.deferred_script_reveal = Some(Box::new(action));
                    } else if let Some(key) = key {
                        self.deferred_script_reveal = None;
                        self.reveal_script_element(tree, key, &action.options);
                    }
                }
                other => {
                    tracing::debug!(action = %other, target = %action.target, "unhandled element action");
                }
            }
        }
        Ok(requests)
    }

    pub(super) fn reveal_script_element(
        &mut self,
        tree: &WidgetNode,
        key: &str,
        options: &serde_json::Value,
    ) {
        let default_options;
        let options = if options.get("smooth").is_some() {
            options
        } else {
            default_options = serde_json::json!({ "smooth": true, "duration": 220 });
            &default_options
        };
        let mut moved = false;
        for (container, target) in scroll_into_view_offsets(tree, key, &self.scroll_offsets) {
            let current = self
                .scroll_offsets
                .get(&container)
                .copied()
                .unwrap_or_default();
            moved |= self.apply_scroll_target(container, current, target, options);
        }
        if moved {
            self.invalidate(ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS);
        }
    }

    /// Synthesize a click on a live element node, routing through the exact paths
    /// a real pointer release uses: activation handlers for menu/collection items,
    /// the toggle or pick of a native choice, otherwise the node's `onclick`. The synthetic pointer position is the
    /// element's center. A missing node or handler is a no-op.
    pub(super) fn synthesize_click(
        &mut self,
        tree: &WidgetNode,
        node_key: &str,
    ) -> Result<Vec<CoreRequest>, ComponentError> {
        if !node_can_receive_activation(tree, node_key) {
            return Ok(Vec::new());
        }
        let Some((target, bounds)) = mesh_core_interaction::find_node_with_bounds_by_key(tree, node_key)
            .or_else(|| mesh_core_interaction::find_focus_node_with_bounds_by_key(tree, node_key))
        else {
            return Ok(Vec::new());
        };
        let (left, top, right, bottom) = bounds;
        let click_event = self.build_click_event_for(
            tree,
            node_key,
            Some(target),
            bounds,
            (left + right) / 2.0,
            (top + bottom) / 2.0,
        );
        if self.is_choice_key(tree, node_key) {
            let mut requests = if find_click_handler(tree, node_key).is_some() {
                self.call_node_handler(tree, node_key, "click", &[click_event])?
            } else {
                Vec::new()
            };
            requests.extend(self.activate_choice(tree, node_key)?);
            return Ok(requests);
        }
        if self.is_menu_item_key(tree, node_key)
            || self.is_container_collection_item_key(tree, node_key)
        {
            self.dispatch_activation_handlers(tree, node_key, click_event)
        } else if !is_input_key(tree, node_key)
            && let Some(requests) = self.disclosure_trigger_key(tree, node_key, "", true)?
        {
            Ok(requests)
        } else if find_click_handler(tree, node_key).is_some() {
            self.call_node_handler(tree, node_key, "click", &[click_event])
        } else {
            Ok(Vec::new())
        }
    }

    /// Apply a resolved scroll target to a container, honoring the `{ smooth }`
    /// option. Instant scrolls snap `scroll_offsets` and cancel any running
    /// animation; smooth scrolls register a `ScrollAnimation` that
    /// `advance_scroll_animations` eases over `duration` (default 250ms). Returns
    /// whether anything will change (so the caller can invalidate).
    pub(super) fn apply_scroll_target(
        &mut self,
        node_id: NodeId,
        current: ScrollOffsetState,
        target: ScrollOffsetState,
        options: &serde_json::Value,
    ) -> bool {
        if (target.x - current.x).abs() < f32::EPSILON
            && (target.y - current.y).abs() < f32::EPSILON
        {
            let cancelled_animation = self.scroll_animations.remove(&node_id).is_some();
            let cancelled_inertia = self.scroll_inertia.remove(&node_id).is_some();
            let cancelled = cancelled_animation || cancelled_inertia;
            if cancelled {
                self.scroll_offsets.insert(node_id, current);
            }
            return cancelled;
        }

        let smooth = options
            .get("smooth")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let duration = options
            .get("duration")
            .and_then(serde_json::Value::as_f64)
            .filter(|value| *value > 0.0)
            .unwrap_or(250.0);
        let duration = self
            .motion_policy
            .duration(std::time::Duration::from_secs_f64(duration / 1000.0), false);
        if smooth && !duration.is_zero() {
            self.scroll_inertia.remove(&node_id);
            self.scroll_animations.insert(
                node_id,
                ScrollAnimation {
                    start: current,
                    target,
                    start_time: mesh_core_scripting::clock::now(),
                    duration,
                },
            );
        } else {
            // A snap supersedes any in-flight smooth scroll on the same container.
            self.scroll_animations.remove(&node_id);
            self.scroll_inertia.remove(&node_id);
            self.scroll_offsets.insert(node_id, target);
        }
        true
    }

    /// Tick every in-flight smooth-scroll animation: write its eased offset into
    /// `scroll_offsets` and drop it once it reaches the target. Called at the top
    /// of `finalize_tree` (before annotation reads the offsets); keeps requesting
    /// repaints via `wants_render` while any animation is live.
    pub(super) fn advance_scroll_animations(&mut self, now: std::time::Instant) {
        if self.scroll_animations.is_empty() {
            return;
        }

        if self.motion_policy.reduced_motion {
            for (key, animation) in self.scroll_animations.drain() {
                self.scroll_offsets.insert(key, animation.target);
            }
            return;
        }

        let mut finished = Vec::new();
        let mut updates = Vec::new();
        // Intermediate offsets land on device pixels, as momentum does: a
        // fractional offset gives every rounded shape in the viewport a new
        // coverage phase (a CPU re-raster per frame) and rules out moving the
        // retained viewport pixels in place.
        let scale = self.paint_scale.max(f32::EPSILON);
        let snap = |value: f32| (value * scale).round() / scale;
        for (key, animation) in &self.scroll_animations {
            let elapsed = now
                .saturating_duration_since(animation.start_time)
                .as_secs_f32();
            let duration = animation.duration.as_secs_f32().max(f32::EPSILON);
            let progress = (elapsed / duration).clamp(0.0, 1.0);
            // Cubic ease-out (easeOutCubic): the CSS `ease-out` keyword is too
            // gentle at the start for 140ms wheel steps and reads as lag.
            let eased = mesh_core_animation::apply_easing(
                mesh_core_animation::Easing::CubicBezier(0.215, 0.61, 0.355, 1.0),
                progress,
            );
            if progress >= 1.0 {
                updates.push((*key, animation.target));
                finished.push(*key);
                continue;
            }
            let x = animation.start.x + (animation.target.x - animation.start.x) * eased;
            let y = animation.start.y + (animation.target.y - animation.start.y) * eased;
            updates.push((*key, ScrollOffsetState { x: snap(x), y: snap(y) }));
        }

        let mut moved = false;
        for (key, offset) in updates {
            moved |= self
                .scroll_offsets
                .insert(key, offset)
                .is_none_or(|previous| previous.x != offset.x || previous.y != offset.y);
        }
        for key in finished {
            self.scroll_animations.remove(&key);
        }

        // Keep frames coming until every animation settles. This runs inside
        // `finalize_tree` (after the per-paint dirty flags were taken), so the
        // flag schedules the next frame.
        if !self.scroll_animations.is_empty() {
            self.invalidate_scroll_tick(scroll_tick_flags(moved));
        }
    }

    /// Advance touchpad momentum using a frame-rate-independent exponential
    /// decay. Direct finger input owns the offset while events arrive; after a
    /// short quiet period the last measured velocity carries the scroll on and
    /// naturally settles at a boundary.
    pub(super) fn advance_scroll_inertia(&mut self, now: std::time::Instant) {
        const START_DELAY: Duration = Duration::from_millis(34);
        const FRICTION_PER_SECOND: f32 = 6.5;
        const STOP_VELOCITY: f32 = 12.0;

        if self.scroll_inertia.is_empty() {
            return;
        }

        if self.motion_policy.reduced_motion {
            self.scroll_inertia.clear();
            return;
        }

        let mut finished = Vec::new();
        let mut updates = Vec::new();
        let scale = self.paint_scale.max(f32::EPSILON);
        let snap = |value: f32| (value * scale).round() / scale;
        for (node_id, inertia) in &mut self.scroll_inertia {
            if now.saturating_duration_since(inertia.last_input) < START_DELAY {
                inertia.last_tick = now;
                continue;
            }
            if inertia.samples < 2 && inertia.travel < 16.0 {
                finished.push(*node_id);
                continue;
            }

            let dt = now
                .saturating_duration_since(inertia.last_tick)
                .as_secs_f32()
                .min(0.05);
            inertia.last_tick = now;
            if dt <= f32::EPSILON {
                continue;
            }

            let decay = (-FRICTION_PER_SECOND * dt).exp();
            let average_scale = if FRICTION_PER_SECOND > f32::EPSILON {
                (1.0 - decay) / FRICTION_PER_SECOND
            } else {
                dt
            };
            let current = self
                .scroll_offsets
                .get(node_id)
                .copied()
                .unwrap_or_default();
            let mut next = ScrollOffsetState {
                x: (inertia.position.x + inertia.velocity.x * average_scale)
                    .clamp(0.0, inertia.max_x),
                y: (inertia.position.y + inertia.velocity.y * average_scale)
                    .clamp(0.0, inertia.max_y),
            };
            inertia.velocity.x *= decay;
            inertia.velocity.y *= decay;

            if (next.x <= 0.0 && inertia.velocity.x < 0.0)
                || (next.x >= inertia.max_x && inertia.velocity.x > 0.0)
            {
                inertia.velocity.x = 0.0;
                next.x = next.x.clamp(0.0, inertia.max_x);
            }
            if (next.y <= 0.0 && inertia.velocity.y < 0.0)
                || (next.y >= inertia.max_y && inertia.velocity.y > 0.0)
            {
                inertia.velocity.y = 0.0;
                next.y = next.y.clamp(0.0, inertia.max_y);
            }

            inertia.position = next;
            // A clamped edge is kept exact; anything else lands on a device pixel.
            let snap_axis = |value: f32, max: f32| if value >= max { max } else { snap(value) };
            let published = ScrollOffsetState {
                x: snap_axis(next.x, inertia.max_x),
                y: snap_axis(next.y, inertia.max_y),
            };
            if (published.x - current.x).abs() > f32::EPSILON
                || (published.y - current.y).abs() > f32::EPSILON
            {
                updates.push((*node_id, published));
            }
            if inertia.velocity.x.abs() < STOP_VELOCITY && inertia.velocity.y.abs() < STOP_VELOCITY
            {
                finished.push(*node_id);
            }
        }

        let moved = !updates.is_empty();
        for (node_id, offset) in updates {
            self.scroll_offsets.insert(node_id, offset);
        }
        for node_id in finished {
            self.scroll_inertia.remove(&node_id);
        }
        if !self.scroll_inertia.is_empty() {
            self.invalidate_scroll_tick(scroll_tick_flags(moved));
        }
    }

    /// Remove hover, focus, capture, gesture, and scroll targets that are no
    /// longer eligible in the final post-restyle tree. Call this after every
    /// `build_tree` so hidden, disabled, and inert nodes cannot retain
    /// interaction styling or continue a captured operation into the next frame.
    ///
    /// Input, slider, checked, and scroll value maps are retained; they are
    /// state caches rather than target ownership and are reconciled when a node
    /// becomes eligible again.
    pub(super) fn prune_stale_interaction_targets(&mut self, tree: &WidgetNode) {
        mesh_core_elements::frame_work::visit(
            mesh_core_elements::frame_work::Pass::InteractionReconcile,
        );
        self.reconcile_interaction_state(tree);
        if let Some(key) = &self.focused_key {
            if !node_can_receive_interaction(tree, key, InteractionTarget::Focus) {
                self.focused_key = None;
                self.focus_visible_key = None;
                self.focused_id = None;
                self.focus_visible_id = None;
            }
        }

        if let Some(key) = &self.focus_visible_key
            && !node_can_receive_interaction(tree, key, InteractionTarget::Focus)
        {
            self.focus_visible_key = None;
            self.focus_visible_id = None;
        }

        if let Some(key) = &self.hovered_key {
            if !node_can_receive_interaction(tree, key, InteractionTarget::Pointer) {
                self.hovered_key = None;
                self.hovered_path.clear();
                self.hovered_event_path.clear();
                self.hover_start = None;
                self.tooltip_visible = false;
                self.hovered_element_bounds = None;
                self.tooltip_target_cache.clear();
                self.tooltip_appeared_at = None;
            }
        }

        if let Some(node_id) = self.pointer_down_id {
            if !tree_target_is_eligible(tree, node_id, InteractionTarget::Pointer) {
                self.pointer_down_id = None;
                self.pointer_down_bounds = None;
                self.pointer_down_target = None;
            }
        }

        if let Some(node_id) = self.active_slider_id {
            if !tree_target_is_eligible(tree, node_id, InteractionTarget::Pointer) {
                self.active_slider_id = None;
            }
        }

        if self.active_scrollbar_drag.is_some_and(|drag| {
            !tree_target_is_eligible(tree, drag.node_id, InteractionTarget::Scroll)
        }) {
            self.active_scrollbar_drag = None;
            self.release_scroll_owner(None);
        }

        self.scroll_animations.retain(|node_id, _| {
            tree_target_is_eligible(tree, *node_id, InteractionTarget::Scroll)
        });
        self.scroll_inertia.retain(|node_id, _| {
            tree_target_is_eligible(tree, *node_id, InteractionTarget::Scroll)
        });

        let gesture_target_missing = self.gesture_capture.as_ref().is_some_and(|capture| {
            let key = match capture {
                GestureCapture::Swipe { target, .. }
                | GestureCapture::Pinch { target, .. }
                | GestureCapture::Hold { target } => &target.node_key,
            };
            !node_can_receive_interaction(tree, key, InteractionTarget::Gesture)
        });
        if gesture_target_missing {
            self.gesture_capture = None;
        }
        self.touch_targets
            .retain(|_, key| node_can_receive_interaction(tree, key, InteractionTarget::Gesture));
        self.touch_gestures.retain(|_, touch| {
            node_can_receive_interaction(tree, &touch.node_key, InteractionTarget::Gesture)
        });
        if self.last_tap.as_ref().is_some_and(|tap| {
            !node_can_receive_interaction(tree, &tap.node_key, InteractionTarget::Pointer)
        }) {
            self.last_tap = None;
        }

        let should_clear_selection = self.selection.as_ref().is_some_and(|selection| {
            !node_can_receive_interaction(
                tree,
                &selection.anchor.node_key,
                InteractionTarget::Pointer,
            )
        });
        if should_clear_selection {
            self.selection = None;
        }
    }
}

/// A scroll tick changes only the scroll offset, never styles. A tick that
/// moved it needs a paint plus fresh scroll metrics; one that is still waiting
/// (momentum's start delay) only keeps frames coming, and an unchanged paint
/// presents no damage.
fn scroll_tick_flags(moved: bool) -> ComponentDirtyFlags {
    if moved {
        ComponentDirtyFlags::PAINT | ComponentDirtyFlags::METRICS
    } else {
        ComponentDirtyFlags::PAINT
    }
}

fn json_map_fingerprint(map: &serde_json::Map<String, serde_json::Value>) -> u64 {
    let mut hasher = DefaultHasher::new();
    hash_json_map(map, &mut hasher);
    hasher.finish()
}

fn hash_json_map(map: &serde_json::Map<String, serde_json::Value>, hasher: &mut DefaultHasher) {
    6u8.hash(hasher);
    map.len().hash(hasher);
    for (key, value) in map {
        key.hash(hasher);
        hash_json_value(value, hasher);
    }
}

fn hash_json_value(value: &serde_json::Value, hasher: &mut DefaultHasher) {
    match value {
        serde_json::Value::Null => 0u8.hash(hasher),
        serde_json::Value::Bool(value) => {
            1u8.hash(hasher);
            value.hash(hasher);
        }
        serde_json::Value::Number(value) => {
            2u8.hash(hasher);
            if let Some(value) = value.as_i64() {
                0u8.hash(hasher);
                value.hash(hasher);
            } else if let Some(value) = value.as_u64() {
                1u8.hash(hasher);
                value.hash(hasher);
            } else if let Some(value) = value.as_f64() {
                2u8.hash(hasher);
                value.to_bits().hash(hasher);
            } else {
                3u8.hash(hasher);
                value.to_string().hash(hasher);
            }
        }
        serde_json::Value::String(value) => {
            3u8.hash(hasher);
            value.hash(hasher);
        }
        serde_json::Value::Array(values) => {
            4u8.hash(hasher);
            values.len().hash(hasher);
            for value in values {
                hash_json_value(value, hasher);
            }
        }
        serde_json::Value::Object(map) => {
            hash_json_map(map, hasher);
        }
    }
}

/// Coerce a JSON arg into the string an input stores: strings pass through,
/// numbers/booleans render to their literal text, null/containers become empty.
fn json_value_to_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

struct ElementMetricTables {
    elements: Option<(Arc<serde_json::Value>, u64)>,
    refs: Option<(Arc<serde_json::Value>, u64)>,
}

/// The [`FrontendSurfaceComponent::ref_node_keys`] entry of a ref owned by an
/// imported module. The separator cannot occur in an authored ref name.
fn imported_ref_target(module: &str, name: &str) -> String {
    format!("{module}\u{0}{name}")
}
